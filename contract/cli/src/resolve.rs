//! Where a `use` specifier leads (LLP 1091 D8/D9): `./` and `../` paths
//! inside the using file's root (its app, or its package), `exact:` modules
//! built into the compiler, app-owned packages, and installed packages.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The modules every app can name without installing anything.
const BUILTINS: &[(&str, &str)] = &[
    ("exact:motion", include_str!("../../lib/motion.contract")),
    ("exact:content", include_str!("../../lib/content.contract")),
];

/// Where a loaded source came from: what bounds its own relative uses, and
/// what a capture or a watch must take with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A file of the app, bounded by the app's directory.
    App,
    /// A file of an installed package, bounded by the package's directory.
    Package {
        /// The package's name, as `use` writes it.
        name: String,
        /// The package's version, as its `package.json` says.
        version: String,
        /// The package's directory, canonical.
        root: PathBuf,
        /// The `package.json` the resolution read.
        manifest: PathBuf,
    },
    /// An `exact:` module, compiled in.
    Builtin,
    /// A schema selected by exact package identity, from the SDK or the app.
    Pinned(String),
}

impl Origin {
    /// The directory this source's relative uses must stay inside.
    pub(crate) fn root<'a>(&'a self, app_root: &'a Path) -> Option<&'a Path> {
        match self {
            Origin::App => Some(app_root),
            Origin::Package { root, .. } => Some(root),
            Origin::Builtin | Origin::Pinned(_) => None,
        }
    }
}

/// A resolved specifier: the file's identity (its canonical path, or the
/// `exact:` name), its text when compiled in, and its origin.
pub(crate) struct Resolved {
    pub(crate) key: PathBuf,
    pub(crate) builtin: Option<&'static str>,
    pub(crate) origin: Origin,
}

impl Resolved {
    pub(crate) fn read(&self, app: &Path) -> io::Result<String> {
        self.read_in(None, app)
    }

    pub(crate) fn read_in(
        &self,
        policy: Option<&mut crate::workspace_policy::ActivePolicy>,
        app: &Path,
    ) -> io::Result<String> {
        if let Origin::Pinned(id) = &self.origin {
            if id.starts_with("local/") {
                return exact_module_schema::local::declaration(app, id)
                    .map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why));
            }
            return crate::workspace_policy::read_bounded_under(
                policy,
                &pinned_declarations(),
                &self.key,
                true,
            );
        }
        let root = self
            .origin
            .root(app)
            .ok_or_else(|| exact_filesystem::refuse("built-ins have no source file"))?;
        read_under_in(policy, root, &self.key)
    }
}

/// The key was resolved within this root. Open each canonical component
/// through an owned parent so later pathname changes cannot redirect the read.
pub(crate) fn read_under(root: &Path, key: &Path) -> io::Result<String> {
    read_under_in(None, root, key)
}

pub(crate) fn read_under_in(
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    root: &Path,
    key: &Path,
) -> io::Result<String> {
    crate::workspace_policy::read_bounded_under(policy, root, key, false)
}

/// A refusal: its id and message; the caller adds the span.
pub(crate) type Refusal = (&'static str, String);

/// Resolve `spec`, written in a file in `dir` whose origin is `from`.
/// Every `package.json` a resolution reads is pushed to `consulted`, even
/// when it then refuses: a watcher must see the manifest a fix will edit.
pub(crate) fn resolve(
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
) -> Result<Resolved, Refusal> {
    resolve_in(None, spec, dir, from, app_root, consulted)
}

pub(crate) fn resolve_in(
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
) -> Result<Resolved, Refusal> {
    resolve_within_in(policy, spec, dir, from, app_root, consulted, false)
}

pub(crate) fn resolve_within(
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
    bounded: bool,
) -> Result<Resolved, Refusal> {
    resolve_within_in(None, spec, dir, from, app_root, consulted, bounded)
}

pub(crate) fn resolve_within_in(
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
    bounded: bool,
) -> Result<Resolved, Refusal> {
    resolve_reading_in(
        ResolveInputs {
            policy,
            contract_overlays: None,
        },
        spec,
        dir,
        from,
        app_root,
        consulted,
        bounded,
        &mut None,
    )
}

/// Inputs available only while compiling a session's source graph.
pub(crate) struct ResolveInputs<'a> {
    pub(crate) policy: Option<&'a mut crate::workspace_policy::ActivePolicy>,
    pub(crate) contract_overlays: Option<&'a BTreeMap<PathBuf, Arc<str>>>,
}

