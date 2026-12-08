use super::*;
use exact_session::edit::{compile_refusal, input_refusal, locate_in_capture, Edit, Refusal};
#[cfg(test)]
use exact_session_host::Verdict;
use exact_session_host::{Applied, BuildInput, ReplayDrafts, StagedStyle, StyleAccepted};
use std::collections::BTreeSet;

pub(super) struct CompilerInputs(BTreeSet<PathBuf>);

impl CompilerInputs {
    pub(super) fn read(app: &Path) -> Result<Self, String> {
        let root = app.canonicalize().map_err(|error| error.to_string())?;
        let graph = contract::source_graph(&root.join("app.contract"));
        if let Some(error) = graph.errors.first() {
            return Err(error.to_string());
        }
        let files = graph
            .sources
            .into_iter()
            .map(|source| source.path)
            .chain(graph.consulted.into_iter().filter(|path| path.is_file()))
            .filter_map(|path| path.strip_prefix(&root).ok().map(Path::to_owned))
            .collect();
        Ok(Self(files))
    }

    pub(super) fn check(&self, root: &Path) -> Result<(), String> {
        for input in &self.0 {
            let path = root.join(input);
            let check = || -> std::io::Result<()> {
                if !path.metadata()?.is_file() {
                    return Err(std::io::Error::other("expected a file"));
                }
                fs::File::open(&path).map(drop)
            };
            check().map_err(|error| {
                format!(
                    "captured compiler input {}: {error}; restore it or close and reopen the iOS host",
                    input.display()
                )
            })?;
        }
        Ok(())
    }
}

pub(super) fn prepare_style(
    source: &Path,
    record: &Record,
    held: Option<&str>,
    design: Option<(&Path, &str)>,
    source_digest: Option<&str>,
) -> Result<Edit, Box<Diagnostic>> {
    let Record::SetStyle {
        test_id,
        property,
        value,
    } = record
    else {
        unreachable!("this arm takes a typed style edit")
    };
    let app = source.parent().expect("private app directory");
    let before = match held {
        Some(text) => text.to_owned(),
        None => fs::read_to_string(source).map_err(|error| {
            let refusal = input_refusal(app, Some("iOS"), source, &error.to_string());
            edit_refusal(ids::SESSION_REFUSED, refusal.message())
        })?,
    };
    if let Some(wanted) = source_digest {
        let held = exact_session_host::revision_of(&[], before.as_bytes());
        if held != wanted {
            return Err(edit_refusal(
                    ids::SESSION_REFUSED,
                    format!("stale source preimage. The host built {held}, and the edit expects {wanted}. Close and open the host on the current source, then retry."),
                ));
        }
    }
    let mut design_overlays = contract::CompileOverlays::default();
    if let Some((path, text)) = design {
        design_overlays.set_design_text(path, text.to_owned());
    }
    let result = (|| {
        let edit = locate_in_capture(
            app,
            "iOS",
            test_id,
            property,
            value,
            &[(source.to_owned(), before)],
            &design_overlays,
        )?;
        edit.entry_only()?;
        Ok(edit)
    })();
    result.map_err(|r| {
        let id = if matches!(r, Refusal::Target(_)) {
            ids::SESSION_NO_TARGET
        } else {
            ids::SESSION_REFUSED
        };
        edit_refusal(id, r.message())
    })
}

pub(super) fn replace_publication(
    active: &Publication,
    session: &str,
    out: &Path,
    source: &Path,
    typed: Option<&str>,
    design: Option<(&Path, &str)>,
    change: Option<BuildInput>,
) -> Result<Publication, String> {
    let overlay = typed
        .map(|text| (source.to_owned(), text.to_owned()))
        .into_iter()
        .collect();
    let app = source.parent().expect("private app directory");
    let mut overlays = contract::CompileOverlays::default().with_contract_texts(overlay);
    if let Some((path, text)) = design {
        overlays.set_design_text(path, text.to_owned());
    }
    active
        .replace_with_overlays(&overlays, session, out, source, change)
        .map_err(|error| match error {
            exact_apple_tool::Failure::Compile(error) => compile_refusal(*error, app, Some("iOS"))
                .message()
                .to_owned(),
            other => other.to_string(),
        })
}

fn edit_refusal(id: exact_diag::Id, reason: impl Into<String>) -> Box<Diagnostic> {
    Box::new(Diagnostic::new(id, reason).fix(Fix::command(
        "Read the edit rule",
        Applicability::None,
        ["exact", "explain", id.name],
    )))
}

impl Ios {
    pub(super) fn private_source(&self) -> PathBuf {
        self.lease.with_file_name("source").join("app.contract")
    }

