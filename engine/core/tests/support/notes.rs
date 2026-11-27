//! Hostless Notes fixture built with the same public turn operations as other fixtures.
use exact_core::{
    keyed::Scalar,
    layout_seam::{Constraints, LayoutKind},
    CoreFault, CoreSession, CoreVerdict, SlotId, Turn,
};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub struct NoteNodes {
    pub frame: SlotId,
    pub input: SlotId,
    save: SlotId,
}

#[derive(Clone)]
struct Detail {
    nodes: NoteNodes,
    list: SlotId,
    key: Scalar,
    has_draft: bool,
}

#[derive(Clone)]
struct Draft {
    list: SlotId,
    key: Scalar,
    text: String,
}

#[derive(Clone, Default)]
pub struct Notes {
    detail: Option<Detail>,
    draft: Option<Rc<Draft>>,
}

impl Notes {
    pub fn turn<T>(
        &mut self,
        session: &mut CoreSession,
        run: impl FnOnce(&mut Self, &mut Turn<'_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        let mut candidate = self.clone();
        let result = session.turn(|turn| run(&mut candidate, turn))?;
        *self = candidate;
        Ok(result)
    }

    pub fn detail(&self) -> Option<NoteNodes> {
        self.detail.as_ref().map(|detail| detail.nodes)
    }

    pub fn open_note(
        &mut self,
        turn: &mut Turn<'_>,
        list: SlotId,
        occurrence: SlotId,
        space: Constraints,
    ) -> Result<NoteNodes, CoreFault> {
        if self.detail.is_some() {
            return Err(CoreFault::StaleBase);
        }
        let collection = turn.collection(list).ok_or(CoreFault::StaleBase)?;
        let row = collection.row(occurrence).ok_or(CoreFault::StaleBase)?;
        let key = row.fields()[collection.schema().key_field].clone();
        let draft = self
            .draft
            .as_ref()
            .filter(|d| d.list == list && d.key == key);
        let frame = turn.layout_node("", None, LayoutKind::Container, space, Default::default())?;
        let input = turn.layout_node(
            draft.map_or("", |d| d.text.as_str()),
            Some(frame),
            LayoutKind::Text,
            space,
            Default::default(),
        )?;
        let save = turn.layout_node(
            "Save",
            Some(frame),
            LayoutKind::Text,
            space,
            Default::default(),
        )?;
        let nodes = NoteNodes { frame, input, save };
        self.detail = Some(Detail {
            nodes,
            list,
            key,
            has_draft: draft.is_some(),
        });
        Ok(nodes)
    }

    fn detail_for(&self, frame: SlotId) -> Result<&Detail, CoreFault> {
        self.detail
            .as_ref()
            .filter(|detail| detail.nodes.frame == frame)
            .ok_or(CoreFault::StaleBase)
    }

    pub fn note_reply(
        &self,
        turn: &mut Turn<'_>,
        frame: SlotId,
        text: &str,
    ) -> Result<(), CoreFault> {
        let detail = self.detail_for(frame)?;
        if !detail.has_draft {
            turn.set_text(detail.nodes.input, text)?;
        }
        Ok(())
    }

    pub fn type_note(
        &mut self,
        turn: &mut Turn<'_>,
        frame: SlotId,
        text: &str,
    ) -> Result<(), CoreFault> {
        let detail = self.detail_for(frame)?;
        turn.set_text(detail.nodes.input, text)?;
        self.draft = Some(Rc::new(Draft {
            list: detail.list,
            key: detail.key.clone(),
            text: text.to_owned(),
        }));
        self.detail.as_mut().unwrap().has_draft = true;
        Ok(())
    }

    pub fn back_from_note(&mut self, turn: &mut Turn<'_>, frame: SlotId) -> Result<(), CoreFault> {
        let detail = self.detail_for(frame)?;
        turn.remove(detail.nodes.save)?;
        turn.remove(detail.nodes.input)?;
        turn.remove(frame)?;
        self.detail = None;
        Ok(())
    }
}
