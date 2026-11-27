//! The renderer's reading of a simulation's poses and looks after a present.

use super::*;

impl Renderer {
    /// Reads the simulation's poses and looks.
    pub(super) fn read_world(&mut self, sim: &Sim, same: bool) {
        let looks = sim.looks();
        // A restore rereads every look and breaks every replaced pose.
        let over = !same || looks.starts_over(self.serial);
        if over || sim.tick() != self.tick || self.fault(RenderFault::CountsPresents) {
            self.poses.turn();
        }
        if !same {
            self.lifetime = Some(sim.lifetime().clone());
            self.revision = Revision(0);
            self.poses.forget_entities();
            self.state.logical[0].fill(Pose::IDENTITY);
        }
        let world = sim.world();
        let wants_poses = self.state.sub_count > 0
            || self
                .slots
                .iter()
                .any(|s| s.registered.wants_poses || s.registered.pose_order.is_some());
        let mut breaks = std::mem::take(&mut self.breaks);
        breaks.clear();
        breaks.extend(looks.breaks().iter().map(|entity| entity.index));
        exact_game_core::data::shared_sort_by_key_with(&mut breaks, &mut self.sort, |&i| i as u64);
        breaks.dedup();
        let pages = world.pages::<WorldPose>();
        #[cfg(debug_assertions)]
        if self.fault(RenderFault::RemovedSpans) {
            for (page, span) in world.changed_pages::<WorldPose>(self.revision) {
                for row in span {
                    std::hint::black_box(pages.page(page).and_then(|p| p.get(row)));
                    self.counters.pose_rows_visited += 1;
                }
            }
        }
        let uncounted_absences = self.fault(RenderFault::UncountedPoseAbsences);
        #[cfg(debug_assertions)]
        let allocator_probe = self.fault(RenderFault::PoseAllocatorPerRow);
        #[cfg(debug_assertions)]
        let presence_probe = self.fault(RenderFault::PosePresencePerRow);
        let all_present = self.fault(RenderFault::PoseDenseAllPresent);
        let linear = self.fault(RenderFault::LinearBreakSearch);
        let slot_by_slot = linear
            || self.fault(RenderFault::PoseRunSlotBySlot)
            || self.fault(RenderFault::PhysicalPoseComparison)
            || self.fault(RenderFault::ProbeEveryMover)
            || self.fault(RenderFault::InstanceTakesEntitySlot);
        #[cfg(debug_assertions)]
        if self.fault(RenderFault::UploadWhole) {
            world.query::<&WorldPose>().for_each_entity(|e, pose| {
                if cfg!(debug_assertions) {
                    self.counters.pose_rows_visited += 1;
                }
                let broken = break_search(&breaks, e.index, linear).0;
                self.write_entity_pose(e.index, pose.0, over || broken, wants_poses);
            });
        }
        let mut unmarked = if self.fault(RenderFault::BreakMarksOnly)
            || self.fault(RenderFault::BreakSecondTraversal)
        {
            &[][..]
        } else {
            breaks.as_slice()
        };
        if !self.fault(RenderFault::UploadWhole) {
            let (per, mut break_at) = (pages.rows(), 0);
            for (number, words, whole) in pages.changed(self.revision) {
                if !unmarked.is_empty() {
                    self.settle_breaks(&pages, &mut unmarked, Some((number, &words)), wants_poses);
                }
                let page = pages.page(number);
                // Sixteen changed rows amortize run dispatch on a partial page.
                let dense = !slot_by_slot
                    && (whole || words.iter().map(|w| w.count_ones()).sum::<u32>() >= 16);
                let mut visit = |index: u32, values: &[WorldPose]| {
                    let present = !values.is_empty();
                    let count = values.len().max(1) as u32;
                    #[cfg(debug_assertions)]
                    if allocator_probe {
                        for index in index..index + count {
                            std::hint::black_box(world.alive(exact_game_core::Entity {
                                index,
                                generation: 0,
                            }));
                        }
                    }
                    #[cfg(debug_assertions)]
                    if presence_probe {
                        for index in index..index + count {
                            std::hint::black_box(pages.get(index));
                        }
                    }
                    if (!dense || !present && !uncounted_absences) && cfg!(debug_assertions) {
                        self.counters.pose_rows_visited += 1;
                    }
                    if !present {
                        if !self.fault(RenderFault::KeepsRemovedPose) && self.poses.holds(index) {
                            if wants_poses {
                                self.moved(index, &Pose::IDENTITY, false);
                            }
                            self.write_pose(index, Pose::IDENTITY, true);
                        }
                    } else if slot_by_slot {
                        let pose = pages.get(index).expect("a present marked pose").0;
                        let broken = break_search(&breaks, index, linear).0;
                        self.write_entity_pose(index, pose, over || broken, wants_poses);
                    } else {
                        let first = index;
                        let mut index = index;
                        let end = index + count;
                        while index < end {
                            while break_at < breaks.len() && breaks[break_at] < index {
                                break_at += 1;
                            }
                            let broken = over || breaks.get(break_at) == Some(&index);
                            let next = if over {
                                end
                            } else if broken {
                                index + 1
                            } else {
                                end.min(breaks.get(break_at).copied().unwrap_or(end))
                            };
                            self.write_present_run(
                                index,
                                &values[(index - first) as usize..(next - first) as usize],
                                broken,
                            );
                            index = next;
                        }
                    }
                };
                for (w, &word) in words[..per / 64].iter().enumerate() {
                    let presence = page.as_ref().map_or(0, |p| p.word(w));
                    let mut bits = if dense { word & !presence } else { word };
                    while bits != 0 {
                        let row = bits.trailing_zeros() as usize;
                        visit(
                            (number * per + w * 64 + row) as u32,
                            if presence >> row & 1 != 0 {
                                std::slice::from_ref(
                                    page.as_ref()
                                        .unwrap()
                                        .get(w * 64 + row)
                                        .expect("a present marked pose"),
                                )
                            } else {
                                &[]
                            },
                        );
                        bits &= bits - 1;
                    }
                }
                if dense {
                    if let Some(page) = page {
                        let mut copy = |range| {
                            page.for_each_run(range, |row, values| {
                                visit((number * per + row) as u32, values);
                            })
                        };
                        if whole || all_present {
                            copy(0..per);
                        } else {
                            let mut run = 0..0;
                            for (w, &word) in words[..per / 64].iter().enumerate() {
                                let mut bits = word;
                                while bits != 0 {
                                    let bit = bits.trailing_zeros() as usize;
                                    let len = (bits >> bit).trailing_ones() as usize;
                                    let start = w * 64 + bit;
                                    if run.end != start {
                                        if !run.is_empty() {
                                            copy(run);
                                        }
                                        run = start..start;
                                    }
                                    run.end = start + len;
                                    bits &= !(u64::MAX >> (64 - len) << bit);
                                }
                            }
                            if !run.is_empty() {
                                copy(run);
                            }
                        }
                    }
                }
            }
        }
        if !unmarked.is_empty() {
            self.settle_breaks(&pages, &mut unmarked, None, wants_poses);
        }
        #[cfg(debug_assertions)]
        if self.fault(RenderFault::BreakSecondTraversal) && !breaks.is_empty() {
            let per = pages.rows();
            let mut changed = pages.changed(self.revision).peekable();
            for &index in &breaks {
                let page = index as usize / per;
                while changed.peek().is_some_and(|(n, _, _)| *n < page) {
                    changed.next();
                }
                let row = index as usize % per;
                let marked = changed.peek().is_some_and(|(n, words, _)| {
                    *n == page && words[row / 64] >> (row % 64) & 1 != 0
                });
                if !marked {
                    if cfg!(debug_assertions) {
                        self.counters.pose_rows_visited += 1;
                    }
                    if let Some(pose) = pages.get(index) {
                        self.write_entity_pose(index, pose.0, true, wants_poses);
                    }
                }
            }
        }
        self.breaks = breaks;
        drop(pages);
        self.revision = world.revision();
        let since = same.then_some(self.serial);
        let mut known = std::mem::take(&mut self.known);
        self.read_looks(
            None,
            looks,
            since,
            &mut known,
            over,
            LookSource {
                world: &world,
                previous_tick: same.then_some(self.tick),
                restart: None,
            },
        );
        self.known = known;
        (self.serial, self.tick) = (looks.serial(), sim.tick());
    }
}
