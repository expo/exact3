#![allow(dead_code)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Engine, Event, Reply, Verdict, Viewport};
use exact_kernel::{Kernel, Offer};
use exact_scene::{Acknowledgement, Facts, Producer, Snapshot};
use std::path::Path;

pub struct Harness {
    pub engine: Option<CoreEngine>,
    kernel: Kernel,
    visits: Vec<(u64, String)>,
    batch: u64,
}

impl Harness {
    fn sync_kernel(&mut self) {
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        if let Some(rev) = engine.take_revision().unwrap() {
            let _ = engine.acknowledge(Acknowledgement {
                session: rev.header.session,
                generation: rev.header.generation,
                revision: rev.header.revision,
            });
        }
        let snap = engine.style_snapshot().unwrap();
        let next = snap.into_kernel();
        let mut ops = Vec::new();
        let old_ids: std::collections::BTreeSet<u32> = self
            .kernel
            .preorder_where(&self.kernel.roots(), |_, _| true)
            .into_iter()
            .collect();
        let new_order = next.preorder_where(&next.roots(), |_, _| true);
        let new_ids: std::collections::BTreeSet<u32> = new_order.iter().copied().collect();
        let mut changed_nodes = false;
        for &id in &new_order {
            let n = next.node(id).unwrap();
            let existed = old_ids.contains(&id);
            if !existed {
                changed_nodes = true;
                ops.push(exact_kernel::Op::CreateView {
                    id,
                    node_type: n.node_type,
                });
            }
            let style_changed =
                !existed || self.kernel.node(id).is_none_or(|old| old.style != n.style);
            if style_changed {
                let mut patch = n.style.clone();
                if existed {
                    if let Some(old) = self.kernel.node(id) {
                        let mut diff_mask = exact_kernel::StyleMask::EMPTY;
                        for sid in exact_kernel::StyleId::ALL {
                            if old.style.mask.has(sid) || n.style.mask.has(sid) {
                                if old.style.get(sid) != n.style.get(sid) {
                                    diff_mask.set(sid);
                                }
                            }
                        }
                        patch.mask = diff_mask;
                        patch.written = diff_mask;
                    }
                }
                if !existed || !patch.mask.is_empty() {
                    ops.push(exact_kernel::Op::SetStyle {
                        id,
                        patch: Box::new(patch),
                    });
                }
            }
            for (prop, val) in n.props.iter() {
                let prop_changed = !existed
                    || self.kernel.node(id).and_then(|old| old.props.get(prop)) != Some(val);
                if prop_changed {
                    if !matches!(
                        prop,
                        exact_kernel::PropId::ScrollTop | exact_kernel::PropId::ScrollLeft
                    ) {
                        changed_nodes = true;
                    }
                    ops.push(exact_kernel::Op::SetProp {
                        id,
                        prop,
                        value: val.clone(),
                    });
                }
            }
        }
        for &id in &new_order {
            let n = next.node(id).unwrap();
            let children = n.children();
            let children_changed = !old_ids.contains(&id)
                || self
                    .kernel
                    .node(id)
                    .is_none_or(|old| old.children() != children);
            if children_changed && (!children.is_empty() || old_ids.contains(&id)) {
                changed_nodes = true;
                ops.push(exact_kernel::Op::SetChildren { id, children });
            }
        }
        for root in next.roots() {
            if !self.kernel.roots().contains(&root) {
                changed_nodes = true;
                ops.push(exact_kernel::Op::AttachRoot { id: root });
            }
        }
        for &id in &old_ids {
            if !new_ids.contains(&id) {
                changed_nodes = true;
                ops.push(exact_kernel::Op::DestroyView { id });
            }
        }
        if !ops.is_empty() {
            self.batch += 1;
            let root = next.roots().first().copied().unwrap_or(1);
            self.kernel.apply(root, self.batch, &ops).unwrap();
            if self.batch == 1 {
                let _ = self.kernel.set_root_font_size(17.);
            }
            if changed_nodes || self.batch == 1 {
                let roots = self.kernel.roots();
                for root in roots {
                    self.kernel
                        .compute_layout(root, Offer::definite(390., 844.))
                        .unwrap();
                }
            }
        }
        self.visits = current_visits(self.engine.as_ref().unwrap());
    }

    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    pub fn kernel_mut(&mut self) -> &mut Kernel {
        &mut self.kernel
    }

    pub fn roots(&self) -> Vec<u32> {
        self.kernel.roots()
    }

    pub fn visits(&self) -> Vec<(u64, String)> {
        self.visits.clone()
    }

    pub fn deliver_first(&mut self, body: Vec<u8>) {
        let engine = self.engine.as_mut().expect("live CoreEngine");
        let work = engine.take_work();
        let req = work.first().expect("expected pending HTTP work");
        assert_eq!(
            engine.deliver(
                &req.capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body,
                },
            ),
            Verdict::Accepted
        );
        self.sync_kernel();
    }
}

