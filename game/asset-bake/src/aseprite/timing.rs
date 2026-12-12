//! A tag's frame, selected rectangle and gameplay channels share the same tick boundaries.
use super::Sheet;
use exact_game_clips::{Clip, Key, Kind};
use std::collections::{btree_map::Entry, BTreeMap};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Direction {
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
}

impl Direction {
    pub(super) fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "forward" => Self::Forward,
            "reverse" => Self::Reverse,
            "pingpong" => Self::PingPong,
            "pingpong_reverse" => Self::PingPongReverse,
            _ => return None,
        })
    }
}

#[derive(PartialEq)]
pub(super) struct Tag {
    pub(super) name: String,
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) direction: Direction,
}

impl Tag {
    fn order(&self) -> Vec<usize> {
        let mut indices: Vec<_> = (self.from..=self.to).collect();
        if matches!(
            self.direction,
            Direction::Reverse | Direction::PingPongReverse
        ) {
            indices.reverse();
        }
        if indices.len() > 2
            && matches!(
                self.direction,
                Direction::PingPong | Direction::PingPongReverse
            )
        {
            for i in (1..indices.len() - 1).rev() {
                indices.push(indices[i]);
            }
        }
        indices
    }

    fn clip(&self, group: &str, sheet: &Sheet, hz: u32) -> Result<Clip, String> {
        let mut elapsed = 0u64;
        let mut end = 0u32;
        let mut starts = Vec::new();
        for index in self.order() {
            let frame = &sheet.frames[index];
            // Round each cumulative boundary so a sub-tick remainder carries into later cels.
            elapsed += u64::from(frame.duration);
            let rounded = (u128::from(elapsed) * u128::from(hz) + 500) / 1000;
            if rounded <= u128::from(end) || rounded > u128::from(exact_game_clips::MAX_LENGTH) {
                return Err(format!(
                    "tag {} frame {index} ({}): boundary at tick {rounded} must follow {end} and fit in the clip",
                    self.name, frame.name
                ));
            }
            starts.push((end, index));
            end = rounded as u32;
        }
        let mut draft = Clip::build(&format!("{group}/{}", self.name), end)
            .channel(
                "frame",
                Kind::Frame,
                starts
                    .iter()
                    .map(|&(t, i)| Key::step(t, i as i32))
                    .collect(),
            )
            .channel(
                "cell",
                Kind::Frame,
                starts
                    .iter()
                    .map(|&(t, i)| Key::step(t, sheet.frames[i].cell as i32))
                    .collect(),
            );
        let numbers = |name: &str, values: &dyn Fn(usize) -> i32| -> Result<Vec<Key>, String> {
            starts
                .iter()
                .map(|&(tick, index)| {
                    let value = values(index);
                    let scalar = value as f32;
                    if f64::from(scalar) != f64::from(value) {
                        return Err(format!(
                            "tag {} frame {index}: {name} {value} is not exactly representable",
                            self.name
                        ));
                    }
                    Ok(Key::step(tick, scalar))
                })
                .collect()
        };
        if let Some(hit) = &sheet.hitbox {
            for (i, name) in ["hitbox-x", "hitbox-y", "hitbox-width", "hitbox-height"]
                .iter()
                .enumerate()
            {
                draft = draft.channel(name, Kind::Number, numbers(name, &|frame| hit[frame][i])?);
            }
        }
        if let Some(lift) = &sheet.lift {
            draft = draft.channel("lift", Kind::Number, numbers("lift", &|frame| lift[frame])?);
        }
        draft
            .finish()
            .map_err(|e| format!("tag {}: {e}", self.name))
    }
}

fn join_track<T: PartialEq>(
    target: &mut Option<Vec<T>>,
    incoming: Option<Vec<T>>,
    track: &str,
) -> Result<(), String> {
    if let Some(values) = incoming {
        if let Some(old) = target {
            if let Some(frame) = old.iter().zip(&values).position(|(a, b)| a != b) {
                return Err(format!("frame {frame}: layers disagree on {track}"));
            }
        } else {
            *target = Some(values);
        }
    }
    Ok(())
}

fn join(target: &mut Sheet, next: Sheet) -> Result<(), String> {
    if target.frames.len() != next.frames.len() {
        return Err(format!(
            "frame {}: layers have different frame counts",
            target.frames.len().min(next.frames.len())
        ));
    }
    for (index, (a, b)) in target.frames.iter().zip(&next.frames).enumerate() {
        if a != b {
            return Err(format!(
                "frame {index} ({} / {}): layers must share names, durations, source sizes, pivots and catalogue cells",
                a.name, b.name
            ));
        }
    }
    if target.tags != next.tags {
        let index = target
            .tags
            .iter()
            .zip(&next.tags)
            .position(|(a, b)| a != b)
            .unwrap_or(target.tags.len().min(next.tags.len()));
        let changed = target
            .tags
            .get(index)
            .or_else(|| next.tags.get(index))
            .expect("different tags");
        return Err(format!(
            "tag {} at frame {}: layers have different playback ranges or directions",
            changed.name, changed.from
        ));
    }
    join_track(&mut target.hitbox, next.hitbox, "hitbox")?;
    join_track(&mut target.lift, next.lift, "lift")
}

fn collect_sheets(
    rows: impl Iterator<Item = (String, String, Sheet)>,
) -> Result<BTreeMap<String, (String, Sheet)>, (String, String)> {
    let mut timelines = BTreeMap::new();
    for (file, group, sheet) in rows {
        match timelines.entry(group) {
            Entry::Vacant(e) => {
                e.insert((file, sheet));
            }
            Entry::Occupied(mut e) => {
                let (previous, target) = e.get_mut();
                join(target, sheet)
                    .map_err(|e| (file, format!("{e} (compared with {previous})")))?;
            }
        }
    }
    Ok(timelines)
}

pub(crate) fn clips(
    rows: impl Iterator<Item = (String, String, Sheet)>,
    hz: u32,
) -> Result<Vec<Clip>, (String, String)> {
    let mut clips = Vec::new();
    for (group, (file, sheet)) in collect_sheets(rows)? {
        for tag in &sheet.tags {
            clips.push(
                tag.clip(&group, &sheet, hz)
                    .map_err(|why| (file.clone(), why))?,
            );
        }
    }
    Ok(clips)
}