/// A file a `use` leads to that cannot be read: a file of the importer's
/// tree by its path, or a package's export by its public `name/relative`.
pub(crate) enum Unreadable {
    Path(PathBuf),
    Export(String),
}

/// [`resolve_within`], setting `unreadable` to the file `spec` leads to when
/// that file cannot be read, so a refusal can name it.
pub(crate) fn resolve_reading_in(
    inputs: ResolveInputs<'_>,
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
    bounded: bool,
    unreadable: &mut Option<Unreadable>,
) -> Result<Resolved, Refusal> {
    if spec.starts_with("exact:") {
        return BUILTINS
            .iter()
            .find(|(name, _)| *name == spec)
            .map(|(name, text)| Resolved {
                key: PathBuf::from(name),
                builtin: Some(text),
                origin: Origin::Builtin,
            })
            .ok_or_else(|| {
                let known: Vec<_> = BUILTINS.iter().map(|(n, _)| format!("`{n}`")).collect();
                (
                    "contract-use-builtin",
                    format!(
                        "no built-in module `{spec}`; the built-ins are {}",
                        known.join(", ")
                    ),
                )
            });
    }
    let ResolveInputs {
        mut policy,
        contract_overlays,
    } = inputs;
    if spec.starts_with("./") || spec.starts_with("../") {
        let held = |path: &Path| {
            if *from != Origin::App
                || path.extension().and_then(|ext| ext.to_str()) != Some("contract")
            {
                return None;
            }
            let overlays = contract_overlays.filter(|overlays| !overlays.is_empty())?;
            crate::cx::missing_file_key(path).filter(|key| {
                policy.as_ref().is_none_or(|p| key.starts_with(&p.root))
                    && overlays.contains_key(key)
            })
        };
        return relative(spec, dir, from, app_root, consulted, unreadable, held);
    }
    if spec.starts_with('/') || spec.contains('\\') || spec.is_empty() {
        return Err((
            "contract-use-path",
            format!("`{spec}` is not a portable specifier: write `./file.contract`, `exact:name`, or a package name"),
        ));
    }
    if spec
        .split('/')
        .next()
        .is_some_and(|first| first.ends_with(".contract"))
    {
        return Err((
            "contract-use-path",
            format!("`{spec}` is a file, not a package: write `./{spec}`"),
        ));
    }
    if *from == Origin::Builtin {
        return Err((
            "contract-use-path",
            format!("a built-in module uses only built-ins, not `{spec}`"),
        ));
    }
    if let Some(slug) = spec.strip_prefix("local/") {
        if *from != Origin::App {
            return Err((
                "contract-use-local",
                format!("Import `{spec}` from an app source."),
            ));
        }
        // Resolve the reserved namespace before package lookup, even on a
        // refusal. The schema reader validates the specifier and the roster.
        consulted.push(app_root.join("app.json"));
        let inputs = exact_module_schema::local::inputs(app_root, spec)
            .map_err(|why| ("contract-use-local", why))?;
        consulted.extend(inputs);
        return Ok(Resolved {
            key: app_root.join("modules").join(slug).join("module.contract"),
            builtin: None,
            origin: Origin::Pinned(spec.into()),
        });
    }
    let importer = from.root(app_root).unwrap_or(app_root);
    let boundary = if importer.starts_with(app_root) {
        app_root
    } else {
        importer
    };
    let policy_root = policy.as_ref().map(|p| p.root.clone());
    let effective_bounded = bounded || policy_root.is_some();
    let ws = effective_bounded
        .then(|| workspace_root(policy.as_deref_mut(), app_root))
        .flatten();
    let boundary = effective_bounded.then(|| {
        let mut bound = package_boundary(policy.as_deref_mut(), spec, dir, boundary, importer, ws);
        if let Some(pr) = policy_root.as_deref() {
            if !bound.starts_with(pr) {
                bound = pr;
            }
        }
        bound
    });
    package(policy, spec, dir, consulted, boundary, true, unreadable)
}

/// Implicit tags are served by a declared package view interface.
pub(crate) fn resolve_view(
    spec: &str,
    app: &Path,
    consulted: &mut Vec<PathBuf>,
    bounded: bool,
) -> Result<Resolved, Refusal> {
    resolve_view_in(None, spec, app, consulted, bounded)
}

