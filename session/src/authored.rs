//! Source snapshots and the declaration a selection follows (LLP 1172.020 E7).
use contract_syntax::{Attr, Expr, Node, Span};
use exact_session_host::selection::{Found, Identity, Place, SourceIdentity, StaleSelection};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The design currently selected by the app manifest or its entry's default.
pub fn design_path(app: &Path) -> Option<PathBuf> {
    contract::design_path(&app.join("app.contract"))
}

#[derive(Clone, Debug)]
pub struct Sources {
    root: PathBuf,
    design: Option<String>,
    files: BTreeMap<String, File>,
    revision: String,
    contract_revision: String,
}

#[derive(Clone, Debug)]
struct File {
    path: PathBuf,
    text: Option<Arc<str>>,
    revision: String,
}

impl File {
    fn new(path: PathBuf, bytes: &[u8]) -> Self {
        Self {
            path,
            text: std::str::from_utf8(bytes).ok().map(Arc::from),
            revision: exact_session_host::revision_of(&[], bytes),
        }
    }
}

impl Sources {
    pub fn read(app: &Path) -> Result<Self, String> {
        let root = app.canonicalize().map_err(|e| e.to_string())?;
        let mut sources = Self::read_in(
            &root,
            &[],
            |_| true,
            |error, sources| {
                public_error(error, &root, |path| {
                    let (index, source) = sources
                        .iter()
                        .enumerate()
                        .find(|(_, source)| source.path == path)?;
                    graph_name(index, source, &root).ok()
                })
            },
        )?;
        if let Some(path) = design_path(&root) {
            sources.design = Some(
                sources
                    .name_at(&path)
                    .ok_or_else(|| {
                        format!(
                            "The selected design {} is absent from the source graph.",
                            path.display()
                        )
                    })?
                    .into(),
            );
        }
        Ok(sources)
    }

