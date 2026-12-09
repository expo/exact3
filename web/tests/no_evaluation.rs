//! Nothing the web build ships evaluates text (LLP 1207 D6): no `eval` and no `Function`
//! constructor in the runtime sources under `web/src` or in any script the web fixture
//! publishes. Runtime sources are fragments the build joins, so they are read as tokens;
//! published scripts are whole, so they are parsed and read as syntax.
use oxc_ast::ast::Expression;
use oxc_ast::AstKind;
use oxc_span::GetSpan;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

const EVALUATORS: [&str; 2] = ["eval", "Function"];
const GLOBALS: [&str; 3] = ["window", "globalThis", "self"];

fn at(name: &str, text: &str, offset: usize) -> String {
    format!("{name}:{}", text[..offset].matches('\n').count() + 1)
}

/// Every `eval` or `Function` named as code in a source fragment, as `file:line`. Comments,
/// strings, template text and regular expressions are skipped whole, so the selection
/// markers (`/*x{*/`) and both arms of each choice are read; a fragment whose literal or
/// comment does not end is refused, not skipped.
fn source_evaluations(name: &str, text: &str) -> Result<Vec<String>, String> {
    let bytes = text.as_bytes();
    let (mut found, mut at_index, mut previous) = (vec![], 0, b'(');
    let mut templates: Vec<usize> = vec![];
    let unterminated =
        |what: &str, from: usize| format!("{} has an unterminated {what}", at(name, text, from));
    while at_index < bytes.len() {
        let c = bytes[at_index];
        let start = at_index;
        match c {
            b'/' if bytes.get(at_index + 1) == Some(&b'*') => {
                let end = text[at_index + 2..]
                    .find("*/")
                    .ok_or_else(|| unterminated("comment", start))?;
                at_index += end + 4;
                continue;
            }
            b'/' if bytes.get(at_index + 1) == Some(&b'/') => {
                at_index = text[at_index..]
                    .find('\n')
                    .map_or(bytes.len(), |n| at_index + n);
                continue;
            }
            b'/' if !(previous.is_ascii_alphanumeric() || b")]}_$".contains(&previous)) => {
                let (mut class, mut i) = (false, at_index + 1);
                loop {
                    match bytes.get(i) {
                        None | Some(b'\n') => {
                            return Err(unterminated("regular expression", start))
                        }
                        Some(b'\\') => i += 1,
                        Some(b'[') => class = true,
                        Some(b']') => class = false,
                        Some(b'/') if !class => break,
                        _ => {}
                    }
                    i += 1;
                }
                at_index = i + 1;
                while bytes.get(at_index).is_some_and(u8::is_ascii_alphabetic) {
                    at_index += 1;
                }
                previous = b'a';
                continue;
            }
            b'\'' | b'"' => {
                let mut i = at_index + 1;
                while bytes.get(i) != Some(&c) {
                    match bytes.get(i) {
                        None | Some(b'\n') => return Err(unterminated("string", start)),
                        Some(b'\\') => i += 2,
                        _ => i += 1,
                    }
                }
                at_index = i + 1;
                previous = b'a';
                continue;
            }
            b'`' => {
                templates.push(0);
                at_index = template_text(bytes, at_index + 1)
                    .ok_or_else(|| unterminated("template", start))?;
                if bytes[at_index - 1] == b'`' {
                    templates.pop();
                }
                previous = b'a';
                continue;
            }
            b'{' => templates
                .last_mut()
                .into_iter()
                .for_each(|depth| *depth += 1),
            b'}' if templates.last() == Some(&0) => {
                at_index = template_text(bytes, at_index + 1)
                    .ok_or_else(|| unterminated("template", start))?;
                if bytes[at_index - 1] == b'`' {
                    templates.pop();
                }
                previous = b'a';
                continue;
            }
            b'}' => templates
                .last_mut()
                .into_iter()
                .for_each(|depth| *depth -= 1),
            _ if c.is_ascii_alphabetic() || c == b'_' || c == b'$' => {
                while bytes
                    .get(at_index)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
                {
                    at_index += 1;
                }
                if EVALUATORS.contains(&&text[start..at_index]) {
                    found.push(at(name, text, start));
                }
                // A keyword before `/` starts a regular expression, as an operator does.
                let word = &text[start..at_index];
                previous = if [
                    "return", "typeof", "case", "in", "of", "new", "delete", "void", "throw",
                    "yield", "await",
                ]
                .contains(&word)
                {
                    b'('
                } else {
                    b'a'
                };
                continue;
            }
            _ => {}
        }
        if !c.is_ascii_whitespace() {
            previous = c;
        }
        at_index += 1;
    }
    if !templates.is_empty() {
        return Err(format!("{name} has an unterminated template"));
    }
    Ok(found)
}

