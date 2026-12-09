use super::*;

impl Runner {
    pub(super) fn observe<G: Game>(
        &mut self,
        expect: &Expect,
        position: usize,
        report: &mut Report,
    ) -> (Status, String) {
        match expect {
            Expect::World(condition) => {
                let value = condition.evaluate(&self.sim.world());
                let status = if value.holds {
                    Status::Passed
                } else {
                    Status::Failed
                };
                (status, value.seen)
            }
            Expect::Cue {
                kind,
                source,
                count,
                range,
            } => self.cues(kind, *source, *count, *range),
            Expect::Message {
                topic,
                count,
                range,
            } => self.messages(topic, *count, *range),
            Expect::Look(look) => self.look(look),
            Expect::Budget(budget) => self.budget(*budget),
            Expect::Pin(pin) => self.pin::<G>(pin, position, report),
        }
    }

    fn entries(&self, range: JournalRange) -> impl Iterator<Item = &JournalEntry> {
        let current = self.sim.tick().0;
        let start = match range {
            JournalRange::SinceLastStep => self.journal_start,
            JournalRange::SinceTicks(ticks) => self
                .journal
                .iter()
                .position(|entry| entry.tick().0 >= current.saturating_sub(ticks))
                .unwrap_or(self.journal.len()),
        };
        self.journal[start..].iter()
    }

    fn cues(
        &self,
        name: &str,
        source: Option<Entity>,
        count: usize,
        range: JournalRange,
    ) -> (Status, String) {
        let all: Vec<_> = self
            .entries(range)
            .filter_map(|entry| match entry {
                JournalEntry::Cue { kind, cue, .. } => Some((kind, cue)),
                JournalEntry::Message(_) => None,
            })
            .collect();
        let omitted = all.len().saturating_sub(8);
        let listed = all.iter().skip(omitted).map(|(kind, cue)| {
            format!(
                "cue `{kind}` from {} at tick {}",
                cue.key.source.map_or_else(
                    || "no entity".to_owned(),
                    |entity| format!("entity {entity}")
                ),
                cue.key.tick.0
            )
        });
        let seen = all
            .iter()
            .filter(|(kind, cue)| {
                kind.as_str() == name && source.is_none_or(|from| cue.key.source == Some(from))
            })
            .count();
        let status = if seen == count {
            Status::Passed
        } else {
            Status::Failed
        };
        let omission = if omitted == 0 {
            String::new()
        } else {
            format!("{omitted} earlier cues omitted; ")
        };
        (
            status,
            format!("saw {seen}; cues: {omission}{}", joined(listed)),
        )
    }

    fn messages(&self, topic: &str, count: usize, range: JournalRange) -> (Status, String) {
        let all: Vec<_> = self
            .entries(range)
            .filter_map(|entry| match entry {
                JournalEntry::Message(message) => Some(message),
                JournalEntry::Cue { .. } => None,
            })
            .collect();
        let listed = all
            .iter()
            .map(|message| format!("`{}` at {}", message.topic, message.tick.0));
        let seen = all.iter().filter(|message| message.topic == topic).count();
        let status = if seen == count {
            Status::Passed
        } else {
            Status::Failed
        };
        (status, format!("saw {seen}; messages: {}", joined(listed)))
    }