    pub(crate) fn read_contracts(
        root: &Path,
        overlays: &[(PathBuf, String)],
        refuse: impl Fn(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        Self::read_in(root, overlays, is_contract, |error, _| refuse(error))
    }

    fn read_in(
        root: &Path,
        overlays: &[(PathBuf, String)],
        includes: impl Fn(&Path) -> bool,
        refuse: impl Fn(contract::CompileError, &[contract::Source]) -> String,
    ) -> Result<Self, String> {
        let mut session = contract::CompileSession::new();
        session.set_contract_overlays(overlays.to_vec());
        let graph = session.source_graph(&root.join("app.contract"));
        if let Some(error) = graph.errors.into_iter().next() {
            return Err(refuse(error, &graph.sources));
        }
        let mut files: BTreeMap<String, File> = BTreeMap::new();
        for (index, source) in graph.sources.iter().enumerate() {
            let path = &source.path;
            if matches!(
                source.origin,
                contract::Origin::Builtin | contract::Origin::Pinned(_)
            ) || !includes(path)
            {
                continue;
            }
            let name = graph_name(index, source, root)?;
            let file = if let Some((_, text)) = overlays.iter().find(|(file, _)| file == path) {
                File::new(path.clone(), text.as_bytes())
            } else {
                let bytes = std::fs::read(path).map_err(|error| {
                    if is_contract(path) {
                        refuse(
                            contract::CompileError {
                                pass: "use",
                                id: "contract-unreadable".into(),
                                message: error.to_string(),
                                span: Span::default(),
                                file: Some(path.as_path().into()),
                                related: Box::new([]),
                            },
                            &graph.sources,
                        )
                    } else {
                        format!("{name}: {error}; restore this source before reopening")
                    }
                })?;
                File::new(path.clone(), &bytes)
            };
            if let Some(previous) = files.get(&name) {
                if previous.path != file.path {
                    return Err(format!(
                        "{name}: two sources have this public name; give their packages distinct names"
                    ));
                }
            }
            files.insert(name, file);
        }
        Ok(Self {
            root: root.into(),
            design: None,
            revision: Self::graph_revision(&files, false),
            contract_revision: Self::graph_revision(&files, true),
            files,
        })
    }

    pub(crate) fn contracts(&self) -> impl Iterator<Item = (&str, &Path, Option<&str>)> {
        self.files
            .get_key_value("app.contract")
            .into_iter()
            .chain(
                self.files
                    .iter()
                    .filter(|(name, _)| name.as_str() != "app.contract"),
            )
            .filter(|(_, file)| is_contract(&file.path))
            .map(|(name, file)| (name.as_str(), file.path.as_path(), file.text.as_deref()))
    }

    pub fn name_at(&self, path: &Path) -> Option<&str> {
        self.files
            .iter()
            .find_map(|(name, file)| (file.path == path).then_some(name.as_str()))
    }

    pub(crate) fn public_error(&self, error: contract::CompileError) -> String {
        public_error(error, &self.root, |path| {
            self.name_at(path).map(str::to_owned)
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn app_design(&self) -> Result<Option<(&Path, &str)>, String> {
        let Some(name) = self.design.as_deref() else {
            return Ok(None);
        };
        let file = &self.files[name];
        let text = file
            .text
            .as_deref()
            .ok_or_else(|| format!("The selected design {name} is not UTF-8. Restore it."))?;
        Ok(Some((&file.path, text)))
    }

    pub fn local_imports(&self) -> Result<BTreeMap<PathBuf, String>, String> {
        self.contracts()
            .filter(|(name, path, _)| *name != "app.contract" && path.starts_with(&self.root))
            .map(|(name, path, text)| {
                let text = text.ok_or_else(|| format!("{name} is not UTF-8; repair the source"))?;
                Ok((path.to_owned(), text.to_owned()))
            })
            .collect()
    }

    fn graph_revision(files: &BTreeMap<String, File>, contract_only: bool) -> String {
        let bytes = |name| {
            files
                .get(name)
                .and_then(|file| file.text.as_deref())
                .unwrap_or("")
                .as_bytes()
        };
        let design = if contract_only {
            &[][..]
        } else {
            bytes("app.forma")
        };
        let base = exact_session_host::revision_of(design, bytes("app.contract"));
        let additional = files.iter().filter(|(name, file)| {
            !matches!(name.as_str(), "app.forma" | "app.contract")
                && (!contract_only || is_contract(&file.path))
        });
        let mut graph = additional.peekable();
        if graph.peek().is_none() {
            return base;
        }
        let revision = graph.fold(crate::digest(0, base.as_bytes()), |hash, (name, file)| {
            let hash = crate::digest(hash, &(name.len() as u64).to_le_bytes());
            let hash = crate::digest(hash, name.as_bytes());
            crate::digest(hash, file.revision.as_bytes())
        });
        format!("{revision:016x}")
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn publication_contract_revision(&self) -> Result<String, String> {
        let texts = self
            .contracts()
            .map(|(name, _, text)| {
                text.map(|text| (name, text))
                    .ok_or_else(|| format!("{name} is not UTF-8; repair the source"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(contract::contract_revision_label(
            &contract::contract_revision(texts),
        ))
    }

    pub(crate) fn contract_revision(&self) -> &str {
        &self.contract_revision
    }

    pub fn accept(&mut self, name: &str, text: &str) {
        let name = if name == "app.forma" {
            self.design.as_deref().unwrap_or(name)
        } else {
            name
        };
        let path = self
            .files
            .get(name)
            .map_or_else(|| self.root.join(name), |file| file.path.clone());
        self.files
            .insert(name.into(), File::new(path, text.as_bytes()));
        self.revision = Self::graph_revision(&self.files, false);
        self.contract_revision = Self::graph_revision(&self.files, true);
    }

    /// Check the held inputs. The staged writer checks the file it will replace.
    pub fn check_files_except(&self, edited: Option<&str>) -> Result<(), String> {
        for (name, file) in &self.files {
            if edited == Some(name) {
                continue;
            }
            if !is_contract(&file.path)
                && self.design.as_ref() != Some(name)
                && file.path.extension().is_none_or(|ext| ext != "forma")
            {
                continue;
            }
            let bytes = std::fs::read(&file.path).map_err(|error| {
                format!("{name}: {error}; restore this source before editing or reopening")
            })?;
            let same = match file.text.as_deref() {
                Some(text) => bytes == text.as_bytes(),
                None => exact_session_host::revision_of(&[], &bytes) == file.revision,
            };
            if !same {
                return Err(format!(
                    "{name} changed since the page was published; reopen it before editing"
                ));
            }
        }
        Ok(())
    }

    pub fn verify(&self, revision: &str, file: &str) -> Result<(), String> {
        if self.revision == revision {
            return Ok(());
        }
        Err(format!(
            "{file}: the publication's source graph changed from {revision} to {}; reopen the app before reading its source",
            self.revision
        ))
    }

    pub fn text(&self, file: &str) -> Option<&str> {
        self.files.get(file)?.text.as_deref()
    }

    pub(crate) fn file_revision(&self, file: &str) -> Option<&str> {
        if file.starts_with("exact:") {
            return Some("builtin");
        }
        self.files.get(file).map(|file| file.revision.as_str())
    }

    pub fn identity(
        &self,
        place: Place,
        keys: Vec<String>,
        test_id: Option<&str>,
    ) -> Option<Identity> {
        let revision = self.file_revision(&place.file)?.into();
        let anchor = test_id.and_then(|id| {
            let (actual, kind) = self.literal(id)?;
            (actual == place).then(|| (id.into(), kind))
        });
        Some(Identity {
            place,
            use_id: None,
            call: None,
            enclosing: None,
            revision,
            keys,
            anchor,
        })
    }

    /// Bind a hosted selection to the declaration and caller in its published sources.
    pub fn mounted_identity(&self, found: &Found) -> Result<Identity, String> {
        let keys = found
            .node
            .keys
            .clone()
            .ok_or("the node has no row keys; reopen the page")?;
        let mut identity = self
            .identity(found.place(), keys, found.node.test_id.as_deref())
            .ok_or("the declaration's source is absent; reopen the app")?;
        if found.node.use_id != found.site.instance.as_ref().map(|call| call.use_id) {
            return Err("the mounted caller changed; select the element again".into());
        }
        if let Some(call) = &found.site.instance {
            let place = Place {
                file: call
                    .file
                    .clone()
                    .ok_or("the caller has no source file; reopen the app")?,
                start: call.source.start,
                end: call.source.end,
            };
            identity.use_id = Some(call.use_id);
            identity.call = Some(
                self.caller(place)
                    .ok_or("the caller's source is absent; reopen the app")?,
            );
        }
        Ok(identity)
    }

    pub(crate) fn caller(&self, place: Place) -> Option<SourceIdentity> {
        let revision = self.file_revision(&place.file)?.into();
        let slice = self.unique_slice(&place).map(str::to_owned);
        Some(SourceIdentity {
            place,
            revision,
            slice,
        })
    }

    fn unique_slice(&self, place: &Place) -> Option<&str> {
        let slice = self.slice(place).filter(|slice| !slice.is_empty())?;
        let text = self.text(&place.file)?;
        let parsed = contract_syntax::parse(text).ok()?;
        let lines: Vec<_> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        let offset = |line: u32, col: u32| lines[line as usize - 1] + col as usize - 1;
        let mut matching = parsed
            .components
            .iter()
            .chain(&parsed.members)
            .flat_map(|component| Node::walk(&component.view))
            .filter_map(|node| {
                let Node::Use { span, .. } = node else {
                    return None;
                };
                let end = parsed.names.extents.get(span).unwrap_or(span);
                let start = offset(span.line, span.col);
                let range = start..offset(end.line, end.end_col);
                (text.get(range) == Some(slice)).then_some(start)
            });
        (matching.next() == Some(place.start as usize) && matching.next().is_none())
            .then_some(slice)
    }

    pub(crate) fn slice(&self, place: &Place) -> Option<&str> {
        self.text(&place.file)?
            .get(place.start as usize..place.end as usize)
    }

    pub fn resolve(&self, identity: &Identity) -> Result<Place, StaleSelection> {
        if let Some(call) = &identity.call {
            let revision = self.file_revision(&call.place.file).unwrap_or("missing");
            if revision != call.revision
                && !call
                    .slice
                    .as_deref()
                    .is_some_and(|saved| self.unique_slice(&call.place) == Some(saved))
            {
                return Err(StaleSelection::use_changed(
                    &call.place,
                    &call.revision,
                    revision,
                ));
            }
        } else if identity.use_id.is_some() {
            return Err(StaleSelection::new(identity, "caller identity unavailable"));
        }
        let revision = self
            .file_revision(&identity.place.file)
            .unwrap_or("missing");
        if revision == identity.revision {
            return Ok(identity.place.clone());
        }
        if let Some((id, kind)) = &identity.anchor {
            if let Some((place, actual)) = self.literal(id) {
                if actual == *kind {
                    return Ok(place);
                }
            }
        }
        Err(StaleSelection::new(identity, revision))
    }

    /// Find a literal id in the authored graph, including declarations that never mount.
    fn literal(&self, id: &str) -> Option<(Place, String)> {
        let mut found = None;
        for (name, _, text) in self.contracts() {
            let text = text?;
            let parsed = contract_syntax::parse(text).ok()?;
            for (span, attr) in test_ids(&parsed) {
                if !matches!(&attr.value, Expr::Str(value, _) if value == id) {
                    continue;
                }
                if found.is_some() {
                    return None;
                }
                let end = parsed.names.extents.get(&span).unwrap_or(&span);
                let start = offset(text, span.line, span.col);
                let tag_end = offset(text, span.line, span.end_col);
                let kind = text.get(start as usize..tag_end as usize)?;
                found = Some((
                    Place {
                        file: name.into(),
                        start,
                        end: offset(text, end.line, end.end_col),
                    },
                    kind.to_owned(),
                ));
            }
        }
        found
    }
}

fn is_contract(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "contract")
}

pub(crate) fn test_ids(file: &contract_syntax::File) -> impl Iterator<Item = (Span, &Attr)> {
    file.components
        .iter()
        .chain(&file.members)
        .flat_map(|component| Node::walk(&component.view))
        .filter_map(|node| {
            let Node::Element { attrs, span, .. } = node else {
                return None;
            };
            let attr = attrs
                .iter()
                .find(|attr| attr.written && attr.name == "testId")?;
            Some((*span, attr))
        })
}

/// Match the compiler's public identity for reached package files.
fn graph_name(index: usize, source: &contract::Source, root: &Path) -> Result<String, String> {
    if index == 0 {
        return Ok("app.contract".into());
    }
    source_name(&source.path, &source.origin, root)
}

fn public_error(
    mut error: contract::CompileError,
    app: &Path,
    name: impl Fn(&Path) -> Option<String>,
) -> String {
    if let Some(path) = error.file.take() {
        let public = name(&path).or_else(|| {
            // A missing design has no row in the source graph.
            (error.id == "forma-unreadable")
                .then(|| source_name(&path, &contract::Origin::App, app).ok())
                .flatten()
        });
        if path.is_absolute() {
            error.message = error.message.replace(
                path.to_string_lossy().as_ref(),
                public.as_deref().unwrap_or("the source file"),
            );
        }
        error.file = public.map(PathBuf::from).map(PathBuf::into_boxed_path);
    }
    for related in &mut error.related {
        related.file = related.file.as_deref().and_then(&name).map(PathBuf::from);
    }
    error.to_string()
}

fn source_name(path: &Path, origin: &contract::Origin, app: &Path) -> Result<String, String> {
    let package = match origin {
        contract::Origin::Package { root, .. } => Some(root.as_path()),
        _ => None,
    };
    let relative = |root: &Path| {
        path.strip_prefix(root)
            .ok()
            .map(|rest| rest.to_string_lossy().replace('\\', "/"))
    };
    for dir in path.ancestors().skip(1) {
        if !package.is_some_and(|root| dir.starts_with(root)) && app.starts_with(dir) {
            break;
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("package.json")) {
            if let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text) {
                if let (Some(name), Some(rest)) = (manifest["name"].as_str(), relative(dir)) {
                    return Ok(format!("{name}/{rest}"));
                }
            }
        }
        if package == Some(dir) {
            break;
        }
    }
    relative(app).ok_or_else(|| {
        "an app source lacks a public name; name its package before reopening".into()
    })
}

fn offset(text: &str, line: u32, column: u32) -> u32 {
    text.split_inclusive('\n')
        .take(line as usize - 1)
        .map(str::len)
        .sum::<usize>() as u32
        + column
        - 1
}

/// A checked single literal replacement or attribute insertion.
pub struct Shift {
    file: String,
    before: String,
    after: String,
    start: u32,
    end: u32,
    delta: i64,
    graph: Option<(String, String)>,
    held: Option<(Identity, Option<String>)>,
}

impl Shift {
    pub fn range(before: &str, span: Span) -> [u32; 2] {
        [
            offset(before, span.line, span.col),
            offset(before, span.line, span.end_col),
        ]
    }

    pub fn new(file: &str, before: &str, after: &str, [start, end]: [u32; 2]) -> Self {
        let revision = |text: &str| exact_session_host::revision_of(&[], text.as_bytes());
        let delta = after.len() as i64 - before.len() as i64;
        Self {
            file: file.into(),
            before: revision(before),
            after: revision(after),
            start,
            end,
            delta,
            graph: None,
            held: None,
        }
    }

    pub(crate) fn with_graph(mut self, graph: Option<(String, String)>) -> Self {
        self.graph = graph;
        self
    }

    /// The selection this edit was made through, as proved at the edit's sources.
    pub(crate) fn with_held(mut self, held: Option<(Identity, Option<String>)>) -> Self {
        self.held = held;
        self
    }

    pub(crate) fn held(&self) -> Option<&(Identity, Option<String>)> {
        self.held.as_ref()
    }

    pub(crate) fn advance_graph<'a>(&'a self, revision: &'a str) -> &'a str {
        match &self.graph {
            Some((before, after)) if before == revision => after,
            _ => revision,
        }
    }

    pub fn apply(&self, identity: &mut Identity) -> Result<(), StaleSelection> {
        self.shift(identity, false)
    }

    pub fn revert(&self, identity: &mut Identity) -> Result<(), StaleSelection> {
        self.shift(identity, true)
    }

    fn shift(&self, identity: &mut Identity, reverse: bool) -> Result<(), StaleSelection> {
        self.move_place(&mut identity.place, &mut identity.revision, None, reverse)?;
        if let Some(call) = &mut identity.call {
            self.move_place(
                &mut call.place,
                &mut call.revision,
                Some(&mut call.slice),
                reverse,
            )?;
        }
        for call in identity.enclosing.iter_mut().flatten() {
            self.move_place(
                &mut call.place,
                &mut call.revision,
                Some(&mut call.slice),
                reverse,
            )?;
        }
        Ok(())
    }

    fn move_place(
        &self,
        place: &mut Place,
        revision: &mut String,
        caller: Option<&mut Option<String>>,
        reverse: bool,
    ) -> Result<(), StaleSelection> {
        let (before, after, end, delta) = if reverse {
            (
                &self.after,
                &self.before,
                (i64::from(self.end) + self.delta) as u32,
                -self.delta,
            )
        } else {
            (&self.before, &self.after, self.end, self.delta)
        };
        if place.file != self.file || revision != before {
            return Ok(());
        }
        if self.start < end && self.start <= place.start && place.end <= end {
            return Err(StaleSelection::at(place, revision, after));
        }
        if let Some(slice) = caller {
            // An accepted edit proves the displaced extent in its result. It can also
            // create a second occurrence, so it cannot carry the old uniqueness proof.
            *slice = None;
        }
        if place.start >= end {
            place.start = (i64::from(place.start) + delta) as u32;
        }
        if place.end >= end {
            place.end = (i64::from(place.end) + delta) as u32;
        }
        *revision = after.into();
        Ok(())
    }
}
