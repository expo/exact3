//! `exact-web-js js <app.contract | app.plan> -o <dir>` — the JS target's
//! compiler backend: a plan (compiled here, or a baked `app.plan` from
//! `host/web/build.mjs`, whose resources carry their build-time answers)
//! becomes `app.js` (an ES module over `rt.js`) and `app.css` (the static
//! rows, as the live web host's CSS); a Contract's plan is written beside
//! them as `app.plan`.
//!
//! It lives beside the web host rather than in `contract`'s CLI because it
//! reuses the host's element and CSS rules (`exact_web::host::template`),
//! and `exact-web` already depends on `contract`.

mod aria_tests;
mod base_scale;
#[cfg(test)]
mod base_scale_tests;
#[cfg(test)]
mod budget_tests;
mod calls;
mod canvas;
mod code;
mod emit;
#[cfg(test)]
mod emit_tests;
mod events;
mod faces;
mod facts;
#[cfg(test)]
mod field_tests;
mod inspect;
#[cfg(test)]
mod inspect_tests;
#[cfg(test)]
mod instances_tests;
#[cfg(test)]
mod lower_tests;
mod measures;
#[cfg(test)]
mod measures_tests;
mod modes;
#[cfg(test)]
mod modes_tests;
#[cfg(test)]
mod module_tests;
mod paint;
#[cfg(test)]
mod paint_tests;
mod presence;
#[cfg(test)]
mod presence_tests;
mod publish;
#[cfg(test)]
mod reader_tests;
mod reads;
mod sized;
mod style;
mod svg_lengths;
mod symbols;
mod timelines;

use std::process::ExitCode;

const USAGE: &str =
    "usage: exact-web-js js <app.contract | app.plan> -o <dir> [--dump] [--sites] [--dev-reload] [--app <dir>] [--stage-plan]\n       exact-web-js normalize-grants <file>\n       exact-web-js design <app.contract> <design text file, or - for stdin>\n       exact-web-js design-serve <app.contract>\n       exact-web-js inspect-table <app.plan> <out.json>";

/// `inspect-table <app.plan> <out.json>` (LLP 1122 T2b, the JS target): the
/// plan's inspect table (inspect.rs), made when the dev loop is first asked
/// for it, not by every build: seconds for a large app.
fn inspect_table(plan: &str, out: &str) -> ExitCode {
    exact_web::link(exact_web_capabilities::ALL);
    exact_kernel::style::roles::set_column(exact_kernel::style::roles::Column::Neutral);
    let _every = modes::every(true);
    let written = std::fs::read(plan)
        .map_err(|e| e.to_string())
        .and_then(|bytes| exact_plan::Plan::decode(&bytes).map_err(|e| format!("{e:?}")))
        .and_then(|plan| emit::Sites::new(&plan).and_then(|sites| inspect::table(&plan, &sites)))
        .and_then(|table| std::fs::write(out, table).map_err(|e| e.to_string()));
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{plan}: {e}");
            ExitCode::from(1)
        }
    }
}

/// `design <app.contract> <file | ->` (LLP 1121 D13): a scrub's
/// design, the text (`-`: stdin) compiled in place of the app's design file, as a
/// development build's `dev-design.json` says it, on stdout. Nothing is
/// written.
fn scrub_design(input: &std::path::Path, text: &str) -> ExitCode {
    exact_web::link(exact_web_capabilities::ALL);
    exact_kernel::style::roles::set_column(exact_kernel::style::roles::Column::Neutral);
    let read = if text == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(text)
    };
    let (Some(path), Ok(text)) = (contract::design_path(input), read) else {
        eprintln!("{}: no design, or the text unreadable", input.display());
        return ExitCode::from(1);
    };
    match contract::CompileCtx::default()
        .with_design_text(&path, text)
        .compile_path_all_inline(input, false)
    {
        Ok((plan, _)) => {
            let _every = modes::every(true);
            println!("{}", modes::design(&plan));
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in errors {
                eprintln!("{e}");
            }
            ExitCode::from(1)
        }
    }
}

