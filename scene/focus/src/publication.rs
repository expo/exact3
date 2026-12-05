//! A focus-selected publisher over the core scene's receipt stream (LLP 1177.024).

use crate::focus_facts::{Change, FocusFacts};
use exact_scene::dom::SceneDom;
use exact_scene::{Acknowledgement, Facts, Header, Producer, Revision};

#[derive(Clone, Debug)]
pub struct Publication {
    /// The ordinary scene revision. Focus inputs use only bits reserved by the
    /// selected catalogue.
    pub scene: Revision,
    /// The extension bytes, empty when no focus fact changed.
    pub focus: Vec<u8>,
    /// The expected extent travels with the base revision.
    pub focus_extent: usize,
}

pub struct Publisher {
    core: Producer,
    focus: FocusFacts,
    roots: Vec<u32>,
    session: u64,
    generation: u32,
    sequence: u64,
    acknowledged: u64,
    flight: Option<Flight>,
}

struct Flight {
    core_revision: Option<u64>,
    roots: Vec<u32>,
    focus: Change,
}

impl Publisher {
    pub fn new(session: u64, generation: u32) -> Result<Self, String> {
        Ok(Self {
            core: Producer::new(session, generation)?,
            focus: FocusFacts::default(),
            roots: Vec::new(),
            session,
            generation,
            sequence: 0,
            acknowledged: 0,
            flight: None,
        })
    }

    /// Publish from the settled kernel. While a revision is in flight the
    /// core and the focus observations wait for the same acknowledgement.
    pub fn publish(
        &mut self,
        kernel: &dyn SceneDom,
        facts: &Facts<'_>,
    ) -> Result<Option<Publication>, String> {
        if self.flight.is_some() {
            return Ok(None);
        }
        let revision = self
            .sequence
            .checked_add(1)
            .ok_or("focus revision sequence exhausted; restart the session")?;
        let core = self.core.publish(kernel, facts)?;
        let change = self.focus.collect(kernel, &self.core, core.as_ref());
        let mut change = self.recover(change)?;
        if core.is_none() && change.bytes.is_empty() && change.flags.is_empty() {
            self.focus.accept(change);
            return Ok(None);
        }
        let core_revision = core.as_ref().map(|r| r.header.revision);
        let mut scene = core.unwrap_or_else(|| Revision {
            header: Header {
                session: self.session,
                generation: self.generation,
                schema: exact_scene::SCHEMA,
                roots: self.roots.len() as u32,
                ..Header::default()
            },
            children: self.roots.clone(),
            ..Revision::default()
        });
        let projected = self.project_flags(&mut scene, &mut change);
        self.recover(projected)?;
        let roots = scene.children[..scene.header.roots as usize].to_vec();
        scene.header.base = if scene.header.whole == 0 { self.acknowledged } else { 0 };
        scene.header.revision = revision;
        self.sequence = revision;
        let focus = std::mem::take(&mut change.bytes);
        self.flight = Some(Flight { core_revision, roots, focus: change });
        Ok(Some(Publication { scene, focus_extent: focus.len(), focus }))
    }

    #[cfg(debug_assertions)]
    pub fn group_work(&self) -> [usize; 4] {
        self.focus.group_work
    }

    #[cfg(debug_assertions)]
    pub fn group_kernel_calls(&self) -> usize {
        self.focus.group_kernel_calls
    }

    fn recover<T>(&mut self, result: Result<T, String>) -> Result<T, String> {
        result.inspect_err(|_| {
            self.core.refused();
            self.acknowledged = 0;
        })
    }

    fn project_flags(&self, scene: &mut Revision, change: &mut Change) -> Result<(), String> {
        for node in &mut scene.nodes {
            let key = node.key();
            node.flags |= self.focus.flags(change, key);
            change.flags.remove(&key);
        }
        let limit = "focus gate rows exceed the child arena; split the screen";
        for (key, flags) in std::mem::take(&mut change.flags) {
            let item =
                self.core.snapshot().item(key as u32).expect("changed flags name a mounted node");
            let mut node = item.node;
            node.flags |= flags;
            node.children_offset = u32::try_from(scene.children.len()).map_err(|_| limit)?;
            node.children_count = u32::try_from(item.children.len()).map_err(|_| limit)?;
            node.children_offset.checked_add(node.children_count).ok_or(limit)?;
            scene.children.extend_from_slice(&item.children);
            scene.nodes.push(node);
            scene.header.tables |= 1 << exact_scene::Table::Node as u32;
        }
        Ok(())
    }

    pub fn acknowledge(&mut self, shown: &Acknowledgement) -> Result<(), String> {
        self.check_identity(shown)?;
        if shown.revision == self.acknowledged && self.acknowledged != 0 {
            return Ok(());
        }
        if let Some(revision) = self.flight(shown)?.core_revision {
            self.core.acknowledge(&Acknowledgement { revision, ..*shown })?;
        }
        let flight = self.flight.take().expect("validated focus acknowledgement");
        self.focus.accept(flight.focus);
        self.roots = flight.roots;
        self.acknowledged = shown.revision;
        Ok(())
    }

    /// The consumer kept its prior revision. Resend the whole scene and facts.
    pub fn refuse(&mut self, shown: &Acknowledgement) -> Result<(), String> {
        self.check_identity(shown)?;
        self.flight(shown)?;
        self.core.refused();
        self.acknowledged = 0;
        self.flight = None;
        Ok(())
    }

    fn check_identity(&self, shown: &Acknowledgement) -> Result<(), String> {
        if (shown.session, shown.generation) != (self.session, self.generation) {
            return Err(
                "focus acknowledgement from another session or generation; restart the consumer"
                    .into(),
            );
        }
        Ok(())
    }

    fn flight(&self, shown: &Acknowledgement) -> Result<&Flight, String> {
        self.flight.as_ref().filter(|_| shown.revision == self.sequence)
            .ok_or_else(|| "focus acknowledgement does not name the revision in flight; acknowledge the revision presented".into())
    }
}
