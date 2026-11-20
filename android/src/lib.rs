//! Android's native reader for the shared Exact scene.

use exact_engine_api::{Engine, Event, Metrics, Platform, Verdict, Viewport};
use exact_engine_interim::{Interim, Links};
use exact_scene::{Acknowledgement, Role, Snapshot, Target};

/// The native Android object selected for a scene drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Android's platform text view.
    Text,
    /// Android's platform button.
    Button,
}

/// One platform-native object and the scene identity it presents.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub kind: Kind,
    pub target: Target,
    pub text: String,
    pub frame: [f32; 4],
    pub enabled: bool,
}

/// The first Android slice's deterministic scene measurer.
///
/// Native controls own their face and typography. Negotiating Android's text metrics with the
/// shared layout is a later row in the control table.
pub struct FixedMeasure;
impl Platform for FixedMeasure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let natural = text.chars().count() as f32 * size * 0.55;
        let measured = if width.is_finite() {
            natural.min(width.max(0.0))
        } else {
            natural
        };
        Metrics {
            width: measured,
            height: size * 1.2,
            baseline: size,
        }
    }
}

struct Pending {
    snapshot: Snapshot,
    views: Vec<View>,
    acknowledgement: Acknowledgement,
}

/// One owner-thread Interim session and the last Android presentation it acknowledged.
pub struct Session {
    engine: Interim,
    snapshot: Snapshot,
    views: Vec<View>,
    pending: Option<Pending>,
}

impl Session {
    /// Boot a delivered plan and prepare its first native presentation.
    pub fn boot(
        plan: &[u8],
        session: u64,
        width: f32,
        height: f32,
        font: f32,
    ) -> Result<Self, String> {
        Self::boot_with(plan, session, width, height, font, Box::new(FixedMeasure))
    }

    /// Boot with the platform's synchronous text measurer.
    pub fn boot_with(
        plan: &[u8],
        session: u64,
        width: f32,
        height: f32,
        font: f32,
        measure: Box<dyn Platform>,
    ) -> Result<Self, String> {
        let mut engine = Interim::from_plan(
            plan,
            session,
            measure,
            Viewport {
                width,
                height,
                font,
            },
            Links::ALL,
        )?;
        engine
            .open("/")
            .map_err(|error| format!("open: {error:?}"))?;
        let mut out = Self {
            engine,
            snapshot: Snapshot::default(),
            views: vec![],
            pending: None,
        };
        out.prepare()?;
        Ok(out)
    }

    /// The controls Android has applied and acknowledged.
    pub fn views(&self) -> &[View] {
        &self.views
    }

    /// The next atomic presentation, retained until Android applies it.
    pub fn pending(&self) -> Option<&[View]> {
        self.pending
            .as_ref()
            .map(|pending| pending.views.as_slice())
    }

    /// Record that the main thread applied the complete pending presentation.
    pub fn acknowledge(&mut self) -> Result<(), String> {
        let pending = self
            .pending
            .take()
            .ok_or("no Android presentation to acknowledge")?;
        match self.engine.acknowledge(pending.acknowledgement) {
            Verdict::Accepted => {
                (self.snapshot, self.views) = (pending.snapshot, pending.views);
                self.prepare()
            }
            verdict => Err(format!("Android acknowledgement was {verdict:?}")),
        }
    }

    /// Run one shown button input. Stale targets are dropped without changing the presentation.
    pub fn press(&mut self, target: Target) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("apply and acknowledge the pending Android presentation first".into());
        }
        let queued = self.engine.post(Event::Shown {
            revision: target.revision,
            generation: target.generation,
            input: Box::new(Event::Press { node: target.node }),
        });
        if queued != Verdict::Queued {
            return Err(format!("Android press was {queued:?} before its turn"));
        }
        match self.engine.run() {
            Verdict::Accepted | Verdict::Dropped => self.prepare(),
            verdict => Err(format!("Android press turn was {verdict:?}")),
        }
    }

    fn prepare(&mut self) -> Result<(), String> {
        let Some(revision) = self.engine.take_revision()? else {
            return Ok(());
        };
        let acknowledgement = Acknowledgement::new(
            revision.header.session,
            revision.header.revision,
            revision.header.generation,
        );
        let mut snapshot = self.snapshot.clone();
        snapshot.apply(&revision)?;
        let read = exact_painted::read(&snapshot)?;
        let mut views = Vec::new();
        for drawing in read.display {
            let kind = match drawing.drawn_by_role.map(|role| role.role) {
                Some(Role::Button) => Some(Kind::Button),
                Some(role) => {
                    return Err(format!(
                        "android does not present native role {} (node {})",
                        role.name(),
                        drawing.node
                    ))
                }
                None if drawing.text.is_some() => Some(Kind::Text),
                None => None,
            };
            let Some(kind) = kind else {
                if drawing.paint.is_some() {
                    return Err(format!(
                        "android does not yet present painted box node {}",
                        drawing.node
                    ));
                }
                continue;
            };
            if drawing.paint.is_some()
                || drawing.font.is_some()
                || drawing.colour.is_some()
                || drawing.heading.is_some()
                || drawing.clip != exact_painted::Clip::Unclipped
            {
                return Err(format!(
                    "android does not yet present authored ink or clipping on node {}",
                    drawing.node
                ));
            }
            let node = snapshot.item(drawing.node).unwrap().node;
            views.push(View {
                kind,
                target: Target::new(snapshot.header.revision, drawing.node, node.generation),
                text: drawing.text.unwrap_or_default(),
                frame: drawing.rectangle.into(),
                enabled: node.flags & exact_scene::flag::DISABLED == 0,
            });
        }
        self.pending = Some(Pending {
            snapshot,
            views,
            acknowledgement,
        });
        Ok(())
    }
}

#[cfg(target_os = "android")]
mod jni;