    fn look(&self, look: &Look) -> (Status, String) {
        let Some(index) = self.view_index(look.view) else {
            return (Status::Refused, format!("view {} is absent", look.view));
        };
        if self.views[index].camera().is_none() {
            return (
                Status::Failed,
                format!(
                    "view {} has no camera at tick {}; set one in `Game::view` for this tick",
                    look.view,
                    self.sim.tick().0
                ),
            );
        }
        let spec = &self.specs[index];
        let report = self.renderer.report(&self.sim, &self.views[index], 1.0);
        let mut records = report.seen.iter().filter(|seen| look.target.matches(seen));
        let Some(first) = records.next() else {
            let mut message = format!("not drawn; report had {} records", report.seen.len());
            if report.seen.is_empty() {
                message += " (a scenario draws with the producers Scenario::renderer gives it)";
            }
            return (Status::Failed, message);
        };
        let [mut left, mut top, mut right, mut bottom] = first.placed.rect;
        for seen in records {
            left = left.min(seen.placed.rect[0]);
            top = top.min(seen.placed.rect[1]);
            right = right.max(seen.placed.rect[2]);
            bottom = bottom.max(seen.placed.rect[3]);
        }
        let pixels = self.views[index].size_pixels();
        let view = [0.0, 0.0, pixels[0] as f32, pixels[1] as f32];
        let scaled = |points: f32| (points * spec.scale + 0.5) as u32 as f32;
        let safe = [
            scaled(spec.safe_area[3]),
            scaled(spec.safe_area[0]),
            pixels[0] as f32 - scaled(spec.safe_area[1]),
            pixels[1] as f32 - scaled(spec.safe_area[2]),
        ];
        let inside = |rect: [f32; 4]| {
            left >= rect[0] && top >= rect[1] && right <= rect[2] && bottom <= rect[3]
        };
        let size = [(right - left) / spec.scale, (bottom - top) / spec.scale];
        let size_ok = look
            .at_least_points
            .is_none_or(|minimum| size[0] >= minimum[0] && size[1] >= minimum[1]);
        let passed = (!look.inside_view || inside(view))
            && (!look.inside_safe_area || inside(safe))
            && size_ok;
        let minimum = look.at_least_points.map_or_else(
            || "no least size".to_owned(),
            |minimum| format!("at least {}x{} points", minimum[0], minimum[1]),
        );
        (
            if passed { Status::Passed } else { Status::Failed },
            format!(
                "asked for {} in view {} rectangle [0,0,{},{}]: inside view {}, inside safe rectangle [{},{},{},{}] {}, {minimum}; saw rect [{left},{top},{right},{bottom}], size {}x{} points, inside view {}, inside safe {}",
                look.target,
                look.view,
                view[2],
                view[3],
                look.inside_view,
                safe[0],
                safe[1],
                safe[2],
                safe[3],
                look.inside_safe_area,
                size[0],
                size[1],
                inside(view),
                inside(safe)
            ),
        )
    }

    fn budget(&self, budget: Budget) -> (Status, String) {
        let worst = self
            .samples
            .iter()
            .copied()
            .max_by_key(|sample| sample.value(budget.kind));
        let Some(worst) = worst else {
            return (
                Status::Unverified,
                "no tick ran in the preceding step, so the budget has no sample".to_owned(),
            );
        };
        if budget.kind != BudgetKind::BytesUploaded && !exact_game_core::Counters::COUNTED {
            return (
                Status::Unverified,
                "this release build does not count logical work; run a development build"
                    .to_owned(),
            );
        }
        let value = worst.value(budget.kind);
        (
            if value <= budget.at_most {
                Status::Passed
            } else {
                Status::Failed
            },
            format!("maximum {value} at tick {}", worst.tick.0),
        )
    }

    fn pin<G: Game>(&self, pin: &Pin, position: usize, report: &mut Report) -> (Status, String) {
        let world = self.sim.hash();
        let emitted = self.sim.emitted_digest();
        report.pins.push(PinReport::new(
            position as u64,
            self.sim.tick(),
            world,
            emitted,
            PinEvidence::here(),
        ));
        if pin.world.is_none() && pin.emitted.is_none() {
            return (
                Status::Passed,
                format!("recorded world {world:#018x}, emitted {emitted:#018x}"),
            );
        }
        let moved_world = pin.world.is_some_and(|expected| expected != world);
        let moved_emitted = pin.emitted.is_some_and(|expected| expected != emitted);
        if !moved_world && !moved_emitted {
            return (
                Status::Passed,
                format!("world {world:#018x}, emitted {emitted:#018x}"),
            );
        }
        let difference = if moved_world {
            pin.state.as_ref().and_then(|expected| {
                first_difference(expected, &self.sim.save())
                    .ok()
                    .flatten()
                    .map(|difference| difference.describe(&G::registration()))
            })
        } else {
            None
        };
        (
            Status::Failed,
            format!(
                "expected world {}, emitted {}; saw world {world:#018x}, emitted {emitted:#018x}{}",
                pin.world
                    .map_or_else(|| "unrecorded".to_owned(), |value| format!("{value:#018x}")),
                pin.emitted
                    .map_or_else(|| "unrecorded".to_owned(), |value| format!("{value:#018x}")),
                difference.map_or(String::new(), |text| format!("; first difference: {text}"))
            ),
        )
    }
}