pub(crate) fn resolve_view_in(
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    spec: &str,
    app: &Path,
    consulted: &mut Vec<PathBuf>,
    bounded: bool,
) -> Result<Resolved, Refusal> {
    let policy_root = policy.as_ref().map(|p| p.root.clone());
    let effective_bounded = bounded || policy_root.is_some();
    let ws = effective_bounded
        .then(|| workspace_root(policy.as_deref_mut(), app))
        .flatten();
    let boundary = effective_bounded.then(|| {
        let mut bound = package_boundary(policy.as_deref_mut(), spec, app, app, app, ws);
        if let Some(pr) = policy_root.as_deref() {
            if !bound.starts_with(pr) {
                bound = pr;
            }
        }
        bound
    });
    package(policy, spec, app, consulted, boundary, false, &mut None)
}

fn relative(
    spec: &str,
    dir: &Path,
    from: &Origin,
    app_root: &Path,
    consulted: &mut Vec<PathBuf>,
    unreadable: &mut Option<Unreadable>,
    held: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Result<Resolved, Refusal> {
    let Some(root) = from.root(app_root) else {
        return Err((
            "contract-use-path",
            format!("a built-in module uses only built-ins, not `{spec}`"),
        ));
    };
    if spec
        .split('/')
        .enumerate()
        .any(|(i, part)| part.is_empty() || (part == "." && i > 0))
    {
        return Err((
            "contract-use-path",
            format!("`{spec}` has an empty or `.` segment"),
        ));
    }
    let target = dir.join(spec);
    // Watched by the path written (without its `.` segments, as watchers
    // name it): creating it, or retargeting a link there, builds again.
    // Both ways a watcher may name it: folded, as Node's `resolve` folds
    // `..`, and as written, through any link before the `..`. A folded path
    // that leaves the root names no file of this program (a link before the
    // `..` led back inside), so it is not recorded.
    let folded = lexical(&target);
    if folded.starts_with(root) {
        consulted.push(folded.clone());
    }
    consulted.push(
        target
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .collect(),
    );
    let key = target
        .canonicalize()
        .or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                held(&target).ok_or(error)
            } else {
                Err(error)
            }
        })
        .map_err(|e| {
            *unreadable = Some(Unreadable::Path(folded));
            ("contract-use-unreadable", format!("`{spec}`: {e}"))
        })?;
    if !key.starts_with(root) {
        let what = match from {
            Origin::Package { name, .. } => format!("the package `{name}`"),
            _ => "the app directory".to_owned(),
        };
        return Err(("contract-use-path", format!("`{spec}` leaves {what}")));
    }
    contract_file(spec, &key, matches!(from, Origin::Package { .. }))?;
    Ok(Resolved {
        key,
        builtin: None,
        origin: from.clone(),
    })
}

/// `path` with its `.` and `..` segments folded as written, the way a
/// watcher names the file (Node's `resolve`): the path to watch, not the
/// file to read, which resolution canonicalizes.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// A `.contract` file, or a package's module declaration, its `exact.json`
/// (LLP 1133.001 D1): an app's own files are Contract only.
fn contract_file(spec: &str, key: &Path, in_package: bool) -> Result<(), Refusal> {
    let declaration = in_package && key.file_name().is_some_and(|f| f == "exact.json");
    if declaration || key.extension().and_then(|extension| extension.to_str()) == Some("contract") {
        Ok(())
    } else {
        Err((
            "contract-use-path",
            format!("`{spec}` resolves to a file that is not `.contract`"),
        ))
    }
}

fn workspace_root<'a>(
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    app: &'a Path,
) -> Option<&'a Path> {
    let policy_root = policy.as_ref().map(|p| p.root.clone());
    app.ancestors()
        .skip(1)
        .take_while(|root| policy_root.as_deref().is_none_or(|pr| root.starts_with(pr)))
        .find(|root| {
            let manifest = read_under_in(policy.as_deref_mut(), root, &root.join("package.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
            let Some(manifest) = manifest else {
                return false;
            };
            let workspaces = &manifest["workspaces"];
            let patterns = workspaces
                .as_array()
                .or_else(|| workspaces["packages"].as_array());
            let Some(relative) = app.strip_prefix(root).ok() else {
                return false;
            };
            let options = glob::MatchOptions {
                require_literal_separator: true,
                ..Default::default()
            };
            let mut included = false;
            for pattern in patterns
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
            {
                let (pattern, include) = pattern
                    .strip_prefix('!')
                    .map_or((pattern, true), |p| (p, false));
                let pattern = pattern
                    .strip_prefix("./")
                    .unwrap_or(pattern)
                    .trim_end_matches('/');
                if glob::Pattern::new(pattern)
                    .is_ok_and(|pat| pat.matches_path_with(relative, options))
                {
                    included = include;
                }
            }
            included
        })
}

fn package_boundary<'a>(
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    spec: &str,
    dir: &Path,
    boundary: &'a Path,
    importer: &Path,
    workspace: Option<&'a Path>,
) -> &'a Path {
    let slashes = usize::from(spec.starts_with('@'));
    let name = spec
        .match_indices('/')
        .nth(slashes)
        .map_or(spec, |(at, _)| &spec[..at]);
    workspace
        .filter(|root| {
            dir.starts_with(root) && declared(policy, importer, name, Some(importer)).is_some()
        })
        .unwrap_or(boundary)
}

