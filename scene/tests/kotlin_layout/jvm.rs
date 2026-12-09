mod compiler;

use super::{drift, *};
use compiler::{checked, output, Compiler, Jdk, Scratch};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

const HARNESS: &str = include_str!("round_trip.kt");

struct Fixture {
    wire: Vec<u8>,
    oracle: Vec<u8>,
    harness: String,
    classes: Vec<String>,
    fields: usize,
}

fn fixture(count: usize) -> Fixture {
    let mut built = Fixture {
        wire: Vec::new(),
        oracle: Vec::new(),
        harness: HARNESS.into(),
        classes: Vec::new(),
        fields: 0,
    };
    built.harness.push_str(
        r#"
fun records(reader: SceneReader, args: Array<String>) {
    val buffer = ByteBuffer.allocateDirect(File(args[3]).length().toInt())
    buffer.put(File(args[3]).readBytes()).flip()
    val count = args[2].toInt()
    val expected = DataInputStream(File(args[4]).inputStream().buffered())
"#,
    );
    let mut sample = 0;
    for (record, fields) in drift::expected() {
        let (name, stride) = (record.name, record.stride);
        built.classes.push(format!("dev.exact.core.Scene{name}"));
        built.fields += fields.len();
        writeln!(built.harness, r#"
    run {{
        val range = Scene{name}.range(reader, buffer.slice().limit(count * {stride}).asReadOnlyBuffer())
        buffer.position(buffer.position() + count * {stride})
        for (i in 0 until count) {{"#).unwrap();
        for field in &fields {
            let getter = &field.name;
            let bits = if field.ty == "f32" { ".toRawBits()" } else { "" };
            writeln!(built.harness, "            same(\"{name}.{getter}[$i]\", expected.readLong(), Scene{name}.{getter}(range, i){bits}.toLong())").unwrap();
        }
        built.harness.push_str("        }\n    }\n");
        for _ in 0..count {
            let at = built.wire.len();
            built.wire.resize(at + stride, 0xa5);
            for field in &fields {
                sample += 1;
                let at = at + field.offset;
                let (bits, width) = match field.ty.as_str() {
                    "u32" => (0xc583_2900_i64 + sample, 4),
                    "ColourRole" => {
                        (1 + sample % (ColourRole::SPELLINGS.split(' ').count() as i64 - 1), 4)
                    }
                    "f32" => (i64::from(0xc283_3740_u32 as i32) + sample, 4),
                    "u64" => (0xa183_2900_7b65_a100_u64 as i64 + sample, 8),
                    "i64" => (-0x5183_2900_7b65_a100_i64 + sample, 8),
                    ty => panic!("unknown published type {ty}"),
                };
                built.wire[at..at + width].copy_from_slice(&bits.to_le_bytes()[..width]);
                built.oracle.extend(bits.to_be_bytes());
            }
        }
    }
    assert_eq!(sample as usize, count * built.fields);
    built.harness.push_str("    check(!buffer.hasRemaining() && expected.read() == -1)\n}\n");
    tiers::append(&mut built.harness);
    built
}

#[path = "tiers.rs"]
mod tiers;

fn native_library(directory: &Path, name: &str, record: &str) -> PathBuf {
    let source = directory.join(format!("{name}.rs"));
    let exports = include_str!("../../../android/session/src/catalogue.rs");
    fs::write(
        &source,
        format!("{exports}\n{record}\nandroid_catalogue_jni!(ANDROID_CATALOGUE_FINGERPRINT);\n"),
    )
    .unwrap();
    let library = directory.join(format!("lib{name}{}", std::env::consts::DLL_SUFFIX));
    checked(
        Command::new("rustc")
            .args(["--crate-type", "cdylib", "--edition=2021"])
            .arg(source)
            .arg("-o")
            .arg(&library),
    );
    library
}

fn run(
    jdk: &Jdk,
    jar: &Path,
    library: &Path,
    mode: &str,
    arguments: &[&std::ffi::OsStr],
) -> Output {
    output(jdk.command("java").arg("-jar").arg(jar).arg(library).arg(mode).args(arguments))
}

fn success(result: Output) {
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    print!("{}", String::from_utf8_lossy(&result.stdout));
}

fn refusal(result: Output, reason: &str) {
    assert!(!result.status.success(), "seed passed: {reason}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains(reason), "{stderr}");
    println!("{}", stderr.lines().next().unwrap());
}

fn catalogue_mismatches(
    jdk: &Jdk,
    compiler: &Compiler,
    directory: &Path,
    core: Option<(&Path, &str)>,
) {
    let config = |native, typography, images| generator::Runtime {
        admission: false,
        native,
        typography,
        images,
        vectors: false,
        tier2_text: false,
    };
    for (name, reader, other) in [
        ("core-native", config(false, false, false), config(true, false, false)),
        ("typography-images", config(false, true, false), config(false, true, true)),
    ] {
        let source = generator::read_table("tables/scene.json");
        let (reader, matching) = generator::android_reader_from_source(source.clone(), &reader);
        let (other_reader, other) = generator::android_reader_from_source(source, &other);
        let schema = |source: &str| {
            source
                .lines()
                .find(|line| line.starts_with("const val SCENE_SCHEMA_VERSION:"))
                .unwrap()
                .to_owned()
        };
        assert_eq!(
            schema(&reader),
            schema(&other_reader),
            "each pair exercises a schema collision"
        );
        let actual = other.split_once("0x").unwrap().1.trim_end().trim_end_matches(';');
        assert_ne!(matching, other);
        let other = native_library(directory, name, &other);
        if let Some((jar, matching_native)) = core.filter(|_| name == "core-native") {
            assert_eq!(matching_native, matching);
            success(run(jdk, jar, &other, "mismatch", &[actual.as_ref()]));
        } else {
            // The catalogue probe has no fixture fields, so it works with any selection.
            let probe = r#"package dev.exact.core
fun main(args: Array<String>) {
    System.load(args[0])
    if (args[1] == "match") { SceneReader.Catalogue.connect(); return }
    val error = runCatching { SceneReader.Catalogue.connect() }.exceptionOrNull()
    check(error is IllegalArgumentException &&
        error.message == "Scene catalogue fingerprint mismatch: expected ${SCENE_CATALOGUE_FINGERPRINT.toString(16).padStart(16, '0')}, found ${args[2]}") {
        "catalogue mismatch was not refused: $error"
    }
    println(error.message)
}
"#;
            let jar = jdk.compile(compiler, directory, name, &reader, probe);
            let matching = native_library(directory, &format!("{name}-match"), &matching);
            success(run(jdk, &jar, &matching, "match", &[]));
            success(run(jdk, &jar, &other, "mismatch", &[actual.as_ref()]));
        }
    }
}

fn instructions(method: &str) -> impl Iterator<Item = (&str, &str)> {
    method.lines().skip_while(|line| line.trim() != "Code:").skip(1).filter_map(|line| {
        let (at, code) = line.split_once(':')?;
        at.trim().parse::<usize>().ok()?;
        let code = code.trim();
        Some((code.split_whitespace().next()?, code))
    })
}

fn calls<'a>(code: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<&'a str> {
    code.into_iter()
        .filter_map(|(opcode, instruction)| {
            opcode
                .starts_with("invoke")
                .then(|| instruction.split_once("// Method ").map_or(instruction, |(_, call)| call))
        })
        .collect()
}

fn checked_arithmetic(disassembly: &str) -> Result<(), String> {
    for (signature, ops, expected) in [
        (
            "int rowOffset(int, int, int);",
            &["iload_0", "iload_1", "invokestatic", "iload_2", "invokestatic", "ireturn"][..],
            &["java/lang/Math.multiplyExact:(II)I", "java/lang/Math.addExact:(II)I"][..],
        ),
        (
            "int access$rowOffset(int, int, int);",
            &["iload_0", "iload_1", "iload_2", "invokestatic", "ireturn"][..],
            &["rowOffset:(III)I"][..],
        ),
    ] {
        let method = disassembly
            .split("\n\n")
            .find(|m| m.contains(signature))
            .ok_or_else(|| format!("getter offset method missing: {signature}"))?;
        if !instructions(method).map(|(opcode, _)| opcode).eq(ops.iter().copied())
            || calls(instructions(method)) != expected
        {
            return Err(format!("getter offset method must use checked arithmetic: {method}"));
        }
    }
    Ok(())
}

fn reads(jdk: &Jdk, jar: &Path, classes: &[String]) -> Result<usize, String> {
    let bytes = checked(
        jdk.command("javap")
            .args(["-c", "-p", "-classpath"])
            .arg(jar)
            .args(classes)
            .arg("dev.exact.core.SceneGeneratedKt"),
    );
    let disassembly = String::from_utf8(bytes).unwrap();
    let mut total = 0;
    let mut errors: Vec<_> = checked_arithmetic(&disassembly).err().into_iter().collect();
    const OPS: &[&str] = &[
        "aload_1",
        "iload_2",
        "ldc",
        "bipush",
        "sipush",
        "iconst_0",
        "iconst_1",
        "iconst_2",
        "iconst_3",
        "iconst_4",
        "iconst_5",
        "invokestatic",
        "invokevirtual",
        "ireturn",
        "lreturn",
        "freturn",
    ];
    for method in disassembly.split("\n\n").filter(|m| m.contains("(java.nio.ByteBuffer, int);")) {
        let invalid = instructions(method).any(|(opcode, _)| !OPS.contains(&opcode));
        let calls = calls(instructions(method));
        // Kotlin emits primitive identity constructors for UInt and ULong.
        let null_check = "kotlin/jvm/internal/Intrinsics.checkNotNullParameter:(Ljava/lang/Object;Ljava/lang/String;)V";
        let offset = "dev/exact/core/SceneGeneratedKt.access$rowOffset:(III)I";
        let pure = matches!(calls.as_slice(),
            [a, b, "java/nio/ByteBuffer.getInt:(I)I", "kotlin/UInt.\"constructor-impl\":(I)I"]
            | [a, b, "java/nio/ByteBuffer.getLong:(I)J", "kotlin/ULong.\"constructor-impl\":(J)J"]
            | [a, b, "java/nio/ByteBuffer.getLong:(I)J" | "java/nio/ByteBuffer.getFloat:(I)F"]
            if *a == null_check && *b == offset
        );
        if invalid || !pure {
            errors.push(format!("unexpected getter work: {method}"));
        }
        total += calls.iter().filter(|call| call.starts_with("java/nio/ByteBuffer.get")).count();
    }
    if errors.is_empty() {
        Ok(total)
    } else {
        Err(errors.join("\n"))
    }
}

#[test]
#[ignore = "compiles the generated scene reader with the pinned compiler and starts a JDK"]
fn kotlin_layout_round_trip() {
    let directory = Scratch::in_directory(Path::new(env!("OUT_DIR")), "round-trip");
    let (source, rust) = kotlin();
    let jdk = Jdk::resolve();
    let compiler = Compiler::resolve();
    let library = native_library(&directory.0, "selected", &rust);
    let small = fixture(8);
    let jar = jdk.compile(&compiler, &directory.0, "round-trip", &source, &small.harness);
    assert_eq!(reads(&jdk, &jar, &small.classes).unwrap(), small.fields);
    for mode in ["header", "extent", "unsigned"] {
        success(run(&jdk, &jar, &library, mode, &[]));
    }
    for count in [8, 64] {
        let case = fixture(count);
        let wire = directory.0.join("revision");
        let oracle = directory.0.join("oracle");
        fs::write(&wire, &case.wire).unwrap();
        fs::write(&oracle, &case.oracle).unwrap();
        let rows = count.to_string();
        let start = Instant::now();
        success(run(
            &jdk,
            &jar,
            &library,
            "records",
            &[rows.as_ref(), wire.as_os_str(), oracle.as_os_str()],
        ));
        println!(
            "{} records, {count} rows per record, {} primitive reads in {:?}",
            case.classes.len(),
            case.fields * count,
            start.elapsed()
        );
        success(run(&jdk, &jar, &library, "tier", &[rows.as_ref()]));
    }
    let core = !cfg!(exact_typography)
        && !cfg!(exact_canvas_images)
        && !cfg!(exact_native)
        && !cfg!(exact_vectors)
        && !cfg!(exact_scene_admission);
    if core {
        catalogue_mismatches(&jdk, &compiler, &directory.0, Some((&jar, &rust)));
    }
    let session = "range.bytes.getLong(rowOffset(index, STRIDE, SceneHeader.OFFSET_SESSION))";
    let source = drift::seed(&source, session, &format!("java.lang.Long.reverseBytes({session})"));
    let roots = "range.bytes.getInt(rowOffset(index, STRIDE, SceneHeader.OFFSET_ROOTS))";
    let source = drift::seed(&source, roots, &format!("{roots}.also {{ {roots} }}"));
    let side = "range.bytes.getInt(rowOffset(index, STRIDE, SceneNode.OFFSET_NODE))";
    let source = drift::seed(
        &source,
        side,
        &side.replace("range.bytes", "range.bytes.duplicate().order(ByteOrder.LITTLE_ENDIAN)"),
    );
    let source = drift::seed(&source, "require(bytes.limit() % stride == 0)", "require(true)");
    let source = drift::seed(&source, "fun generation(range: SceneReader.Range<SceneNode>, index: Int): UInt =\n        range.bytes.getInt(rowOffset(index, STRIDE, SceneNode.OFFSET_GENERATION)).toUInt()", "fun generation(range: SceneReader.Range<SceneNode>, index: Int): Int =\n        range.bytes.getInt(rowOffset(index, STRIDE, SceneNode.OFFSET_GENERATION))");
    let source = drift::seed(
        &source,
        "if (previous != null && previous != node) add(previous)",
        "if (previous == node && previous != null) add(previous)",
    );
    let source = drift::seed(
        &source,
        "Math.addExact(Math.multiplyExact(index, stride), field)",
        "(index * stride + field).also { if (index > Int.MAX_VALUE / stride) throw ArithmeticException() }",
    );
    let previous = "val previous = heldEntry(SceneEntry.visit(entries, index))?.node";
    let source = drift::seed(
        &source,
        previous,
        &format!("heldEntry(SceneEntry.visit(entries, index))\n            {previous}"),
    );
    let mutant = jdk.compile(&compiler, &directory.0, "mutant", &source, &small.harness);
    let bad = reads(&jdk, &mutant, &small.classes).unwrap_err();
    assert!(bad.contains("ByteBuffer.duplicate") && bad.contains("node-"), "{bad}");
    assert!(bad.contains("roots-") && bad.contains("Long.reverseBytes"), "{bad}");
    assert!(bad.contains("getter offset method must use checked arithmetic"), "{bad}");
    println!("Duplicate buffer view and extra primitive read refused by disassembly");
    let wire = directory.0.join("revision");
    let oracle = directory.0.join("oracle");
    fs::write(&wire, &small.wire).unwrap();
    fs::write(&oracle, &small.oracle).unwrap();
    refusal(
        run(
            &jdk,
            &mutant,
            &library,
            "records",
            &["8".as_ref(), wire.as_os_str(), oracle.as_os_str()],
        ),
        "Header.session[0]: expected",
    );
    refusal(
        run(&jdk, &mutant, &library, "unsigned", &[]),
        "the new generation crossed the unsigned high bit",
    );
    refusal(run(&jdk, &mutant, &library, "extent", &[]), "a partial Node row was admitted");
    refusal(
        run(&jdk, &mutant, &library, "tier", &["8".as_ref()]),
        "reassigned visit must name both nodes, 40 held lookups for 24 changed rows",
    );
}
