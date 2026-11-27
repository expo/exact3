use super::engine::{
    demand::{CellId, DemandValue::Int, Expr},
    document::Document,
    layout_seam::{Constraints, LayoutKind, LayoutOutput},
    style_ir::{StyleOperand, StylePropId, StyleValue},
    window::WindowRequest::{self, *},
    CoreFault, CoreSession, CoreVerdict, RefusalCause, SlotId,
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};

pub fn refused(f: CoreFault) -> CoreVerdict {
    CoreVerdict::Refused(RefusalCause::Fault(f))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    FirstWrite,
    IntoView,
    LayoutReceipt,
    BeforeSwap,
    Commit,
}

pub struct Fixture {
    pub s: CoreSession,
    pub root: SlotId,
    pub inner: SlotId,
    pub source: CellId,
    pub divisor: CellId,
    binding: CellId,
}

pub fn container(i: u32) -> Result<(LayoutKind, String), CoreFault> {
    Ok((LayoutKind::Container, i.to_string()))
}
pub fn leaf(i: u32) -> Result<(LayoutKind, String), CoreFault> {
    Ok((LayoutKind::Text, i.to_string()))
}
pub fn length(n: i32) -> Option<StyleOperand> {
    Some(StyleOperand::Value(StyleValue::Length(n)))
}

impl Fixture {
    pub fn new(n: u32) -> Self {
        let mut s = CoreSession::new(10);
        let source = s.source(Int(16)).unwrap();
        let divisor = s.source(Int(0)).unwrap();
        let binding = s.derive(Expr::Divide(source, divisor)).unwrap();
        let (root, inner) = s
            .turn(|t| {
                let root = t.layout_node(
                    "root",
                    None,
                    LayoutKind::Container,
                    Constraints::new(6400, 6400),
                    Default::default(),
                )?;
                t.mount_window(root, n)?;
                t.queue_window(root, Seek, 0..2)?;
                t.into_view(|q| {
                    q.document(root, |d| {
                        d.apply_window(Seek, container)?;
                        let inner = d.member(1).ok_or(CoreFault::StaleSlot)?;
                        d.nested(inner, |child| {
                            child.mount_window(n)?;
                            child.queue_window(Seek, 0..1)?;
                            child.apply_window(Seek, leaf)?;
                            child.layout()?;
                            Ok(())
                        })?;
                        Ok((root, inner))
                    })
                })
            })
            .unwrap();
        let epoch = s.take_revision().unwrap().epoch;
        s.acknowledge(epoch).unwrap();
        s.turn(|t| {
            t.schedule_timer()?;
            t.set_text(root, "prior")?;
            t.propose_effect(17)?;
            for kind in [Seek, HeldEdge, DeferredEdge] {
                t.queue_window(root, kind, 1..3)?;
            }
            t.queue_window(root, Seek, 2..4)
        })
        .unwrap();
        Self {
            s,
            root,
            inner,
            source,
            divisor,
            binding,
        }
    }

    pub fn attempt(&mut self, case: &str, site: Site) -> Result<(), CoreVerdict> {
        let (root, inner, source, binding) = (self.root, self.inner, self.source, self.binding);
        if site == Site::BeforeSwap {
            self.s.limits().committed_effects = self.s.effects().len();
        }
        let result = self.s.turn(|t| {
            t.set_text(root, "candidate")?;
            if site == Site::FirstWrite {
                return Err(CoreFault::DivByZero);
            }
            t.write_cell(source, Int(32))?;
            t.schedule_timer()?;
            t.propose_effect(29)?;
            t.queue_window(root, Seek, 4..6)?;
            t.into_view(|q| {
                assert_eq!(q.read_cell(source)?, Int(32));
                q.document(root, |d| {
                    if case.starts_with("absorbed/") {
                        assert!(!apply_binding(d, binding, case == "absorbed/true")?);
                    }
                    d.apply_window(
                        match case {
                            "window/held_edge" => HeldEdge,
                            "window/deferred_edge" => DeferredEdge,
                            _ => Seek,
                        },
                        container,
                    )?;
                    if case == "phase/nested" {
                        d.nested(inner, |child| {
                            child.queue_window(Seek, 2..4)?;
                            child.apply_window(Seek, leaf)?;
                            child.set_style(StylePropId::HEIGHT, length(1024))?;
                            assert_eq!(child.layout()?.rect.height, 1024);
                            if site == Site::LayoutReceipt {
                                return Err(CoreFault::DivByZero);
                            }
                            Ok(())
                        })?;
                    }
                    d.set_style(StylePropId::HEIGHT, length(2048))?;
                    assert_eq!(d.style()?.height, StyleValue::Length(2048));
                    if site != Site::IntoView {
                        assert_eq!(d.layout()?.rect.height, 2048);
                        if site == Site::LayoutReceipt {
                            return Err(CoreFault::DivByZero);
                        }
                    }
                    Ok(())
                })
            })?;
            if site == Site::IntoView {
                return Err(CoreFault::DivByZero);
            }
            Ok(())
        });
        self.s.limits().committed_effects = usize::MAX;
        result
    }