/// Whether the package at `member`, a canonical directory, declares `name`
/// in its own `package.json`, in any of its dependency lists.
pub(crate) fn member_declares(member: &Path, name: &str) -> bool {
    declared(None, member, name, Some(member)).is_some()
}

/// The nearest directory above `dir` whose `package.json` names `name` as a
/// dependency (exact3's own packages are `workspace:*` ones). The install
/// itself is watched (`package`).
fn declared(
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    dir: &Path,
    name: &str,
    boundary: Option<&Path>,
) -> Option<(PathBuf, serde_json::Value)> {
    dir.ancestors()
        .take_while(|root| boundary.is_none_or(|bound| root.starts_with(bound)))
        .find_map(|root| {
            let path = root.join("package.json");
            let text = if let Some(bound) = boundary {
                let path = path.canonicalize().ok()?;
                if !path.starts_with(bound) {
                    return None;
                }
                read_under_in(policy.as_deref_mut(), bound, &path).ok()?
            } else {
                std::fs::read_to_string(path).ok()?
            };
            let manifest = serde_json::from_str::<serde_json::Value>(&text).ok()?;
            [
                "dependencies",
                "devDependencies",
                "optionalDependencies",
                "peerDependencies",
            ]
            .iter()
            .find_map(|key| manifest[key].get(name))
            .map(|version| (root.to_path_buf(), version.clone()))
        })
}