/// `design-serve <app.contract>` (LLP 1121 D13): a scrub's frames, resident.
/// One JSON request a line on stdin, `{id, key, patch: [[name, [css…]]…]}`:
/// the app compiled once with its design file as it is on disk (again when
/// `key`, the shape and digest of the design the dev loop runs, is not the
/// one it holds),
/// each patched row's value set per full app tuple on that plan, answered
/// `{id, digest, structure, tokens}`: the patched design's digest, its
/// structure (`modes::structure`, which the dev loop's scrub refuses a
/// change of) and the rows of the tokens it patched, as `design` gives them.
/// `{id, fallback}` when it cannot patch the frame (the plan it compiled is
/// not `key`'s, or a row would gain or lose its slices), `{id, error}` when
/// the app does not compile. Nothing is written.
fn design_serve(input: &std::path::Path) -> ExitCode {
    use std::io::{BufRead, Write};
    exact_web::link(exact_web_capabilities::ALL);
    exact_kernel::style::roles::set_column(exact_kernel::style::roles::Column::Neutral);
    let _every = modes::every(true);
    let mut held: Option<(String, exact_plan::Plan, modes::Declared)> = None;
    let mut out = std::io::stdout();
    // What this process holds of the wide colour table between frames:
    // nothing (a plan keeps its colours as text).
    let holder = exact_kernel::style::wide::Holder::new();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let request: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        let id = request["id"].clone();
        let key = request["key"].as_str().unwrap_or_default().to_string();
        if held.as_ref().is_none_or(|(k, ..)| *k != key) {
            held = None;
            match contract::compile_path_all_inline(input, false) {
                Ok((plan, _)) => {
                    let tokens = exact_runner::design::tokens(&plan);
                    let digest = format!(
                        "{} {}",
                        exact_runner::design::shape(&plan),
                        exact_runner::design::digest(&tokens)
                    );
                    let declared = modes::Declared::of(&plan);
                    held = Some((digest, plan, declared));
                }
                Err(errors) => {
                    let message: Vec<String> = errors.iter().map(ToString::to_string).collect();
                    let _ = writeln!(
                        out,
                        "{}",
                        serde_json::json!({"id": id, "error": message.join("\n")})
                    );
                    continue;
                }
            }
        }
        let reply = match &held {
            Some((digest, plan, declared)) if *digest == key => {
                let values: Vec<(String, Vec<String>)> =
                    serde_json::from_value(request["patch"].clone()).unwrap_or_default();
                let names: Vec<String> = values.iter().map(|(n, _)| n.clone()).collect();
                patched(plan, &values).map_or_else(
                    || serde_json::json!({"id": id, "fallback": true}),
                    |next| {
                        // The runner's theme-table cache knows a plan by its
                        // buffers, which a patched copy may reuse: started over.
                        let _ = exact_runner::bridge::role_overrides(&next);
                        let tokens = exact_runner::design::tokens(&next);
                        let structure = modes::structure_of(plan, &next);
                        serde_json::json!({"id": id, "digest": exact_runner::design::digest(&tokens), "structure": structure, "tokens": modes::rows(&next, declared, Some(&names))})
                    },
                )
            }
            _ => serde_json::json!({"id": id, "fallback": true}),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
        // The frame's wide colours are text in its reply now: this process
        // holds none, so the table may sweep them (a sweep waits for a
        // holder, and this one's empty mark closes the frame's batch).
        holder.publish(exact_kernel::style::wide::WideMark::default());
    }
    ExitCode::SUCCESS
}

