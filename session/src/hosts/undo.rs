use super::*;
use exact_session_host::SourceSplice;

pub(super) struct AcceptedEdit {
    pub(super) point: usize,
    pub(super) id: String,
    pub(super) source: Option<UndoEdit>,
    /// The index of the next edit to undo at this point of the journal.
    pub(super) head: Option<usize>,
    pub(super) previous: Option<usize>,
}

impl AcceptedEdit {
    pub(super) fn saved(&self) -> &SavedSplice {
        let Some(UndoEdit::Splice(saved)) = &self.source else {
            unreachable!("an inverse has a source splice");
        };
        saved
    }
}

pub(super) enum UndoEdit {
    Splice(SavedSplice),
    Barrier,
}

pub(super) struct SavedSplice {
    pub(super) splice: SourceSplice,
    undid: Option<usize>,
    /// A component argument edit: its selected declaration is the shared body, so a replay
    /// writes this splice at the call rather than the style at that declaration.
    argument: bool,
}

impl SavedSplice {
    pub(super) fn style(edit: &crate::edit::Edit, place: &api::EditPlace) -> Self {
        let end = edit.after.len() - (edit.before.len() - place.end);
        Self::new(
            place.file.clone(),
            place.start,
            &place.was,
            &edit.after[place.start..end],
            &edit.after,
        )
    }

    /// [`Self::style`] of an edit that replaced a component argument at its call.
    pub(super) fn argument(mut self) -> Self {
        self.argument = true;
        self
    }

    pub(super) fn design(dir: &Path, path: &Path, before: &str, after: &str) -> Option<Self> {
        let root = dir.canonicalize().ok()?;
        let resolved = path.canonicalize().ok()?;
        let relative = resolved.strip_prefix(&root).ok()?;
        let file = path
            .strip_prefix(dir)
            .or_else(|_| path.strip_prefix(&root))
            .unwrap_or(relative)
            .to_str()?
            .to_owned();
        let range = exact_session_host::splice_range(before, after);
        let end = after.len() - (before.len() - range.end);
        Some(Self::new(
            file,
            range.start,
            &before[range.clone()],
            &after[range.start..end],
            after,
        ))
    }

    fn new(file: String, start: usize, was: &str, written: &str, after: &str) -> Self {
        Self {
            splice: SourceSplice {
                file,
                start,
                was: was.into(),
                written: written.into(),
                after_sha256: contract::plan_digest(after.as_bytes()),
            },
            undid: None,
            argument: false,
        }
    }
}

/// The forward splice of the argument edit journal entry `index` sent, if it was one.
pub(super) fn argument_splice(edits: &[AcceptedEdit], index: usize) -> Option<&SourceSplice> {
    let edit = edits.iter().find(|edit| edit.point == index + 1)?;
    match &edit.source {
        Some(UndoEdit::Splice(saved)) if saved.argument => Some(&saved.splice),
        _ => None,
    }
}

trait InverseInputs {
    fn journal<'a>(&mut self, journal: &'a [Sent], index: usize) -> &'a Sent;
    fn file(&mut self, path: &Path) -> std::io::Result<Vec<u8>>;
}

struct UndoInputs;

impl InverseInputs for UndoInputs {
    fn journal<'a>(&mut self, journal: &'a [Sent], index: usize) -> &'a Sent {
        &journal[index]
    }

    fn file(&mut self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
}

impl Held {
    pub(super) fn undo_head(&self, source: Option<&UndoEdit>) -> Option<usize> {
        match source {
            Some(UndoEdit::Splice(SavedSplice {
                undid: Some(index), ..
            })) => self.edits[*index].previous,
            Some(_) => Some(self.edits.len()),
            None => self.edits.last().and_then(|edit| edit.head),
        }
    }