/// `@scope/name[/sub]` or `name[/sub]`, found in the nearest `node_modules`
/// above `dir` that has it, then mapped through its `package.json`.
fn package(
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    spec: &str,
    dir: &Path,
    consulted: &mut Vec<PathBuf>,
    boundary: Option<&Path>,
    pins: bool,
    unreadable: &mut Option<Unreadable>,
) -> Result<Resolved, Refusal> {
    let parts: Vec<&str> = spec.split('/').collect();
    let scoped = spec.starts_with('@');
    let take = if scoped { 2 } else { 1 };
    if parts.len() < take
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err((
            "contract-use-path",
            format!("`{spec}` is not a package name"),
        ));
    }
    let name = parts[..take].join("/");
    let sub = parts[take..].join("/");
    let pinned = name
        .strip_prefix("@exact/")
        .filter(|_| pins)
        .map(|short| pinned_declarations().join(format!("{short}.json")));
    // A selected local workspace override may be linked within the app.
    // Pinned imports without an override do not read package manifests.
    let ancestors = || {
        dir.ancestors()
            .take_while(|root| boundary.is_none_or(|bound| root.starts_with(bound)))
    };
    let mut nearer = Vec::new();
    let mut specified_cache: Option<Option<(PathBuf, serde_json::Value)>> = None;
    let found = ancestors()
        .map(|a| a.join("node_modules").join(&name))
        .find(|candidate| {
            let manifest = candidate.join("package.json");
            let allowed = pinned.is_none()
                || candidate.is_symlink()
                    && specified_cache
                        .get_or_insert_with(|| {
                            declared(policy.as_deref_mut(), dir, &name, boundary)
                        })
                        .as_ref()
                        .is_some_and(|(_, version)| {
                            version
                                .as_str()
                                .is_some_and(|version| version.starts_with("workspace:"))
                        });
            let here = allowed && manifest.is_file();
            if !here {
                nearer.push(manifest);
            }
            here
        });
    if let (None, Some(key)) = (&found, pinned) {
        if sub.is_empty() && key.is_file() {
            let canonical = key.canonicalize().unwrap_or_else(|_| key.clone());
            if boundary.is_some() && canonical.parent() != key.parent() {
                return Err(outside(spec));
            }
            return Ok(Resolved {
                key: canonical,
                builtin: None,
                origin: Origin::Pinned(name),
            });
        }
        return Err((
            "contract-use-standard-unavailable",
            format!("standard module `{spec}` is not available in this tree; remove its import and uses or restore its pinned checkout declaration and use the package's root name"),
        ));
    }
    let found = found
        .ok_or_else(|| {
            // Where an install would put it, nearest first, watched so that
            // installing it builds again.
            consulted.extend(
                ancestors()
                    .map(|a| a.join("node_modules").join(&name).join("package.json")),
            );
            // Declared above but never installed (a fresh checkout or
            // worktree): the fix is the install, not adding it again.
            let message = match declared(policy.as_deref_mut(), dir, &name, boundary) {
                Some(_) => format!(
                    "package `{name}` is declared in an enclosing `package.json` but not installed: run `bun install --frozen-lockfile` in that directory"
                ),
                None => format!(
                    "no package `{name}` in an enclosing `node_modules`: add it to the app's `package.json` and install (`bun add {name}`, or `\"{name}\": \"file:../path\"` for a local library)"
                ),
            };
            ("contract-use-package", message)
        })?;
    // The manifest is the package's, where it really is: a linked directory,
    // or Bun's `file:` install of per-file links, leads to the library's
    // own `package.json`, and the package is the directory that holds it.
    consulted.extend(nearer);
    // The install's own path too: relinking it to another directory changes
    // what it resolves to without touching either directory's files.
    consulted.push(found.join("package.json"));
    let manifest = found.join("package.json").canonicalize().map_err(|e| {
        (
            "contract-use-unreadable",
            format!("{name}/package.json: {e}"),
        )
    })?;
    if let Some(pr) = policy.as_ref().map(|p| p.root.as_path()) {
        if !manifest.starts_with(pr) {
            return Err(outside(spec));
        }
    }
    if boundary.is_some_and(|bound| !manifest.starts_with(bound)) {
        let linked = specified_cache
            .get_or_insert_with(|| declared(policy.as_deref_mut(), dir, &name, boundary))
            .as_ref()
            .and_then(|(at, version)| {
                let path = version.as_str()?.strip_prefix("file:")?;
                at.join(path).join("package.json").canonicalize().ok()
            });
        if linked.as_deref() != Some(&manifest) {
            return Err(outside(spec));
        }
    }
    consulted.push(manifest.clone());
    let root = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    let text = read_under_in(policy, &root, &manifest).map_err(|e| {
        (
            "contract-use-unreadable",
            format!("{name}/package.json: {e}"),
        )
    })?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        (
            "contract-use-package",
            format!("{name}/package.json: not JSON: {e}"),
        )
    })?;
    let version = json["version"].as_str().unwrap_or("").to_owned();
    let exports = &json["exports"];
    let entry = match entry(exports, &sub) {
        Some(entry) => entry,
        // As Node: a package with `exports` offers only what it lists.
        None if !exports.is_null() => {
            return Err((
                "contract-use-package",
                format!(
                    "the package `{name}` does not export `{}` (its `package.json` `exports`)",
                    if sub.is_empty() { "." } else { &sub }
                ),
            ))
        }
        None if sub.is_empty() => "./index.contract".to_owned(),
        None => format!("./{sub}"),
    };
    let Some(relative) = entry.strip_prefix("./").filter(|r| {
        !r.split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    }) else {
        return Err((
            "contract-use-package",
            format!("`{name}`'s `exports` maps `{spec}` to `{entry}`, which is not a `./` path inside the package"),
        ));
    };
    let target = found.join(relative);
    // The export by the path the package offers it at: retargeting a link
    // there changes the file without touching the old one.
    // Optional native view discovery also visits ordinary JavaScript
    // dependencies. A missing Contract entry there is not a publication input.
    if pins || target.is_file() {
        consulted.push(target.clone());
    }
    let key = target.canonicalize().map_err(|e| {
        *unreadable = Some(Unreadable::Export(format!("{name}/{relative}")));
        (
            "contract-use-unreadable",
            format!("`{name}/{relative}`: {e}"),
        )
    })?;
    // An exported file that leads out of the package (a link into another)
    // is not the package's to offer.
    if !key.starts_with(&root) {
        return Err((
            "contract-use-path",
            format!("`{spec}` leaves the package `{name}`"),
        ));
    }
    contract_file(spec, &key, true)?;
    Ok(Resolved {
        key,
        builtin: None,
        origin: Origin::Package {
            name,
            version,
            root,
            manifest,
        },
    })
}