/// `plan` with each row of `values` set per full app tuple (the first its
/// value), or none when a row would gain or lose its slices. A name with no
/// row changes nothing.
fn patched(plan: &exact_plan::Plan, values: &[(String, Vec<String>)]) -> Option<exact_plan::Plan> {
    let mut plan = plan.clone();
    for (name, css) in values {
        let Some(i) = plan.theme.iter().position(|r| plan.str(r.name) == name) else {
            continue;
        };
        let first = css.first()?;
        let (start, len) = (
            plan.theme[i].slices.start as usize,
            plan.theme[i].slices.len as usize,
        );
        let varies = css.iter().any(|c| c != first);
        if varies != (len > 0) || varies && css.len() != len {
            return None;
        }
        let mut intern = |text: &str| {
            plan.strings.push(text.to_string());
            exact_plan::StrId(plan.strings.len() as u32 - 1)
        };
        let value = intern(first);
        let slices: Vec<exact_plan::StrId> = if varies {
            css.iter().map(|c| intern(c)).collect()
        } else {
            Vec::new()
        };
        plan.theme[i].value = value;
        for (k, s) in slices.into_iter().enumerate() {
            plan.theme_slices[start + k].value = s;
        }
    }
    Some(plan)
}

fn main() -> ExitCode {
    if let Err(e) = contract::root::find_for_executable() {
        eprintln!("exact-web-js: {e}");
        return ExitCode::from(2);
    }
    // `--sites` (a development build): each element names its plan node, and
    // a Contract compiled here leaves its source map beside the plan.
    let all: Vec<String> = std::env::args().skip(1).collect();
    if let [cmd, file] = all.as_slice() {
        if cmd == "design-serve" {
            return design_serve(std::path::Path::new(file));
        }
        if cmd == "normalize-grants" {
            return match std::fs::read_to_string(file) {
                Ok(spec) => {
                    // The web build uses the runner's grant admission policy.
                    match exact_runner::auth::session_grant_refusal(&spec) {
                        Some(refusal) => println!("{}", serde_json::json!({ "error": refusal })),
                        None => {
                            let mut set: serde_json::Value =
                                serde_json::from_str(&exact_runner::grants::normalized_json(&spec))
                                    .expect("normalized grants JSON");
                            set["keepsNoAnswers"] =
                                exact_runner::device::keeps_no_answers(&spec).into();
                            println!("{set}");
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{file}: {error}");
                    ExitCode::from(1)
                }
            };
        }
    }
    if let [cmd, input, text] = all.as_slice() {
        if cmd == "design" {
            return scrub_design(std::path::Path::new(input), text);
        }
        if cmd == "inspect-table" {
            return inspect_table(input, text);
        }
    }
    let sites = all.iter().any(|a| a == "--sites");
    let dev_reload = all.iter().any(|a| a == "--dev-reload");
    let stage_plan = all.iter().any(|a| a == "--stage-plan");
    // `--app <dir>`: the app a baked plan is of, whose design's `exports`
    // bound the declarations' token union (LLP 1121 D7).
    let value = |flag| {
        all.iter()
            .position(|a| a == flag)
            .and_then(|i| all.get(i + 1).cloned())
    };
    let app = value("--app");
    let manifest_file = value("--manifest-snapshot");
    if all.iter().any(|arg| arg == "--manifest-snapshot")
        && manifest_file
            .as_deref()
            .is_none_or(|file| file.starts_with("--"))
    {
        eprintln!("--manifest-snapshot needs the path to the captured manifest, or - for an absent manifest");
        return ExitCode::from(2);
    }
    let mut skip = false;
    let args: Vec<String> = all
        .into_iter()
        .filter(|a| {
            let option = matches!(a.as_str(), "--app" | "--manifest-snapshot");
            let dropped = skip || option;
            skip = option;
            !dropped && !matches!(a.as_str(), "--sites" | "--dev-reload" | "--stage-plan")
        })
        .collect();
    let (input, out, dump) = match args.as_slice() {
        [cmd, input, o, out] if cmd == "js" && o == "-o" => (input, out, false),
        [cmd, input, o, out, d] if cmd == "js" && o == "-o" && d == "--dump" => (input, out, true),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    // The stylesheet is the live host's CSS for any plan: every grammar
    // (animations, clip paths and filters, gradients, drag timelines) is
    // linked, as the render host links them (LLP 1047 D7).
    exact_web::link(exact_web_capabilities::ALL);
    // Direct compiler invocations use the same roles and metrics as web builds.
    exact_kernel::style::roles::set_column(exact_kernel::style::roles::Column::Neutral);
    let path = std::path::Path::new(input);
    // The dev loop watches every package the Contract reads (LLP 1091 D10),
    // even when this compile fails: the fix may be in the library.
    let dev_sources = if dev_reload && !input.ends_with(".plan") {
        let graph = contract::source_graph(path);
        let mut roots: Vec<String> = graph
            .packages
            .iter()
            .map(|package| package.root.display().to_string())
            // The nearest directory that exists, for a file looked for and
            // not found — but only inside a package or a `node_modules`: never
            // the app (already watched) or a directory above it.
            .chain(graph.consulted.iter().filter_map(|consulted| {
                let dir = consulted.ancestors().skip(1).find(|dir| dir.is_dir())?;
                // A consulted manifest's directory is a package even when
                // resolution then refused it.
                let manifest =
                    consulted.ends_with("package.json") && consulted.parent() == Some(dir);
                let inside = manifest
                    || graph.packages.iter().any(|p| dir.starts_with(&p.root))
                    || dir.components().any(|c| c.as_os_str() == "node_modules");
                inside.then(|| dir.display().to_string())
            }))
            .collect();
        roots.sort();
        roots.dedup();
        // Where a `node_modules` that is not there yet would be made: the
        // loop watches these directories (not their trees) for its creation.
        // Entries to watch in a directory without its tree: a `node_modules`
        // not made yet (an install makes it), and an install that is a link
        // (retargeting it is an edit no file inside sees).
        let mut shallow: Vec<(String, String)> = Vec::new();
        for consulted in &graph.consulted {
            if let Some(modules) = consulted
                .ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "node_modules"))
            {
                if let Some(parent) = modules.parent().filter(|p| !modules.exists() && p.is_dir()) {
                    shallow.push((parent.display().to_string(), "node_modules".into()));
                }
            }
            // Every link on the way to it — the install, a linked
            // node_modules, a linked scope — is one entry of its directory.
            for dir in consulted.ancestors().skip(1) {
                let link = std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink());
                if let (true, Some(parent), Some(name)) = (link, dir.parent(), dir.file_name()) {
                    shallow.push((
                        parent.display().to_string(),
                        name.to_string_lossy().into_owned(),
                    ));
                }
            }
        }
        shallow.sort();
        shallow.dedup();
        let list = |dirs: &[String]| {
            dirs.iter()
                .map(|r| format!("{r:?}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let pairs = shallow
            .iter()
            .map(|(dir, name)| format!("[{dir:?},{name:?}]"))
            .collect::<Vec<_>>()
            .join(",");
        // Every source by path: one in a dot directory the app's watcher
        // would otherwise skip is still an input.
        // And every path resolution looked at, as written: a link in a dot
        // directory is watched by its own path.
        let sources: Vec<String> = graph
            .sources
            .iter()
            .filter(|s| s.path.is_absolute())
            .map(|s| s.path.display().to_string())
            .chain(graph.consulted.iter().map(|c| c.display().to_string()))
            .collect();
        let json = format!(
            "{{\"packages\":[{}],\"shallow\":[{}],\"sources\":[{}]}}\n",
            list(&roots),
            pairs,
            list(&sources)
        );
        Some(json)
    } else {
        None
    };
    let watch = || {
        if let Some(json) = dev_sources.as_ref() {
            let dir = std::path::Path::new(out);
            if std::fs::create_dir_all(dir).is_ok() {
                let _ = contract::publish_plan_output(
                    &dir.join("app.plan"),
                    None,
                    [(
                        dir.join("dev-sources.json").as_path(),
                        Some(json.as_bytes()),
                    )],
                );
            }
        }
    };
    let manifest_bytes = match manifest_file.as_deref().filter(|name| *name != "-") {
        Some(file) => match std::fs::read(file) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                eprintln!("{file}: {error}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let captured = manifest_file
        .as_deref()
        .map(|name| contract::CapturedManifest {
            bytes: manifest_bytes.as_deref(),
            generated: std::path::Path::new(name).ends_with(".shells/app.json"),
        });
    let mut map = None;
    let mut saved_bytes = None;
    let selected_app = app.as_deref().map(std::path::Path::new);
    let app_dir = selected_app.unwrap_or_else(|| {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
    });
    // The compiler's warnings, as `contract build` prints them: a build says
    // them too, and counts them, or they reach no one (LLP 1116.004 D7).
    let mut warned = Vec::new();
    let mut plan = if input.ends_with(".plan") {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{input}: {e}");
                return ExitCode::from(1);
            }
        };
        match exact_plan::Plan::decode(&bytes) {
            Ok(p) => {
                saved_bytes = Some(bytes);
                p
            }
            Err(e) => {
                // Another format's plan: most often one a stale `target/debug/contract` wrote (the
                // host tests compile with it), which says nothing on its own.
                let stale = matches!(
                    e,
                    exact_plan::PlanError::FormatDigestMismatch { .. }
                        | exact_plan::PlanError::UnsupportedVersion(_)
                );
                let hint = if stale {
                    " (the plan was written by a compiler built from another plan format, often a stale target/debug/contract: `cargo build -p contract`, then write the plan again)"
                } else {
                    ""
                };
                eprintln!("{input}: {e}{hint}");
                return ExitCode::from(1);
            }
        }
    } else {
        // Every refusal, each naming its own file, as `contract build` prints them.
        let (compiled, warnings) =
            contract::compile_web_source_captured(path, selected_app, true, captured);
        warned = warnings;
        match compiled {
            Ok((p, m)) => {
                // The native bake's refusals, here too: this build bakes
                // nothing, and a plan every native build refuses must not
                // pass the web loop.
                if let Err(e) = contract::check(&p) {
                    watch();
                    match &m {
                        Some(m) => eprintln!("{}", m.bake_error(&e)),
                        None => eprintln!("{input}: {e}"),
                    }
                    return ExitCode::from(1);
                }
                map = m;
                p
            }
            Err(errors) => {
                watch();
                for e in errors {
                    eprintln!("{e}{}", contract::excerpt(&e));
                }
                return ExitCode::from(1);
            }
        }
    };
    if let Some(name) = exact_runner::runner::account_source(&plan) {
        eprintln!(
            "{input}: the web host cannot answer `{name}`; select a host with account support"
        );
        return ExitCode::from(1);
    }
    let checked = if let Some(map) = &map {
        contract::check_plan_target(&plan, "web", Some(map), path).map(|()| {
            let (manifest, _) = map
                .admitted_manifest()
                .expect("publication holds its admitted manifest");
            (
                contract::web_package_bindings(&plan, map, manifest),
                None,
                None,
            )
        })
    } else {
        let carried = if stage_plan {
            match carried_plans(path) {
                Ok(entries) => entries,
                Err(error) => {
                    eprintln!("{error}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            Vec::new()
        };
        contract::admit_saved_web_plan(
            &plan,
            saved_bytes.as_deref().unwrap(),
            path,
            app_dir,
            captured,
            &carried,
        )
        .map(|(_, bindings, admission, declarations)| (bindings, Some(admission), declarations))
    };
    let (bindings, admission, saved_declarations) = match checked {
        Ok(checked) => checked,
        Err(errors) => {
            for error in errors {
                if map.is_some() {
                    eprintln!("{error}{}", contract::excerpt(&error));
                } else {
                    eprintln!("{error}");
                }
            }
            return ExitCode::from(1);
        }
    };
    // A precompiled plan's bake of a credentialed answer, or of one that
    // reads it, is one account's: no output of this build carries it.
    plan.clear_account_initials(&plan.resource_sources());
    // Refresh signatures come from the same loaded program as the app.
    let declarations = match (&map, saved_declarations) {
        (Some(map), _) => map
            .publication_declarations(&plan, true, selected_app.is_some())
            .map(|types| {
                let types = types.expect("web builds write declarations");
                (types.text, types.replay)
            }),
        (None, Some(types)) => Ok((types, true)),
        (None, None) => contract::typescript(&plan).map(|types| (types, false)),
    };
    let (typescript, retain_declarations) = match declarations {
        Ok(types) => types,
        Err(error) => {
            eprintln!("app.contract.d.ts: {error}");
            return ExitCode::from(1);
        }
    };
    if dump {
        dump_plan(&plan);
    }
    match emit::emit(&plan, sites, dev_reload) {
        Ok(out_files) => {
            let dir = std::path::Path::new(out);
            // The build writes its own plans (`app.plan`, and `app.bind.plan`
            // without the bake's answers), neither of which may replace the
            // precompiled plan it read.
            let same = |a: &std::path::Path, b: &std::path::Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
            if let Some(name) = ["app.plan", "app.bind.plan"]
                .into_iter()
                .find(|name| same(path, &dir.join(name)))
            {
                eprintln!("{out}: the output directory's {name} is the input plan {input}; write the pages to another directory");
                return ExitCode::from(1);
            }
            let encoded = plan.encode();
            let sanitized = saved_bytes
                .as_deref()
                .is_some_and(|raw| raw != encoded.as_slice());
            let write_plan = saved_bytes.is_none() || stage_plan || sanitized;
            let plan_bytes = write_plan.then_some(encoded.as_slice());
            let publication = write_plan.then(|| {
                let bytes = plan_bytes.expect("written plan carries plan bytes");
                let locations = map.as_ref().map(|map| map.json(bytes));
                let admission = match admission {
                    Some(sidecar) if sanitized => {
                        let mut value: serde_json::Value =
                            serde_json::from_str(&sidecar).expect("saved admission is JSON");
                        value["digest"] = contract::plan_digest(bytes).into();
                        value.to_string()
                    }
                    Some(sidecar) => sidecar,
                    None => {
                        let map = map.as_ref().expect("source publication holds its map");
                        let declarations = retain_declarations.then(|| typescript.clone());
                        contract::saved_package_admission(bytes, map, declarations)
                    }
                };
                (locations, admission)
            });
            if let Err(error) = publish::install(
                dir,
                &plan,
                &out_files,
                &typescript,
                plan_bytes,
                publication,
                dev_reload,
                dev_sources,
                bindings,
            ) {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
            let (web, rest): (Vec<_>, Vec<_>) = warned.iter().partition(|w| contract::web_only(w));
            for w in rest {
                eprintln!("{w}");
            }
            if let Some(first) = web.first() {
                eprintln!("{}", contract::web_only_line(&first.to_string(), web.len()));
            }
            for w in &out_files.warnings {
                eprintln!("warning: {w}");
            }
            let notes = warned.iter().filter(|w| contract::information(w)).count();
            let count = warned.len() - notes + out_files.warnings.len();
            let notes = match notes {
                0 => String::new(),
                1 => ", 1 note".into(),
                n => format!(", {n} notes"),
            };
            println!(
                "{out}: app.js {} B, app.css {} B, {count} warning{}{notes}",
                out_files.js.len(),
                out_files.css.len(),
                if count == 1 { "" } else { "s" }
            );
            if let Some(map) = &map {
                let costs = map.component_code_costs(&plan);
                let top: Vec<_> = costs
                    .iter()
                    .take(5)
                    .map(|(name, instances, bytes)| {
                        format!(
                            "{name}: {bytes} B ({instances} instance{})",
                            if *instances == 1 { "" } else { "s" }
                        )
                    })
                    .collect();
                println!(
                    "  own plan code by component (shared bodies counted per use): {}",
                    top.join(", ")
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            // A refusal at a plan node is said at its source, as `contract build`
            // says an error (LLP 1143 D3). A production build compiled no map,
            // so it compiles one now, on this failing path only.
            if map.is_none() && !input.ends_with(".plan") {
                map = contract::compile_path_all_with_warnings_inline(path, true)
                    .0
                    .ok()
                    .and_then(|(_, m)| m);
            }
            match map.as_ref().and_then(|m| at_source(&e, m)) {
                Some(located) => eprintln!("{located}{}", contract::excerpt(&located)),
                None => eprintln!("{input}: {e}"),
            }
            ExitCode::from(1)
        }
    }
}

fn carried_plans(input: &std::path::Path) -> std::io::Result<Vec<(String, std::path::PathBuf)>> {
    let directory = input.with_file_name("plans");
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut plans = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "plan") {
            let kind = path
                .file_stem()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "saved entry kind must be UTF-8",
                    )
                })?;
            plans.push((kind.to_owned(), path));
        }
    }
    plans.sort();
    Ok(plans)
}

/// An emit refusal that names its plan node (`node 12: …`), resolved through
/// the development source map to the declaration and its call sites.
fn at_source(refusal: &str, map: &contract::SourceMap) -> Option<contract::CompileError> {
    let (node, message) = refusal.strip_prefix("node ")?.split_once(": ")?;
    let site = exact_plan::NodesId(node.parse().ok()?);
    let located = map.bake_error(&contract::BakeError::Lint {
        id: "web-target",
        message: message.to_string(),
        site: Some(site),
    });
    located.file.is_some().then_some(located)
}

fn dump_plan(plan: &exact_plan::Plan) {
    use crate::code::{Scope, Uses};
    use exact_kernel::NodeType;
    let mut uses = Uses::default();
    let s = Scope::default();
    let f = |code: exact_plan::Code, uses: &mut Uses, scope: &Scope, params: usize| {
        code::function(plan, plan.code(code), scope, params, uses)
            .unwrap_or_else(|e| format!("<{e}>"))
    };
    eprintln!("router: {:?}", plan.router);
    for (i, r) in plan.slots.iter().enumerate() {
        eprintln!(
            "slot {i} {} = {}",
            plan.str(r.name),
            f(r.init, &mut uses, &s, 0)
        );
    }
    for (i, r) in plan.derives.iter().enumerate() {
        eprintln!(
            "derive {i} {} = {}",
            plan.str(r.name),
            f(r.body, &mut uses, &s, 0)
        );
    }
    for (i, r) in plan.resources.iter().enumerate() {
        eprintln!(
            "resource {i} {} = {}(..{})",
            plan.str(r.name),
            plan.str(r.source),
            r.args.len
        );
    }
    let a = Scope {
        action: true,
        ..Scope::default()
    };
    for (i, r) in plan.actions.iter().enumerate() {
        eprintln!(
            "action {i} {} = {}",
            plan.str(r.name),
            f(r.body, &mut uses, &a, r.params.len as usize)
        );
    }
    let view = exact_plan::PlanView::new(plan);
    for (i, r) in plan.regions.iter().enumerate() {
        let rid = exact_plan::RegionsId(i as u32);
        eprintln!(
            "region {i} {:?} parent {:?} arm {:?} order {} arms {:?}",
            r.kind,
            view.region_parent(rid),
            view.region_arm(rid),
            view.region_order(rid),
            view.region_arms(rid)
        );
    }
    for (i, n) in plan.nodes.iter().enumerate() {
        let nid = exact_plan::NodesId(i as u32);
        eprintln!(
            "node {i} type {:?} parent {:?} arm {:?} order {} bindings {} handlers {}",
            NodeType::from_wire(n.node_type),
            view.node_parent(nid),
            view.node_arm(nid),
            view.node_order(nid),
            n.bindings.len,
            n.handlers.len
        );
    }
}