/// Reads template text from `from` to its closing backquote or its next `${`, returning the
/// index after it.
fn template_text(bytes: &[u8], mut from: usize) -> Option<usize> {
    loop {
        match bytes.get(from)? {
            b'\\' => from += 2,
            b'`' => return Some(from + 1),
            b'$' if bytes.get(from + 1) == Some(&b'{') => return Some(from + 2),
            _ => from += 1,
        }
    }
}

fn is_global(expression: &Expression) -> bool {
    matches!(expression.without_parentheses(), Expression::Identifier(id) if GLOBALS.contains(&id.name.as_str()))
}

/// Every reference to `eval` or `Function` in a whole published script, as `file:line`:
/// a call, a construction or an alias of either, directly or as a property of the global
/// object. A script that does not parse is refused.
fn script_evaluations(name: &str, text: &str, module: bool) -> Result<Vec<String>, String> {
    let allocator = oxc_allocator::Allocator::default();
    let kind = if module {
        oxc_span::SourceType::mjs()
    } else {
        oxc_span::SourceType::cjs()
    };
    let parsed = oxc_parser::Parser::new(&allocator, text, kind).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(format!("{name} does not parse: {error:?}"));
    }
    let built = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    let mut found = vec![];
    for node in built.semantic.nodes().iter() {
        let evaluates = match node.kind() {
            AstKind::IdentifierReference(id) => EVALUATORS.contains(&id.name.as_str()),
            AstKind::StaticMemberExpression(member) => {
                is_global(&member.object) && EVALUATORS.contains(&member.property.name.as_str())
            }
            AstKind::ComputedMemberExpression(member) => {
                is_global(&member.object)
                    && matches!(
                        &member.expression,
                        Expression::StringLiteral(s)
                            if s.value.as_str().is_some_and(|v| EVALUATORS.contains(&v))
                    )
            }
            _ => false,
        };
        if evaluates {
            found.push(at(name, text, node.kind().span().start as usize));
        }
    }
    Ok(found)
}

/// The inline scripts of a document the browser runs: no `type`, a JavaScript type or
/// `module`. An import map and data blocks are not scripts. Returns (body, module).
fn executable_scripts(html: &str) -> Vec<(&str, bool)> {
    let mut scripts = vec![];
    let mut rest = html;
    while let Some(open) = rest.find("<script") {
        let tag_end = open + rest[open..].find('>').expect("a script tag closes");
        let attributes = &rest[open + "<script".len()..tag_end];
        let close = tag_end
            + rest[tag_end..]
                .find("</script>")
                .expect("a script element closes");
        let kind = attributes
            .split_once("type=")
            .map(|(_, value)| {
                value
                    .trim_start_matches(['"', '\''])
                    .split(['"', '\'', ' '])
                    .next()
                    .unwrap_or("")
            })
            .unwrap_or("");
        let classic = [
            "",
            "text/javascript",
            "application/javascript",
            "text/ecmascript",
        ]
        .contains(&kind);
        if (classic || kind == "module") && !attributes.contains("src=") {
            scripts.push((&rest[tag_end + 1..close], kind == "module"));
        }
        rest = &rest[close + "</script>".len()..];
    }
    scripts
}

/// Every evaluation in one published file; a document's executable inline scripts and every
/// published script are parsed whole.
fn published_evaluations(name: &str, text: &str) -> Result<Vec<String>, String> {
    if !name.ends_with(".html") {
        return script_evaluations(name, text, true);
    }
    let mut found = vec![];
    for (index, (body, module)) in executable_scripts(text).into_iter().enumerate() {
        found.extend(script_evaluations(
            &format!("{name} script {}", index + 1),
            body,
            module,
        )?);
    }
    Ok(found)
}

