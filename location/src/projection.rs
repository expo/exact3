use crate::*;
use alloc::collections::BTreeMap;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Phone,
    Wide,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    /// An outlet address is structural; it is not a destination's identity.
    pub address: Vec<String>,
    pub stack: Vec<Destination>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Projection {
    pub columns: Vec<Pane>,
    pub modals: Vec<Pane>,
}
impl Routes<'_> {
    pub fn declared_chain(&self, value: &Location) -> Result<Vec<Destination>, Refusal> {
        let mut chain = Vec::new();
        let row = self.row(value.destination.route())?;
        let mut parent = row.parent;
        while let Some(name) = parent {
            let r = self.row(name)?;
            let params: BTreeMap<_, _> = value
                .destination
                .params
                .iter()
                .filter(|(k, v)| {
                    r.params
                        .iter()
                        .any(|p| p.name == k.as_str() && p.kind == v.kind())
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            chain.push(self.destination(name, params)?);
            parent = r.parent;
        }
        chain.reverse();
        let context = value.context.clone().or_else(|| {
            row.default_context.map(|name| Destination {
                route: name.into(),
                params: BTreeMap::new(),
            })
        });
        if let Some(c) = context {
            // An explicit context replaces the declared root; parent details are retained.
            if chain
                .first()
                .is_some_and(|d| Some(d.route()) == row.default_context)
            {
                chain.remove(0);
            }
            if chain.first() != Some(&c) {
                chain.insert(0, c);
            }
        }
        if chain.last() != Some(&value.destination) {
            chain.push(value.destination.clone());
        }
        Ok(chain)
    }
    pub fn project(&self, value: &Location, width: Width) -> Result<Projection, Refusal> {
        self.validate(value)?;
        let mut result = Projection::default();
        self.project_at(value, width, Vec::new(), &mut result, false)?;
        Ok(result)
    }
    fn project_at(
        &self,
        v: &Location,
        width: Width,
        address: Vec<String>,
        out: &mut Projection,
        inside_modal: bool,
    ) -> Result<(), Refusal> {
        let chain = self.declared_chain(v)?;
        let mut modal = inside_modal;
        let mut segment = Vec::new();
        for destination in chain {
            let presentation = self.row(destination.route())?.presentation;
            let boundary = presentation == Presentation::Modal
                || (width == Width::Phone && presentation == Presentation::ModalOnPhone);
            if boundary {
                Self::place_segment(width, &address, out, modal, core::mem::take(&mut segment));
                modal = true;
            }
            segment.push(destination);
        }
        Self::place_segment(width, &address, out, modal, segment);
        for (name, child) in &v.outlets {
            let mut child_address = address.clone();
            child_address.push(name.clone());
            self.project_at(child, width, child_address, out, modal)?;
        }
        Ok(())
    }
    fn place_segment(
        width: Width,
        address: &[String],
        out: &mut Projection,
        modal: bool,
        chain: Vec<Destination>,
    ) {
        if chain.is_empty() {
            return;
        }
        if modal {
            out.modals.push(Pane {
                address: address.to_vec(),
                stack: chain,
            });
        } else if width == Width::Phone {
            if let Some(pane) = out.columns.first_mut() {
                pane.stack.extend(chain);
            } else {
                out.columns.push(Pane {
                    address: address.to_vec(),
                    stack: chain,
                });
            }
        } else if address.is_empty() {
            for destination in chain {
                out.columns.push(Pane {
                    address: address.to_vec(),
                    stack: vec![destination],
                });
            }
        } else {
            out.columns.push(Pane {
                address: address.to_vec(),
                stack: chain,
            });
        }
    }
    /// Cold Back pops the active projected pane at this width. Session Back reads visits.
    pub fn cold_back(&self, value: &Location, width: Width) -> Result<Projection, Refusal> {
        let mut projection = self.project(value, width)?;
        projection.pop();
        Ok(projection)
    }
}
impl Projection {
    pub fn active(&self) -> Option<&Destination> {
        self.modals
            .last()
            .or_else(|| self.columns.last())
            .and_then(|pane| pane.stack.last())
    }
    /// Remove one entry, then reveal the next entry or pane beneath it.
    pub fn pop(&mut self) -> Option<Destination> {
        let panes = if self.modals.is_empty() {
            &mut self.columns
        } else {
            &mut self.modals
        };
        let pane = panes.last_mut()?;
        let removed = pane.stack.pop();
        if pane.stack.is_empty() {
            panes.pop();
        }
        removed
    }
}
