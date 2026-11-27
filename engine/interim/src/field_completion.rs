use super::super::*;
use exact_kernel::NodeType;
use exact_plan::EventKind;
use exact_scene::{flag, Observed, Phase, Target};

pub(super) fn required(plan: &Plan) -> bool {
    plan.nodes.iter().any(|node| {
        node.node_type == NodeType::TextInput as u8
            && node
                .handlers
                .iter()
                .any(|handler| plan.handler(handler).event == EventKind::Change)
    })
}

pub(crate) fn completed_value(record: &Observation) -> bool {
    record.kind == Observed::Value as u32 && record.phase == Phase::Completed as u32
}

/// A node in the companion's applied snapshot and the acknowledgement beside it.
#[doc(hidden)]
pub struct DisplayedNode {
    pub stamp: Acknowledgement,
    pub acknowledged: u64,
    pub flags: u32,
}

#[inline(never)]
pub(crate) fn admit_shown_field_observation(
    record: Observation,
    revision: u64,
    generation: u32,
) -> Verdict {
    shown_input::shown_observation_envelope(record, revision, generation)
}

pub(crate) struct Completion<'a, S: Answering> {
    stamp: Acknowledgement,
    image: Option<&'a dyn CompanionInput<S>>,
    pub(crate) secure: bool,
}

impl<S: Answering> Completion<'_, S> {
    pub(crate) fn admits_revision(&self, record: Observation) -> bool {
        self.stamp.revision != 0 && self.stamp.revision == record.revision
    }

    pub(crate) fn image_observation(
        &self,
        engine: &Interim<S>,
        record: Observation,
        value: &[u8],
    ) -> Option<Result<Option<Event>, Verdict>> {
        let image = self.image?;
        Some(self.admit_image(engine, image, record, value))
    }

    fn admit_image(
        &self,
        engine: &Interim<S>,
        image: &dyn CompanionInput<S>,
        record: Observation,
        value: &[u8],
    ) -> Result<Option<Event>, Verdict> {
        if record.session != self.stamp.session || record.generation != self.stamp.generation {
            return Err(Verdict::Dropped);
        }
        let target = Target::new(record.revision, record.node, record.node_generation);
        let text = host::observation_text(record, value)?;
        if !image.admits(engine, target, flag::EDITABLE) {
            return Err(Verdict::Dropped);
        }
        Ok(Some(Event::Text {
            node: target.node,
            text: text.to_owned(),
        }))
    }
}

impl<S: Answering> Interim<S> {
    #[inline(never)]
    pub(crate) fn dispatch_completed_observation(
        &mut self,
        event: &Event,
        shown_secure: bool,
        companion: Option<&dyn CompanionInput<S>>,
        legacy_generation: &mut u32,
    ) -> Option<Verdict> {
        let Event::Observed { record, value } = event else {
            return None;
        };
        let completed = completed_value(record);
        let field = if completed || companion.is_none() && shown_input::field_observation(record) {
            self.field_completion(record, companion)
        } else {
            None
        };
        let Some(completion) = field else {
            // A plain image with a Change reader has a construction generation.
            // Its other field observations still lower through the ordinary host.
            if shown_input::field_observation(record)
                && companion.is_some_and(|image| {
                    image.dialog_scope().is_none()
                        && image.generation() == record.generation
                        && record.generation != 1
                })
            {
                *legacy_generation = self.scene.acknowledged_observation().generation;
            }
            return None;
        };
        let mut cause = event.clone();
        let secure = shown_secure
            || completion.secure
            || if companion.is_some() {
                // The image publisher holds the displayed field, independently of the core scene.
                self.live_field_privacy(record.node, Some(record.node_generation))
                    .unwrap_or(true)
            } else {
                self.delivery_is_private(event)
            };
        let superseded = completed && !completion.admits_revision(*record);
        if secure {
            self.mask_private_record(record::PrivateRecord::Cause(&mut cause));
        } else if superseded {
            // Nothing runs for it, and the field may have been private when it was captured.
            if let Event::Observed { record, value } = &mut cause {
                record::clear_observation(record, value);
            }
        } else if companion.is_none() || !completion.admits_revision(*record) {
            if let Event::Observed { record, value } = &mut cause {
                self.mask_lost_field_observation(record, value);
            }
        }

        let verdict = self.posted_turn(Cause::Event(cause), |engine| {
            if superseded {
                return Verdict::Dropped;
            }
            let baseline = if completed {
                let Some((baseline, settled)) =
                    value.split_at_checked(record.value_offset as usize)
                else {
                    return Verdict::Dropped;
                };
                if settled.len() != record.value_count as usize
                    || std::str::from_utf8(baseline).is_err()
                {
                    return Verdict::Dropped;
                }
                Some(baseline)
            } else {
                None
            };
            let Some(runner) = &engine.runner else {
                return Verdict::Dropped;
            };
            let resolved = completion
                .image_observation(engine, *record, value)
                .unwrap_or_else(|| {
                    layout::with_input_facts(runner, engine.at.scene_facts(), |facts| {
                        engine
                            .scene
                            .observed(*record, value, runner.kernel(), facts)
                    })
                });
            if let Some(baseline) = baseline {
                let Ok(Some(Event::Text { text, .. })) = resolved else {
                    return Verdict::Dropped;
                };
                engine.commit_completed_value(*record, baseline, text)
            } else {
                match resolved {
                    Ok(edit) => engine.commit_observed_edit(*record, edit),
                    Err(verdict) => verdict,
                }
            }
        });
        if secure {
            self.mask_private_record(record::PrivateRecord::Writes);
        }
        Some(verdict)
    }