fn current_visits(engine: &CoreEngine) -> Vec<(u64, String)> {
    let plan = engine.plan();
    let Some(router_slot) = plan.router else {
        return Vec::new();
    };
    let Ok(routes) = exact_core_route::Routes::new(plan) else {
        return Vec::new();
    };
    let Some(val) = engine.slot_by_name(plan.str(plan.slot(router_slot).name)) else {
        return Vec::new();
    };
    let Some(router) = routes.router(val) else {
        return Vec::new();
    };
    router
        .tabs
        .iter()
        .find(|t| t.name == router.tab)
        .map(|t| t.stack.iter().map(|e| (e.id, e.name.clone())).collect())
        .unwrap_or_default()
}

pub fn boot(path: &str) -> Harness {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path);
    start(contract::compile_path(&path).unwrap())
}
pub fn source(text: &str) -> Harness {
    start(contract::compile(text).unwrap())
}
pub fn paint_fixture(path: &str) -> Harness {
    boot(path)
}
pub fn start(plan: exact_plan::Plan) -> Harness {
    let host = HostInputs {
        viewport: Viewport {
            width: 390.,
            height: 844.,
            font: 17.,
        },
        platform: Box::new(Mono),
        column: exact_kernel::style::metrics::column(),
    };
    if let Ok(mut engine) = CoreEngine::new(plan.clone(), 1, host) {
        engine.open("/").unwrap();
        let mut h = Harness {
            engine: Some(engine),
            kernel: Kernel::with_monospace(),
            visits: Vec::new(),
            batch: 0,
        };
        h.sync_kernel();
        return h;
    }
    let mut kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    let _ = kernel.set_root_font_size(17.);
    let roots = kernel.roots();
    for root in roots {
        kernel
            .compute_layout(root, Offer::definite(390., 844.))
            .unwrap();
    }
    Harness {
        engine: None,
        kernel,
        visits: Vec::new(),
        batch: 1,
    }
}
pub fn layout(r: &mut Harness) {
    for root in r.roots() {
        r.kernel_mut()
            .compute_layout(root, Offer::definite(390., 844.))
            .unwrap();
    }
}
pub fn press(r: &mut Harness, test_id: &str) {
    let engine = r.engine.as_mut().expect("live CoreEngine");
    let node = engine
        .style_snapshot()
        .unwrap()
        .find_by_test_id(test_id)
        .unwrap_or_else(|| panic!("testId={test_id} not found"));
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    r.sync_kernel();
}
pub fn reply(r: &mut Harness, target: &str, file: &str) {
    let engine = r.engine.as_mut().expect("live CoreEngine");
    let requests = engine.take_work();
    let request = requests.iter().find(|r| r.target == target).unwrap();
    let body = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps/notes/data")
            .join(file),
    )
    .unwrap();
    assert_eq!(
        engine.deliver(
            &request.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body,
            },
        ),
        Verdict::Accepted
    );
    r.sync_kernel();
}
pub fn snapshot(k: &Kernel, visits: &[(u64, String)]) -> Snapshot {
    let revision = Producer::new(1, 1)
        .unwrap()
        .publish(
            k,
            &Facts {
                visits,
                ..Facts::default()
            },
        )
        .unwrap()
        .unwrap();
    let mut s = Snapshot::default();
    s.apply(&revision).unwrap();
    s
}
pub struct Mono;
impl exact_engine_api::Platform for Mono {
    fn measure(&self, text: &str, size: f32, width: f32) -> exact_scene::Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let runs = [TextRun::new(
            text,
            TextStyle {
                font_size: size,
                ..TextStyle::from_style(&Default::default())
            },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width: if width.is_finite() {
                AxisOffer::Definite(width)
            } else {
                AxisOffer::MaxContent
            },
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        exact_scene::Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}

impl exact_scene::text::StyledPlatform for Mono {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_scene::Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        exact_engine_api::Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

pub fn check_gates(
    k: &Kernel,
    visits: &[(u64, String)],
    nodes: &[exact_painted::Accessible],
) -> Result<(), String> {
    use exact_kernel::PropId;
    let top = visits.last().map(|v| v.0);
    for a in nodes {
        let mut at = k.node(a.node);
        let mut entry = None;
        while let Some(n) = at {
            if let Some(key) = n.props.str(PropId::NavigationKey) {
                entry = key.parse::<u64>().ok();
                break;
            }
            at = n.parent.and_then(|p| k.node(p));
        }
        let reachable = entry.is_none() || entry == top;
        let n = k.node(a.node).unwrap();
        let kind = exact_scene::kind_of(
            n.node_type,
            exact_kernel::ControlKind::of(n.node_type, n.props),
        )
        .unwrap();
        let input = reachable
            && n.props.bool(PropId::Disabled) != Some(true)
            && kind.flags() & (exact_scene::flag::PRESSABLE | exact_scene::flag::EDITABLE) != 0;
        if a.reachable != reachable || a.takes_input != input {
            return Err("covered entry is reachable".into());
        }
        check_gates(k, visits, &a.children)?;
    }
    Ok(())
}

// Different borders distinguish the padding edge from every border edge.
pub const BORDERED: &str = "component Bordered\n  view\n    scroll testId=\"bordered\" width=120 height=80 border-top-width=3 border-right-width=5 border-bottom-width=7 border-left-width=11 border-color=\"#000000\" border-style=\"solid\" border-left-style=\"solid\"\n      box width=200 height=140 flex-shrink=0\n";
