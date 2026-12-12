use super::{atomic, css_whitespace, inline, Build, Child, Display, FloatSide, Position, Writing};

impl Build<'_, '_, '_> {
    pub(super) fn body_atomic_gaps(&self, body: usize, children: &[Child]) -> bool {
        let only_inline_containers = children.iter().all(|child| match child {
            Child::Text(t) => css_whitespace(t),
            Child::Element(id) => {
                let s = &self.styles[*id];
                s.hidden
                    || s.positioned
                    || s.float != FloatSide::None
                    || self.doc.elements[*id].name == "br"
                    || (inline(s.display)
                        && s.display != Display::Inline
                        && (!self.subtree_has_text(*id)
                            || (s.font.ready(self.doc) && atomic(s.display))))
            }
        });
        only_inline_containers || self.independent_inline_spacing(body, children)
    }

    // Replaced inlines and inline containers take their available width from
    // the containing block. A space may move them to another line, so the
    // checker must observe only geometry local to each box.
    fn independent_inline_spacing(&self, body: usize, children: &[Child]) -> bool {
        let plain_block = |id: usize| {
            let s = &self.styles[id];
            s.unstyled && s.display == Display::Block && s.writing == Writing::default()
        };
        plain_block(0)
            && plain_block(body)
            && self.doc.actions.is_empty()
            && self.before_boxes.iter().all(Option::is_none)
            && self
                .styles
                .iter()
                .all(|s| !s.positioned && s.float == FloatSide::None)
            && children.iter().all(|child| match child {
                Child::Text(t) => css_whitespace(t),
                Child::Element(id) => match self.styles[*id].display {
                    Display::InlineGrid | Display::InlineFlex | Display::InlineBlock => true,
                    Display::Inline => self.leaves[*id].is_some(),
                    Display::Block => {
                        plain_block(*id) && self.doc.elements[*id].children.is_empty()
                    }
                    _ => false,
                },
            })
            && crate::compare::only_atomic_geometry(self.doc, body, |id| {
                self.computed[id].style.position == Position::Relative
            })
    }
}