    fn field_completion<'a>(
        &self,
        record: &Observation,
        companion: Option<&'a dyn CompanionInput<S>>,
    ) -> Option<Completion<'a, S>> {
        let (stamp, secure, image) = if let Some(companion) = companion {
            let shown = companion.displayed(record.node)?;
            if shown.flags & flag::FIELDCHANGE == 0 {
                return None;
            }
            let mut stamp = shown.stamp;
            let secure = companion.secure_field(Target::new(stamp.revision, record.node, 0));
            if shown.acknowledged != stamp.revision {
                stamp.revision = 0;
            }
            (stamp, secure, Some(companion))
        } else {
            let shown = self.scene.snapshot();
            let node = shown.item(record.node)?.node;
            if node.flags & flag::FIELDCHANGE == 0 {
                return None;
            }
            let secure = shown
                .row::<exact_scene::FieldHints>(record.node)
                .is_some_and(|(hints, _)| hints.secure != 0);
            (self.scene.acknowledged_observation(), secure, None)
        };
        Some(Completion {
            stamp,
            secure,
            image,
        })
    }

    #[doc(hidden)]
    pub fn field_publication_generation(&self) -> Result<Option<u32>, String> {
        self.input_slots
            .fields
            .as_deref()
            .map_or(Ok(None), |fields| {
                fields.completion_generation(self.scene.session())
            })
    }

    pub(super) fn commit_completed_value(
        &mut self,
        record: Observation,
        baseline: &[u8],
        text: String,
    ) -> Verdict {
        let Some(runner) = &mut self.runner else {
            return Verdict::Dropped;
        };
        if !runner.kernel().node(record.node).is_some_and(|field| {
            field.key.generation == record.node_generation && field.node_type == NodeType::TextInput
        }) {
            return Verdict::Dropped;
        }
        if baseline == text.as_bytes() {
            return Verdict::Accepted;
        }
        let verdict = committed(
            &mut self.at.refusal,
            runner.dispatch(record.node, Raw::Change(ControlValue::Text(text))),
        );
        if verdict == Verdict::Accepted {
            if let Some(progress) = &mut self.input_slots.fields {
                progress.applied(record.node, record.node_generation);
            }
        }
        verdict
    }

    fn commit_observed_edit(&mut self, record: Observation, edit: Option<Event>) -> Verdict {
        let Some(edit) = edit else {
            return Verdict::Accepted;
        };
        let Event::Text { node, text } = edit else {
            unreachable!("a field observation only produces text");
        };
        let runner = self
            .runner
            .as_mut()
            .expect("an admitted observation has a runner");
        let verdict = committed(
            &mut self.at.refusal,
            runner.dispatch(node, Raw::Input(ControlValue::Text(text))),
        );
        if verdict == Verdict::Accepted {
            if let Some(progress) = &mut self.input_slots.fields {
                progress.applied(node, record.node_generation);
            }
        }
        verdict
    }
}
