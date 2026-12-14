use super::{css_whitespace, Build, Child, Display, FloatSide, Position, Writing};

impl Build<'_, '_, '_> {
    /// Anonymous lines in normal flow translate the blocks between them
    /// without sizing their replaced content (CSS 2 §§9.2.1.1 and 9.4.1).
    /// The browser still lays out the text and checks both viewport axes.
    pub(super) fn independent_replaced_sizes(&self, body: usize) -> bool {
        if !self.doc.actions.is_empty()
            || self.before_boxes.iter().any(Option::is_some)
            || [0, body].iter().any(|&i| {
                let s = &self.styles[i];
                !s.unstyled || s.writing != Writing::default() || s.display != Display::Block
            })
            || self
                .computed
                .iter()
                .any(|c| c.style.position != Position::Static || c.style.float != FloatSide::None)
        {
            return false;
        }
        let mut replaced = false;
        for child in &self.doc.elements[body].children {
            let Child::Element(i) = *child else { continue };
            let container = &self.styles[i];
            if container.hidden {
                continue;
            }
            if !matches!(
                container.display,
                Display::Block | Display::Flex | Display::Grid | Display::FlowRoot
            ) || container.replaced.is_some()
                || self.computed[i]
                    .style
                    .overflow
                    .contains(&exact_layout::Overflow::Auto)
            {
                return false;
            }
            for content in &self.doc.elements[i].children {
                match content {
                    Child::Text(t) if css_whitespace(t) => (),
                    Child::Element(j) if self.styles[*j].hidden => (),
                    Child::Element(j) if self.leaves[*j].is_some() => replaced = true,
                    _ => return false,
                }
            }
        }
        replaced && crate::compare::only_local_client_sizes(self.doc, body)
    }
}