    pub fn scene(&self) -> Vec<(SlotId, String, Option<LayoutOutput>)> {
        let reader = self.s.reader();
        (0..reader.len())
            .map(|i| {
                let row = reader.node_at(i).unwrap();
                (row.id, row.text.try_string().unwrap(), row.layout)
            })
            .collect()
    }
    pub fn members(&self) -> Vec<(u32, SlotId)> {
        [self.root, self.inner]
            .into_iter()
            .flat_map(|root| {
                let w = self.s.window(root).unwrap();
                w.visible().map(|i| (i, w.member(i).unwrap()))
            })
            .collect()
    }
    pub fn queues(&self) -> Vec<(WindowRequest, core::ops::Range<u32>)> {
        let w = self.s.window(self.root).unwrap();
        [Seek, HeldEdge, DeferredEdge]
            .into_iter()
            .flat_map(|k| (0..).map_while(move |offset| w.queued(k, offset).map(|r| (k, r))))
            .collect()
    }
    pub fn publication(&mut self) -> (u64, u64, Vec<u8>) {
        let revision = self.s.take_revision().unwrap();
        let bytes = revision.delta.encode().unwrap();
        self.s.acknowledge(revision.epoch).unwrap();
        (revision.base, revision.epoch, bytes)
    }
    pub fn follow(&mut self) -> Result<(SlotId, LayoutOutput), CoreVerdict> {
        let (root, source) = (self.root, self.source);
        self.s.turn(|t| {
            if t.read_cell(source)? != Int(16) {
                return Err(CoreFault::InvalidPlan);
            }
            let id = t.create_text("ordinary")?;
            t.set_text(root, "following")?;
            t.into_view(|q| Ok((id, q.layout(root)?)))
        })
    }
    pub fn observe_binding(&mut self, property: bool) -> bool {
        let (root, binding) = (self.root, self.binding);
        self.s
            .turn(|t| t.into_view(|q| q.document(root, |d| apply_binding(d, binding, property))))
            .unwrap()
    }
    pub fn retry_binding(&mut self, property: bool, repair: bool) -> bool {
        let (root, divisor, binding) = (self.root, self.divisor, self.binding);
        self.s
            .turn(|t| {
                if repair {
                    t.write_cell(divisor, Int(2))?;
                }
                t.into_view(|q| {
                    q.document(root, |d| {
                        let set = apply_binding(d, binding, property)?;
                        d.apply_window(Seek, container)?;
                        Ok(set)
                    })
                })
            })
            .unwrap()
    }
}
fn apply_binding(
    d: &mut Document<'_, '_>,
    binding: CellId,
    property: bool,
) -> Result<bool, CoreFault> {
    let value = d.optional_binding(binding)?;
    if property {
        d.set_text(if value.is_some() { "bound" } else { "" })?;
    } else {
        d.set_style(
            StylePropId::HEIGHT,
            value.and_then(|v| match v {
                Int(n) => length(n as i32),
                _ => None,
            }),
        )?;
    }
    Ok(value.is_some())
}