fn runtime_sources() -> Vec<(String, String)> {
    let mut sources: Vec<_> = std::fs::read_dir(root().join("web/src"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "js"))
        .map(|path| {
            let name = format!("web/src/{}", path.file_name().unwrap().to_string_lossy());
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    sources.sort();
    sources
}

fn published(out: &Path) -> Vec<(String, String)> {
    let built = exact_static_web::build(&exact_static_web::Build {
        app: root().join("apps/web-fixture"),
        out: out.to_path_buf(),
        development: false,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    assert!(
        built.result["regions"]["continuation"].is_string(),
        "the fixture publishes a split continuation"
    );
    let mut files: Vec<_> = built
        .artifacts
        .iter()
        .map(|artifact| PathBuf::from(&artifact.path))
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e == "html" || e == "js" || e == "mjs")
        })
        .map(|path| {
            let name = path.strip_prefix(out).unwrap().display().to_string();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    files
}

fn refused_sources(texts: &[(String, String)]) -> Vec<String> {
    let read = texts
        .iter()
        .map(|(name, text)| source_evaluations(name, text));
    read.collect::<Result<Vec<_>, _>>().unwrap().concat()
}

fn refused_published(texts: &[(String, String)]) -> Vec<String> {
    let read = texts
        .iter()
        .map(|(name, text)| published_evaluations(name, text));
    read.collect::<Result<Vec<_>, _>>().unwrap().concat()
}

#[test]
fn web_runtime_sources_and_fixture_publication_evaluate_no_text() {
    let sources = runtime_sources();
    assert!(sources.len() > 20, "the runtime sources are read");
    assert_eq!(refused_sources(&sources), Vec::<String>::new());
    let dir = tempfile::tempdir().unwrap();
    let files = published(&dir.path().join("site"));
    let documents = files.iter().filter(|(n, _)| n.ends_with(".html"));
    let inline: usize = documents
        .clone()
        .map(|(_, text)| executable_scripts(text).len())
        .sum();
    let documents = documents.count();
    let scripts = files.iter().filter(|(n, _)| !n.ends_with(".html")).count();
    println!(
        "NO_EVALUATION sources={} documents={documents} inline={inline} scripts={scripts}",
        sources.len()
    );
    assert!(
        documents >= 8 && inline >= 11 && scripts >= 9,
        "the split publication is read"
    );
    assert_eq!(refused_published(&files), Vec::<String>::new());
}

const SEEDS: [&str; 6] = [
    "eval('0');",
    "eval ('0');",
    "eval/**/('0');",
    "Function('return 0');",
    "new Function('return 0');",
    "const e=globalThis.eval;",
];

#[test]
fn seeded_evaluation_in_a_source_or_a_published_script_is_refused() {
    let sources = runtime_sources();
    let dir = tempfile::tempdir().unwrap();
    let files = published(&dir.path().join("site"));
    let chunk = files
        .iter()
        .position(|(n, _)| n.starts_with("regions/"))
        .expect("a published chunk");
    let document = files
        .iter()
        .position(|(n, text)| n.ends_with(".html") && !executable_scripts(text).is_empty())
        .expect("a document with a script");
    for seed in SEEDS {
        let mut seeded = sources.clone();
        seeded[0].1.push_str(&format!("\n{seed}\n"));
        let line = format!("{}:{}", seeded[0].0, seeded[0].1.lines().count());
        assert_eq!(refused_sources(&seeded), vec![line], "source seed {seed}");
        let mut seeded = files.clone();
        seeded[chunk].1.insert_str(0, seed);
        let line = format!("{}:1", seeded[chunk].0);
        assert_eq!(refused_published(&seeded), vec![line], "chunk seed {seed}");
        let mut seeded = files.clone();
        let opening = seeded[document]
            .1
            .find("<script>")
            .expect("a classic inline script");
        seeded[document]
            .1
            .insert_str(opening + "<script>".len(), seed);
        let refused = refused_published(&seeded);
        assert_eq!(refused.len(), 1, "document seed {seed}: {refused:?}");
        assert!(refused[0].starts_with(&seeded[document].0), "{refused:?}");
    }
}

#[test]
fn reading_names_no_evaluation_in_text_properties_or_data() {
    let control = "const evaluate=1;x.evaluate('0');'eval(';\"Function(\";`eval(${evaluate}`;/eval\\(/.test(s);// eval('0')\n/* new Function */";
    assert_eq!(source_evaluations("control", control), Ok(vec![]));
    assert_eq!(script_evaluations("control", control, true), Ok(vec![]));
    let map = "<script type=\"importmap\">{\"eval\":\"Function\"}</script><script type=\"application/json\">eval(0)</script>";
    assert!(executable_scripts(map).is_empty());
    assert!(
        source_evaluations("open", "'eval(").is_err(),
        "an unterminated string is refused"
    );
    assert!(
        script_evaluations("open", "eval(", false).is_err(),
        "a script that does not parse is refused"
    );
}
