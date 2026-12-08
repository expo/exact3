#![cfg(not(target_arch = "wasm32"))]
//! A post effect's entry runs once for every pixel of a view, so it keeps nothing in
//! scratch memory: no function it reaches declares a local array, structure or
//! matrix, or indexes a value of one at an index it computes at run time. A tiled
//! GPU's compiler keeps such a value in memory rather than registers; on an Adreno
//! 620 the payload copied whole and its slots filled in a loop cost each of Grey
//! box's two post passes about 150 ms at 1080 by 2340 (LLP 1183.014 §3).

use exact_game_post::*;
use exact_game_render_core::Renderer;
use exact_gpu_device::Capabilities;
use naga::{
    AddressSpace, Block, Expression, Function, Handle, Module, ShaderStage, Statement, TypeInner,
};

/// The post shader a renderer holding `post` assembles.
fn text(post: impl exact_game_render_core::Producer) -> String {
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    renderer.add(post);
    renderer
        .shaders()
        .into_iter()
        .find(|shader| shader.name == "post")
        .expect("the post shader")
        .text
}

/// Every value a post fragment entry would keep in scratch memory, named by entry and
/// function, and how many fragment entries were read.
fn scratch(text: &str) -> (Vec<String>, Vec<String>) {
    let module = naga::front::wgsl::parse_str(text)
        .unwrap_or_else(|error| panic!("post shader: {}", error.emit_to_string(text)));
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|error| panic!("post shader is invalid: {error}"));
    let mut found = Vec::new();
    let mut entries = Vec::new();
    for (index, entry) in module.entry_points.iter().enumerate() {
        if entry.stage != ShaderStage::Fragment {
            continue;
        }
        entries.push(entry.name.clone());
        let at = entry.name.clone();
        held(
            &module,
            &entry.function,
            info.get_entry_point(index),
            &at,
            &mut found,
        );
        let mut called = Vec::new();
        let mut seen = std::collections::HashSet::new();
        calls(&entry.function.body, &mut called);
        while let Some(function) = called.pop() {
            if !seen.insert(function) {
                continue;
            }
            let f = &module.functions[function];
            let name = format!("{at} > {}", f.name.as_deref().unwrap_or("?"));
            held(&module, f, &info[function], &name, &mut found);
            calls(&f.body, &mut called);
        }
    }
    (found, entries)
}

fn aggregate(inner: &TypeInner) -> bool {
    matches!(
        inner,
        TypeInner::Array { .. } | TypeInner::Struct { .. } | TypeInner::Matrix { .. }
    )
}

fn pointed_aggregate(module: &Module, inner: &TypeInner) -> bool {
    match inner {
        TypeInner::Pointer { base, space }
            if matches!(
                space,
                AddressSpace::Function | AddressSpace::Private | AddressSpace::WorkGroup
            ) =>
        {
            aggregate(&module.types[*base].inner)
        }
        other => aggregate(other),
    }
}

/// What one function keeps in scratch memory.
fn held(
    module: &Module,
    function: &Function,
    info: &naga::valid::FunctionInfo,
    at: &str,
    found: &mut Vec<String>,
) {
    for (_, local) in function.local_variables.iter() {
        if aggregate(&module.types[local.ty].inner) {
            found.push(format!(
                "{at}: local `{}` is an aggregate",
                local.name.as_deref().unwrap_or("?")
            ));
        }
    }
    for (_, expression) in function.expressions.iter() {
        if let Expression::Access { base, .. } = expression {
            if pointed_aggregate(module, info[*base].ty.inner_with(&module.types)) {
                found.push(format!("{at}: an aggregate value indexed at run time"));
            }
        }
    }
}

/// Each function a block calls, nested blocks included.
fn calls(block: &Block, out: &mut Vec<Handle<Function>>) {
    for statement in block.iter() {
        match statement {
            Statement::Call { function, .. } => out.push(*function),
            Statement::Block(inner) => calls(inner, out),
            Statement::If { accept, reject, .. } => {
                calls(accept, out);
                calls(reject, out);
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                calls(body, out);
                calls(continuing, out);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    calls(&case.body, out);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn post_entries_keep_nothing_in_scratch_memory() {
    let shaders = [
        ("lit builtins", text(post!(lit; builtins))),
        ("builtins", text(post!(Vignette, Grade, ToneMap, Outline))),
        ("vignette and bloom", text(post!(Vignette, Bloom))),
        (
            "lit, bloom and occlusion",
            text(post!(lit; builtins, Bloom, AmbientOcclusion)),
        ),
        (
            "lit, agx and aerial perspective",
            text(post!(lit; builtins, Bloom, AerialPerspective, AgX)),
        ),
    ];
    for (name, text) in &shaders {
        let (found, entries) = scratch(text);
        assert!(!entries.is_empty(), "{name}: no post entry was read");
        assert!(found.is_empty(), "{name}: {found:#?}");
    }
}

/// The seed: an entry that copies its payload whole and fills its slots in a loop,
/// including the lit colour-only entries that Grey box draws.
#[cfg(debug_assertions)]
#[test]
fn seeded_a_copied_payload_is_refused() {
    let (found, entries) = scratch(&text(Post::builtins().lit()));
    assert!(
        entries.len() >= 7 && found.is_empty(),
        "{} entries: {found:#?}",
        entries.len()
    );
    let seeded = text(Post::builtins().lit().seeded(PostSeed::PayloadCopied));
    let (found, entries) = scratch(&seeded);
    let post_entries: Vec<&String> = entries
        .iter()
        .filter(|name| name.starts_with("post_fragment_"))
        .collect();
    assert!(post_entries.len() >= 7, "entries: {post_entries:#?}");
    for entry in post_entries {
        let at = format!("{entry}:");
        for refusal in [
            "local `values` is an aggregate",
            "an aggregate value indexed at run time",
        ] {
            assert!(
                found
                    .iter()
                    .any(|f| f.starts_with(&at) && f.ends_with(refusal)),
                "{at} {refusal} was not refused: {found:#?}"
            );
        }
    }
}