    pub(super) fn relaunch(&mut self) -> Result<Answered, String> {
        let source = self.private_source();
        let app = source.parent().expect("private app directory");
        self.compiler_inputs.check(app)?;
        if self.product.manifest().declared && !app.join("app.json").is_file() {
            return Err(
                "captured app.json is missing; restore it or close and reopen the iOS host".into(),
            );
        }
        match fs::symlink_metadata(&self.socket) {
            Ok(metadata) if metadata.is_dir() => {
                return Err(format!(
                    "relaunch socket {} is a directory; move it away before reopening",
                    self.socket.display()
                ));
            }
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(format!("inspect relaunch socket before reopening: {error}"));
            }
            _ => {}
        }
        self.stop()?;
        let answer = self.reinstall(None)?;
        if let Some(carrier) = &mut self.carrier {
            carrier.answer = 0;
        }
        self.edits.clear();
        self.journal.clear();
        self.source = None;
        self.design = None;
        self.kept_publications.clear();
        self.restored_capabilities.clear();
        Ok(answer)
    }

    pub(super) fn edit_style<T>(
        &mut self,
        record: Record,
        source_digest: Option<&str>,
        accept: impl FnOnce(&mut Self, Answered, replay::Reached) -> Result<T, Box<Diagnostic>>,
    ) -> Result<T, Box<Diagnostic>> {
        let source = self.private_source();
        let design = self
            .design
            .as_ref()
            .map(|text| (self.design_file(&source), text));
        let edit = prepare_style(
            &source,
            &record,
            self.source.as_deref(),
            design
                .as_ref()
                .map(|(path, text)| (path.as_path(), text.as_str())),
            source_digest,
        )?;
        let (text, at) = (edit.after, edit.at);
        #[cfg(test)]
        self.count_edit_work("builds", 1);
        let change = (edit.before != text).then(|| BuildInput {
            file: "app.contract".into(),
            range: Some([at.line, at.col, at.line, at.end_col]),
        });
        let input = change.clone();
        let product = self
            .replacement(&source, Some(&text), self.design.as_deref(), change)
            .map_err(|e| edit_refusal(ids::SESSION_REFUSED, e))?;
        let answer = self.replay_edit(product, &record, accept)?;
        self.source = Some(text);
        self.remember_rebuild(input);
        Ok(answer)
    }

    pub(super) fn edit_token(&mut self, record: Record) -> Result<Answered, Box<Diagnostic>> {
        let Record::SetToken { name, value, range } = &record else {
            unreachable!("this arm takes a token edit")
        };
        if range.is_some() {
            return Err(edit_refusal(ids::SESSION_REFUSED, "Use set-token web"));
        }
        let source = self.private_source();
        let overlay = self
            .source
            .clone()
            .map(|text| (source.clone(), text))
            .into_iter()
            .collect::<Vec<_>>();
        let active = self.publication();
        let mut overlays = contract::CompileOverlays::default().with_contract_texts(overlay);
        if let Some(text) = self.design.as_deref() {
            overlays.set_design_text(&self.design_file(&source), text.into());
        }
        let prepared = design::prepare_with_overlays(
            &overlays,
            &active.bundle,
            &source,
            self.design.as_deref(),
            name,
            value,
        );
        let (text, publication, change) =
            prepared.map_err(|e| edit_refusal(ids::SESSION_REFUSED, e))?;
        if let (Some(publication), Some(input)) = (publication, &change) {
            let revision = self.at.applied;
            #[cfg(test)]
            if self.seed == "reload-kept" {
                let product = self
                    .replacement(
                        &source,
                        self.source.as_deref(),
                        Some(&text),
                        Some(input.clone()),
                    )
                    .map_err(refused)?;
                self.restart(Some(product)).map_err(refused)?;
                let pending = self.play(&self.journal.clone(), |_, _, _| Ok(()))?;
                self.adopt_calls(pending);
            }
            let mut wire = serde_json::to_value(&record).map_err(refused)?;
            wire["set_token"]["publication"] = serde_json::json!(publication);
            let answer = self.exchange_wire(&wire)?;
            if self.at.applied > revision || self.seed == "reload-kept" {
                if self.seed != "reload-kept" {
                    let kept = KeptPublication {
                        point: self.journal.len(),
                        wire,
                        input: input.clone(),
                        applied_revision: self.at.applied,
                    };
                    self.edits.push(replay::CheckpointEdit::Kept {
                        publication: kept.clone(),
                        design: text.clone(),
                    });
                    self.kept_publications.push(kept);
                }
                self.design = Some(text);
                return Ok(answer);
            }
        }
        let input = change.clone();
        let product = self
            .replacement(&source, self.source.as_deref(), Some(&text), change)
            .map_err(|e| edit_refusal(ids::SESSION_REFUSED, e))?;
        let answer = self.replay_edit(product, &record, |_, answer, _| Ok(answer))?;
        self.design = Some(text);
        self.remember_rebuild(input);
        Ok(answer)
    }

    fn remember_rebuild(&mut self, input: Option<BuildInput>) {
        self.edits.push(replay::CheckpointEdit::Rebuilt {
            source: self.source.clone(),
            design: self.design.clone(),
            input,
        });
    }

    fn design_file(&self, source: &Path) -> PathBuf {
        source.with_file_name(
            self.product.manifest().json["forma"]
                .as_str()
                .unwrap_or("app.forma"),
        )
    }

    pub(super) fn replacement(
        &self,
        source: &Path,
        typed: Option<&str>,
        design: Option<&str>,
        change: Option<BuildInput>,
    ) -> Result<Publication, String> {
        let launched = &self.product.identifier;
        let active = self.publication();
        let session = if active.identifier == *launched {
            if launched.ends_with(".edit-a") {
                "edit-b"
            } else {
                "edit-a"
            }
        } else {
            launched
                .rsplit_once('.')
                .ok_or("the launch bundle needs a session id")?
                .1
        };
        let out = self.lease.with_file_name(format!("replacement-{session}"));
        let design_file = design.map(|_| self.design_file(source));
        replace_publication(
            active,
            session,
            &out,
            source,
            typed,
            design_file.as_deref().zip(design),
            change,
        )
    }

    pub(super) fn finish_retirement(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if self.retiring.is_some() {
            self.count_edit_work("retirements", 1);
        }
        if let Some((bundle, pid)) = &self.retiring {
            self.device
                .as_mut()
                .ok_or("device closed")?
                .ensure_uninstalled(bundle, *pid)?;
            self.retiring = None;
        }
        Ok(())
    }

    fn replay_drafts(&mut self) -> Result<ReplayDrafts, Box<Diagnostic>> {
        let Answered::ReplayDrafts(drafts) = self.exchange(&Record::ReplayDrafts)? else {
            return Err(refused(
                "the app did not answer its replay draft observation",
            ));
        };
        Ok(drafts)
    }
    fn unrecorded_field(id: u32) -> Box<Diagnostic> {
        edit_refusal(
            ids::SESSION_REFUSED,
            format!("unrecorded field value at node {id}. Send the field value through the session before retrying the edit."),
        )
    }

    /// Keep the old process and stream until the candidate satisfies the edit's commit.
    fn replay_edit<T>(
        &mut self,
        product: Publication,
        record: &Record,
        accept: impl FnOnce(&mut Self, Answered, replay::Reached) -> Result<T, Box<Diagnostic>>,
    ) -> Result<T, Box<Diagnostic>> {
        let before = self.reached()?;
        let drafts = self.replay_drafts()?;
        if let Some(id) = drafts.uncommitted {
            return Err(Self::unrecorded_field(id));
        }
        let journal = std::mem::take(&mut self.journal);
        let result = self.with_candidate(product, |candidate, _pid| {
            let pending = candidate.play(&journal, |_candidate, _record, _answer| {
                #[cfg(test)]
                if matches!(_record, Record::Type { .. })
                    && matches!(
                        _answer,
                        Answered::Input {
                            verdict: Verdict::Accepted,
                            ..
                        }
                    )
                    && matches!(
                        _candidate.seed.as_str(),
                        "abort-after-replayed-input" | "abort-with-exited-app"
                    )
                {
                    if _candidate.seed == "abort-with-exited-app" {
                        _candidate
                            .device
                            .as_mut()
                            .unwrap()
                            .stop(_pid)
                            .map_err(refused)?;
                    }
                    return Err(refused("replacement replay aborted after accepted input"));
                }
                Ok(())
            })?;
            #[cfg(test)]
            super::typed_tests::perturb_candidate(candidate)?;
            #[cfg(test)]
            if candidate.seed == "count-style-replay-extra" {
                candidate.exchange(&Record::Open(before.0.clone()))?;
            }
            let answer = candidate.exchange(record)?;
            if !matches!(
                (record, &answer),
                (
                    Record::SetToken { .. },
                    Answered::TokenSet(Applied::Replayed)
                ) | (
                    Record::SetStyle { .. },
                    Answered::StyleSet(Applied::Replayed)
                )
            ) {
                return Err(refused(format!(
                    "replacement did not accept the edit: {answer:?}"
                )));
            }
            let reached = candidate.reached()?;
            replay::compare(&before, &reached)?;
            let replayed = candidate.replay_drafts()?.fields;
            if let Some(id) = drafts
                .fields
                .keys()
                .chain(replayed.keys())
                .find(|id| drafts.fields.get(id) != replayed.get(id))
            {
                return Err(Self::unrecorded_field(*id));
            }
            accept(candidate, answer, reached).map(|answer| (answer, pending))
        });
        self.journal = journal;
        result.map(|(answer, pending)| {
            self.adopt_calls(pending);
            self.kept_publications.clear();
            self.restored_capabilities.clear();
            answer
        })
    }

    pub(super) fn with_candidate<T>(
        &mut self,
        product: Publication,
        prepare: impl FnOnce(&mut Self, i32) -> Result<T, Box<Diagnostic>>,
    ) -> Result<T, Box<Diagnostic>> {
        self.finish_retirement().map_err(refused)?;
        #[cfg(test)]
        self.count_edit_work("installs", 1);
        let previous_id = self.publication().identifier.clone();
        let device = self
            .device
            .as_mut()
            .ok_or_else(|| refused("device closed"))?;
        let candidate_id = product.identifier.clone();
        checked(device.install(&product)).map_err(refused)?;
        let socket = self.socket.with_extension(
            if self.socket.extension().is_some_and(|ext| ext == "alt") {
                "sock"
            } else {
                "alt"
            },
        );
        let previous_socket = std::mem::replace(&mut self.socket, socket);
        self.candidate_number += 1;
        let witness = self
            .lease
            .with_file_name(format!("witness-{}", self.candidate_number));
        let previous_witness = std::mem::replace(&mut self.witness, witness);
        let previous_seed = std::mem::take(&mut self.started_seed);
        let previous = self.active.replace(product);
        let stream = self.stream.take();
        let call_cursor = std::mem::take(&mut self.call_cursor);
        let pid = std::mem::take(&mut self.pid);
        let at = std::mem::take(&mut self.at);
        let result = self
            .start()
            .map_err(refused)
            .and_then(|()| prepare(self, pid));
        if let Err(error) = result {
            let device = self.device.as_mut().unwrap();
            let retired = device.uninstall(&candidate_id, self.pid);
            let live = device.live(pid);
            if retired.is_err() {
                self.retiring = Some((candidate_id, self.pid));
            }
            self.active = previous;
            self.stream = stream;
            self.call_cursor = call_cursor;
            self.pid = 0;
            self.at = Revisions::default();
            let candidate_socket = std::mem::replace(&mut self.socket, previous_socket);
            let _ = fs::remove_file(candidate_socket);
            remove_witness(&std::mem::replace(&mut self.witness, previous_witness));
            self.started_seed = previous_seed;
            let resumed = live.and_then(|()| self.verify_previous(&previous_id, pid, at));
            if resumed.is_err() {
                self.stream = None;
                self.at = Revisions::default();
            } else {
                self.pid = pid;
            }
            let mut recovery = retired.err().into_iter().collect::<Vec<_>>();
            if let Err(reason) = resumed {
                recovery.push(format!(
                    "the previous app is unreachable: {reason}; reopen the checkpoint"
                ));
            }
            return Err(if recovery.is_empty() {
                error
            } else {
                refused(format!(
                    "{}; recovery: {}",
                    error.message,
                    recovery.join("; ")
                ))
            });
        }
        self.retiring = Some((previous_id, pid));
        self.open_reused = None;
        self.reinstalled = false;
        // The source and the accepted process are already committed. Keep the old slot
        // accounted for so the next replacement or close can finish its retirement.
        let _ = self.finish_retirement();
        let _ = fs::remove_file(previous_socket);
        remove_witness(&previous_witness);
        result
    }
}

impl exact_session_host::ScopedStyle for Ios {
    fn calls(&mut self) -> &mut dyn exact_session_host::HostedCalls {
        self
    }
}

impl StagedStyle for Ios {
    fn staged_style(
        &mut self,
        record: Record,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        self.edit_style(record, Some(source_digest), |host, answer, (url, work)| {
            let Answered::StyleSet(applied) = answer else {
                return Err(refused("the candidate did not accept a typed style edit"));
            };
            commit().map_err(|error| edit_refusal(ids::SESSION_REFUSED, error))?;
            Ok(StyleAccepted {
                at: host.at,
                applied,
                url,
                work,
            })
        })
        .map_err(|error| (self.at, error))
    }
}
