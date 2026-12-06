//! Checked typed edits and their source replay.
use super::*;

impl<E: Carries + crate::Resolved + crate::Provenance> State<E> {
    /// The source as opened with each typed edit before between-turn call `cursor` applied.
    pub(super) fn source_at(&self, opened: &[u8], cursor: usize) -> Result<Vec<u8>, String> {
        let mut text = String::from_utf8_lossy(opened).into_owned();
        for (_, entry) in &self.between[..cursor] {
            if let Between::Call {
                op:
                    Op::SetStyle {
                        test_id,
                        property,
                        value,
                    },
                source,
                ..
            } = entry
            {
                let edited = match source {
                    Some(SourceEdit::Argument(place, replacement)) => {
                        let cut = place.start..place.end;
                        if text.get(cut.clone()) != Some(place.was.as_str()) {
                            return Err("The recorded component argument changed before replay. Reopen on the recorded source.".into());
                        }
                        text.replace_range(cut, replacement);
                        continue;
                    }
                    Some(SourceEdit::Declaration(place)) => {
                        crate::edit::replay_at(&text, place, test_id, property, value)
                    }
                    None => {
                        crate::edit::apply(&text, test_id, property, value).map(|(after, _)| after)
                    }
                };
                let refused = |r: crate::edit::Refusal| {
                    format!("a typed edit replays refused: {}", r.message())
                };
                text = edited.map_err(refused)?;
            }
        }
        Ok(text.into_bytes())
    }
    /// A typed edit prepares a replay against the checked text. The source writer and
    /// the replacement engine take effect once the candidate reproduces the journal.
    pub(super) fn set_style(
        &mut self,
        op: Op,
        selected: Option<crate::edit::SelectedSite>,
        expect: Option<&str>,
    ) -> Result<api::EditedStyle, Box<exact_diag::Diagnostic>> {
        let Op::SetStyle {
            test_id,
            property,
            value,
        } = &op
        else {
            unreachable!("only a typed edit is set here")
        };
        let refused = |reason: crate::edit::Refusal| Err(Box::new(reason.diagnostic()));
        let compile = |reason: String| refused(crate::edit::Refusal::Compile(reason));
        let Some(app) = self.app.clone() else {
            return compile(
                "the session acts for no app directory, so it holds no source to edit".into(),
            );
        };
        if let Err(error) = self.check_saved_design() {
            return compile(error);
        }
        let target = crate::edit::StyleTarget {
            test_id,
            place: selected.as_ref().map(|site| &site.place),
            expect,
            revision: selected.as_ref().map(|site| site.revision.as_str()),
            component: selected.as_ref().and_then(|site| site.component),
            call: selected.as_ref().and_then(|site| site.call.as_ref()),
        };
        let edit = match crate::edit::check_target(&app, target, property, value, None) {
            Ok(edit) => edit,
            Err(r) => return refused(r),
        };
        let place = edit.place();
        let range = [place.start as u32, place.end as u32];
        let graph = self.authored.as_ref().and_then(|sources| {
            let before = sources.as_ref().ok()?;
            if before.text("app.contract")? != edit.before {
                return None;
            }
            let mut after = before.clone();
            after.accept("app.contract", &edit.after);
            Some((
                before.contract_revision().into(),
                after.contract_revision().into(),
            ))
        });
        let shift = crate::authored::Shift::new("app.contract", &edit.before, &edit.after, range)
            .with_graph(graph)
            .with_held(selected.and_then(|site| site.held));
        let staged = match crate::edit::stage(&edit) {
            Ok(staged) => staged,
            Err(error) => return compile(error),
        };
        let texts = vec![(edit.path.clone(), edit.after.clone())];
        let only_token_edits = self
            .between
            .iter()
            .filter_map(|(_, record)| record.call())
            .all(|op| {
                !matches!(
                    op,
                    Op::Studio {
                        op: exact_studio::api::Op::Edit { .. },
                        ..
                    }
                )
            });
        let saved_design = match (&self.design, &self.kept) {
            (Some(path), Some((opened, _))) if only_token_edits => {
                match String::from_utf8(opened.clone()) {
                    Ok(text) => Some((path.clone(), text)),
                    Err(error) => {
                        return compile(format!("Read the opening app.forma: {error}"));
                    }
                }
            }
            _ => None,
        };
        let replayed = contract::with_contract_texts(texts, || {
            let replay_design = saved_design.is_some();
            let rebuild = || {
                self.rebuild(
                    self.journal.len(),
                    self.between.len(),
                    None,
                    Some((staged, replay_design)),
                )
            };
            if let Some((path, text)) = saved_design {
                contract::with_design_text(&path, text, rebuild)
            } else {
                rebuild()
            }
        });
        if let Err(error) = replayed {
            return compile(error.message);
        }
        self.source = Some(match self.source.take() {
            None => TrackedFile::UnchangedOutside {
                opened: edit.before.into_bytes(),
                written: edit.after.into_bytes(),
            },
            Some(TrackedFile::UnchangedOutside { opened, written })
                if edit.before.as_bytes() == written.as_slice() =>
            {
                TrackedFile::UnchangedOutside {
                    opened,
                    written: edit.after.into_bytes(),
                }
            }
            Some(_) => TrackedFile::ExternallyChanged,
        });
        let source = match edit.argument_replacement {
            Some(replacement) => Some(SourceEdit::Argument(place.clone(), replacement)),
            None => edit.declaration.map(SourceEdit::Declaration),
        };
        self.journal_call_at(op, source);
        self.source_shifts.push((self.between.len(), shift));
        Ok(api::EditedStyle {
            diff: edit.diff,
            edit: self.last_edit(),
            place,
        })
    }
}