    fn undo(
        &mut self,
        name: &str,
        entry: &Path,
        expect: Option<&str>,
        inputs: &mut impl InverseInputs,
    ) -> Result<Said, Refused> {
        self.available()?;
        let Some(index) = self.edits.last().and_then(|edit| edit.head) else {
            return nothing_to_undo(self.at, name);
        };
        let accepted = &self.edits[index];
        let Some(UndoEdit::Splice(saved)) = &accepted.source else {
            return style::edit_refused(
                self.at,
                Diagnostic::new(
                    ids::SESSION_NOTHING_TO_UNDO,
                    format!("The last edit cannot be taken back on `{name}` because its design file is outside the app's named sources. Revert that edit in source."),
                )
                .lost("Nothing ran.")
                .fix(Fix::command(
                    "Read the undo rules",
                    Applicability::None,
                    ["exact", "explain", "session.nothing-to-undo"],
                )),
            );
        };
        let forward = &saved.splice;
        let end = forward.start + forward.written.len();
        if expect.is_some_and(|id| id != accepted.id) {
            return style::edit_refused(
                self.at,
                Diagnostic::new(
                    ids::SESSION_EXPECTATION,
                    format!(
                        "The next edit is {} at {}:{}..{}. Retry with that edit id.",
                        accepted.id, forward.file, forward.start, end
                    ),
                )
                .lost("Nothing ran.")
                .fix(Fix::command(
                    "Undo this edit",
                    Applicability::None,
                    ["exact", "undo", name, "--expect", &accepted.id],
                )),
            );
        }
        let app = entry.parent().expect("app directory");
        let path = app.join(&forward.file);
        let before = inputs
            .file(&path)
            .ok()
            .filter(|bytes| contract::plan_digest(bytes) == forward.after_sha256)
            .and_then(|bytes| String::from_utf8(bytes).ok());
        let Some(before) = before else {
            return source_moved(self.at, &forward.file, &accepted.id, None);
        };
        let cut = forward.start..end;
        let diff = crate::edit::changed_lines(&before, cut.clone(), &forward.was);
        let mut after = before.clone();
        after.replace_range(cut, &forward.was);
        let mut inverse = SavedSplice::new(
            forward.file.clone(),
            forward.start,
            &forward.written,
            &forward.was,
            &after,
        );
        inverse.undid = Some(index);
        let place = api::EditPlace {
            file: forward.file.clone(),
            start: forward.start,
            end,
            was: forward.written.clone(),
        };
        let undid = accepted.id.clone();
        let record = match inputs.journal(&self.journal, accepted.point - 1) {
            Sent::Styled(record, ..) | Sent::ReopenedToken(record, _) | Sent::Record(record) => {
                record.clone()
            }
            _ => unreachable!("an undoable edit has a forward record"),
        };
        let Launched::InPlace(carrier) = &mut self.host else {
            unreachable!("only a web carrier can record an undoable edit");
        };
        let refused = |why| Refused::new(Code::EditRefused, why);
        carrier.ready().map_err(refused)?;
        let staged = match crate::edit::stage_text_for(
            &path,
            &before,
            &after,
            carrier.edit_holder().clone(),
        ) {
            Ok(staged) => staged,
            Err(WriteError::Moved(_)) => return source_moved(self.at, &place.file, &undid, None),
            Err(WriteError::Failed(error)) => return Err(refused(error)),
        };
        let mut taken = carrier.send_inverse(record.clone(), &inverse.splice);
        let sent = match (&record, &taken.result) {
            (
                Record::SetToken { .. },
                Ok(Answered::TokenSet(exact_session_host::Applied::Reopen)),
            ) => Sent::ReopenedToken(record, self.released.len()),
            (Record::SetStyle { .. }, Ok(Answered::StyleSet(_)))
            | (Record::SetToken { .. }, Ok(Answered::TokenSet(_))) => {
                Sent::Inverse(record, self.edits.len())
            }
            (_, Ok(other)) => {
                return style::edit_refused(self.at, style::protocol_refusal("undo", other))
            }
            (_, Err(diagnostic)) => return style::edit_refused(self.at, *diagnostic.clone()),
        };
        let prior = self.journal.len();
        let committed = self.commit_offer(staged, sent, &mut taken, UndoEdit::Splice(inverse));
        self.shift_selection(prior, &before, &after, &place);
        match committed {
            Err(OfferError::Write {
                error: WriteError::Moved(_),
                recovery,
            }) => return source_moved(self.at, &place.file, &undid, recovery.as_deref()),
            other => other?,
        }
        Ok(Said::Edited {
            diff,
            host: serde_json::to_value(taken)
                .map_err(|e| Refused::new(Code::Malformed, e.to_string()))?,
            design: self.host.about().design.clone(),
            edit: self.last_edit(),
            place: Some(place),
            undid: Some(undid),
        })
    }
}

fn source_moved(
    at: Revisions,
    file: &str,
    edit: &str,
    recovery: Option<&str>,
) -> Result<Said, Refused> {
    let mut message = format!("{file} changed after {edit}; re-read or revert it before undoing.");
    if let Some(recovery) = recovery {
        message.push(' ');
        message.push_str(recovery);
    }
    style::edit_refused(
        at,
        Diagnostic::new(ids::SESSION_SOURCE_MOVED, message)
            .lost("Nothing ran.")
            .fix(Fix::command(
                "Re-read the source or revert the intervening change",
                Applicability::None,
                ["exact", "explain", "session.source-moved"],
            )),
    )
}

fn nothing_to_undo(at: Revisions, name: &str) -> Result<Said, Refused> {
    style::edit_refused(
        at,
        Diagnostic::new(
            ids::SESSION_NOTHING_TO_UNDO,
            format!("This session has no accepted source edit to undo on `{name}`."),
        )
        .lost("Nothing ran."),
    )
}

impl Running {
    pub(crate) fn undo(&mut self, name: &str, expect: Option<&str>) -> Result<Said, Refused> {
        self.undo_with(name, expect, &mut UndoInputs)
    }

    fn undo_with(
        &mut self,
        name: &str,
        expect: Option<&str>,
        inputs: &mut impl InverseInputs,
    ) -> Result<Said, Refused> {
        let held = self.held.get_mut(name);
        if name.split('#').next() != Some("web") {
            let (at, diagnostic) = match held {
                Some(held) => (held.at, held.host.about().refusal("undo")),
                None => (
                    Revisions::default(),
                    exact_session_host::About {
                        host: name.into(),
                        design: String::new(),
                        platform: None,
                        refuses: vec![],
                    }
                    .refusal("undo"),
                ),
            };
            return style::edit_refused(at, diagnostic);
        }
        let Some(held) = held else {
            return nothing_to_undo(Revisions::default(), name);
        };
        if !matches!(held.host, Launched::InPlace(_)) {
            return style::edit_refused(held.at, held.host.about().refusal("undo"));
        }
        let app = self
            .app
            .as_deref()
            .ok_or_else(|| Refused::new(Code::Malformed, "the session holds no app source"))?;
        let prior = held.journal.len();
        let answer = held.undo(name, app, expect, inputs);
        if held.journal.len() != prior {
            self.sent += 1;
        }
        answer
    }
}

#[cfg(test)]
#[path = "undo_tests.rs"]
mod tests;