pub(crate) fn pinned_declarations() -> PathBuf {
    let sdk = crate::root::sdk_root();
    sdk.canonicalize()
        .unwrap_or_else(|_| lexical(&sdk))
        .join("modules/registry/declarations")
}

fn outside(spec: &str) -> Refusal {
    (
        "contract-use-package-outside",
        format!("`{spec}` resolves outside the app and pinned declarations; install it inside the app or use the pinned declaration."),
    )
}

/// Where a package's design is (LLP 1121 D11): the file its
/// `package.json`'s `"forma"` names (`named`), else `<name>.forma` beside
/// its entry (what `exports` maps `.` to, or `index.contract`), where
/// `<name>` is its namespace; and the package's own name (its
/// `package.json`'s, whatever name a `use` installed it under). The file
/// may not be there: a package without a design has none.
pub(crate) struct PackageDesign {
    pub(crate) path: PathBuf,
    pub(crate) named: bool,
    pub(crate) name: String,
}

pub(crate) fn package_design(
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    root: &Path,
    manifest: &Path,
) -> Option<PackageDesign> {
    let json: serde_json::Value = serde_json::from_str(
        &crate::workspace_policy::read_for_diagnostics(policy, manifest)?,
    )
    .ok()?;
    let name = json["name"].as_str()?.to_owned();
    if let Some(named) = json["forma"].as_str() {
        return Some(PackageDesign {
            path: lexical(&root.join(named)),
            named: true,
            name,
        });
    }
    let entry = entry(&json["exports"], "").unwrap_or_else(|| "./index.contract".to_owned());
    let dir = lexical(&root.join(entry.strip_prefix("./").unwrap_or(&entry)))
        .parent()?
        .to_path_buf();
    let path = dir.join(format!("{}.forma", namespace(&name)));
    Some(PackageDesign {
        path,
        named: false,
        name,
    })
}

/// A package's entry file, relative to its root: what its `package.json`
/// `exports` maps `.` to, else `index.contract` (LLP 1121 D11, LLP 1139 D0).
pub(crate) fn package_entry(manifest: &serde_json::Value) -> String {
    let entry = entry(&manifest["exports"], "").unwrap_or_else(|| "./index.contract".to_owned());
    entry.strip_prefix("./").unwrap_or(&entry).to_owned()
}

/// What a package's `package.json` `exports` maps subpath `sub` to
/// (`card` → `./src/card.contract`), as the loader resolves it; `None` when
/// it maps nothing there.
pub(crate) fn package_subpath(manifest: &serde_json::Value, sub: &str) -> Option<String> {
    entry(&manifest["exports"], sub)
}

/// The namespace a package's design tokens are named under (LLP 1121
/// D11): the last part of its name (`@exact/reading` → `reading`).
pub(crate) fn namespace(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// What `exports` maps a subpath to: a string, or the `contract` or
/// `default` condition of an object, for `.` or `./sub`.
fn entry(exports: &serde_json::Value, sub: &str) -> Option<String> {
    let key = if sub.is_empty() {
        ".".to_owned()
    } else {
        format!("./{sub}")
    };
    export(exports, &key).map(str::to_owned)
}

pub(crate) fn export<'a>(exports: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    let target = match exports {
        serde_json::Value::Object(map) if map.keys().any(|k| k.starts_with('.')) => map.get(key),
        _ if key == "." => Some(exports),
        _ => None,
    }?;
    condition(target)
}

fn condition(target: &serde_json::Value) -> Option<&str> {
    match target {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Object(map) => ["contract", "default"]
            .iter()
            .filter_map(|c| map.get(*c))
            .find_map(condition),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exports_map_a_subpath_through_a_string_an_object_or_a_condition() {
        assert_eq!(
            entry(&json!("./ui.contract"), ""),
            Some("./ui.contract".into())
        );
        assert_eq!(entry(&json!("./ui.contract"), "button"), None);
        let map = json!({".": {"contract": "./index.contract", "default": "./index.js"}, "./button": "./src/button.contract"});
        assert_eq!(entry(&map, ""), Some("./index.contract".into()));
        assert_eq!(entry(&map, "button"), Some("./src/button.contract".into()));
        assert_eq!(entry(&map, "card"), None);
        assert_eq!(
            entry(&json!({"default": "./a.contract"}), ""),
            Some("./a.contract".into())
        );
    }
}
