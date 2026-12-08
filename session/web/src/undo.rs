use super::*;
use exact_session_host::{BuildInput, CheckedStyle, SourceSplice};
use serde_json::Value;

impl Web {
    pub(super) fn prepare_replacement(
        &self,
        candidate: exact_static_web::Design,
        file: String,
        text: &str,
    ) -> Result<(Prepared, String, Value), String> {
        let (name, publication) = self.spare_publication();
        let (next, key) = self.publish_replacement(candidate, &publication)?;
        let mut sources = self.sources.clone();
        sources.accept(&file, text);
        Ok((
            Prepared::Reopen {
                next: Box::new(next),
                file,
                text: text.to_owned(),
                publication,
            },
            key,
            serde_json::json!({"reopen":name,"revision":sources.revision()}),
        ))
    }

    pub(super) fn prepare_inverse_design(
        &self,
        record: &Record,
        splice: &SourceSplice,
    ) -> Result<(Prepared, String, Option<BuildInput>, Value), String> {
        let (path, before) = self
            .design
            .selected_design()
            .ok_or("The page has no selected design; reopen the app on its selected design")?;
        if self.design.app().join(&splice.file) != path
            || self.replaying
                && exact_session::authored::design_path(self.design.app()).as_deref() != Some(path)
        {
            return Err("The selected design changed; reopen the page before undoing".into());
        }
        let after = splice.apply(before)?;
        let input = BuildInput::changed(&splice.file, before, &after);
        let file = self.design_file()?.to_owned();
        if let Record::SetToken {
            name, range: None, ..
        } = record
        {
            if let Some(value) = exact_session::edit::restored_token_value(&after, name) {
                if let Ok(mut checked) = self.design.prepare_token_edit(name, &value) {
                    if checked.design() == after && !checked.requires_reopen() {
                        let key = build::key(&checked.table["inputs_sha256"])?;
                        let table = std::mem::take(&mut checked.table);
                        return Ok((Prepared::Design { file, checked }, key, input, table));
                    }
                }
            }
        }
        if self.replaying {
            return Err("The token inverse no longer fits its recorded publication".into());
        }
        let candidate = exact_static_web::Design::read_session(
            self.design.app().to_owned(),
            self.design.source().to_owned(),
            Some(path.to_owned()),
            after.clone(),
            self.design.source_overlays().into_iter().skip(1).collect(),
        );
        let (prepared, key, table) = self.prepare_replacement(candidate, file, &after)?;
        Ok((prepared, key, input, table))
    }

    pub(super) fn inverse(&mut self, record: Record, splice: &SourceSplice) -> Answer {
        let refused = |host: &Self, message| {
            host.refused_for(exact_diag::ids::SESSION_REFUSED, message, "undo")
        };
        if !self.replaying {
            if let Err(error) = self.design.check_imports() {
                return refused(self, error);
            }
        }
        if matches!(record, Record::SetToken { .. }) {
            return self.answer_edit(record, Candidate::InverseDesign(splice), !self.replaying);
        }
        let app = self.design.app();
        let path = app.join(&splice.file);
        let Some(before) = self.design.source_at(&path) else {
            return refused(
                self,
                format!(
                    "{} is outside this publication; reopen the page",
                    splice.file
                ),
            );
        };
        let after = match splice.apply(before) {
            Ok(after) => after,
            Err(error) => return refused(self, error),
        };
        let mut overlays = self.design.source_overlays();
        let text = overlays
            .iter_mut()
            .find(|(source, _)| *source == path)
            .expect("the publication holds the edited source");
        text.1.clone_from(&after);
        let design = self.design.held_design_overlays();
        let compiled = exact_session::edit::mapped_source_with_design(
            &app.join("app.contract"),
            path,
            overlays,
            &design,
        );
        let compiled = match compiled {
            Ok(compiled) => compiled,
            Err(error) => {
                return refused(
                    self,
                    exact_session::edit::compile_refusal(error, app, None)
                        .message()
                        .into(),
                )
            }
        };
        let before = before.to_owned();
        let checked = CheckedStyle {
            before: &before,
            after: &after,
            compiled: &compiled,
            range: [
                splice.start as u32,
                (splice.start + splice.was.len()) as u32,
            ],
            selected: false,
            claim: &|| true,
        };
        self.answer_edit(record, Candidate::Source(checked), !self.replaying)
    }
}
