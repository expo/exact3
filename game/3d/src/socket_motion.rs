//! An optional attachment extension over the shared animation evaluator.
use super::*;
use crate::producer::models::Motion;
use crate::AtJoint;
use exact_game_core::math::{Lerp, Vec3};

type Key = (Option<ViewId>, Owner);
#[derive(Clone)]
struct Host {
    key: Key,
    before: Pose,
    now: Pose,
    tick: Tick,
    revision: u64,
    children: Vec<Key>,
    model: Option<u64>,
}
struct Socket {
    key: Key,
    look: AtJoint,
    stand_blended: bool,
    node: Option<Result<u32, &'static str>>,
    sampled: Option<(u64, u32, u64, u32)>,
    matrix: Option<Matrix>,
    error: Option<&'static str>,
}
struct SocketView {
    id: ViewId,
    dirty: Vec<Key>,
    reset: Vec<u32>,
}

// Instantiation stays at the opting-in call, keeping helpers out of rigid deliveries.
pub(super) struct Sockets<const ENABLED: bool> {
    palettes: Rc<RefCell<Palettes>>,
    hosts: Vec<Host>,
    rows: Vec<Socket>,
    pending: Vec<Key>,
    moving: Vec<Key>,
    playing: Vec<Key>,
    fresh_hosts: Vec<Key>,
    views: Vec<SocketView>,
    geometry: Vec<(u64, Vec<u8>)>,
    blended: Vec<u64>,
    pipelines: Vec<(PipelineId, PipelineId)>,
}
fn insert<T: Ord>(rows: &mut Vec<T>, value: T) {
    if let Err(at) = rows.binary_search(&value) {
        rows.insert(at, value);
    }
}
fn host_key(look: &AtJoint) -> Key {
    (look.scope, Owner::Entity(look.host))
}
impl<const ENABLED: bool> Sockets<ENABLED> {
    pub(super) fn new(palettes: Rc<RefCell<Palettes>>) -> Self {
        Self {
            palettes,
            hosts: vec![],
            rows: vec![],
            pending: vec![],
            moving: vec![],
            playing: vec![],
            fresh_hosts: vec![],
            views: vec![],
            geometry: vec![],
            blended: vec![],
            pipelines: vec![],
        }
    }
    fn find(&self, key: &Key) -> Result<usize, usize> {
        self.rows.binary_search_by(|s| s.key.cmp(key))
    }
    fn host(&mut self, key: Key) -> usize {
        match self.hosts.binary_search_by(|h| h.key.cmp(&key)) {
            Ok(at) => at,
            Err(at) => {
                self.hosts.insert(
                    at,
                    Host {
                        key,
                        before: Pose::IDENTITY,
                        now: Pose::IDENTITY,
                        tick: Tick(0),
                        revision: 0,
                        children: vec![],
                        model: None,
                    },
                );
                at
            }
        }
    }
    fn dirty(&mut self, key: &Key) {
        for view in &mut self.views {
            if key.0.is_none_or(|id| id == view.id) {
                insert(&mut view.dirty, key.clone());
            }
        }
    }
    fn retire(&mut self, key: &Key) {
        if let Ok(at) = self.hosts.binary_search_by(|h| h.key.cmp(key)) {
            if self.hosts[at].children.is_empty() {
                self.hosts.remove(at);
                self.playing.retain(|k| k != key);
                self.fresh_hosts.retain(|k| k != key);
                if let Ok(at) = self.moving.binary_search(key) {
                    self.moving.remove(at);
                }
            }
        }
    }
    fn invalidate(&mut self, key: &Key) {
        if let Ok(at) = self.hosts.binary_search_by(|h| h.key.cmp(key)) {
            for key in self.hosts[at].children.clone() {
                if let Ok(i) = self.find(&key) {
                    self.rows[i].node = None;
                    self.rows[i].sampled = None;
                    insert(&mut self.pending, key);
                }
            }
        }
    }
    fn queue_host(&mut self, key: &Key) {
        let Ok(h) = self.hosts.binary_search_by(|h| h.key.cmp(key)) else {
            return;
        };
        for child in &self.hosts[h].children {
            insert(&mut self.pending, child.clone());
        }
        let p = self.palettes.borrow();
        let active = p
            .find(key.0, &key.1)
            .is_some_and(|i| p.playing.binary_search(&i).is_ok());
        if active {
            insert(&mut self.playing, key.clone());
        } else {
            self.playing.retain(|k| k != key);
        }
    }
    fn pose_pair(&mut self, key: &Key, before: Pose, now: Pose, tick: Tick) {
        let Ok(h) = self.hosts.binary_search_by(|h| h.key.cmp(key)) else {
            return;
        };
        let h = &mut self.hosts[h];
        if (h.before, h.now) != (before, now) {
            h.revision = h.revision.wrapping_add(1);
            h.before = before;
            h.now = now;
            for child in &h.children {
                insert(&mut self.pending, child.clone());
            }
        }
        h.tick = tick;
        if before != now {
            insert(&mut self.moving, key.clone());
        }
    }
    fn pose(&mut self, key: Key, pose: Pose, tick: Tick, reset: bool) {
        let Ok(at) = self.hosts.binary_search_by(|h| h.key.cmp(&key)) else {
            return;
        };
        let h = &mut self.hosts[at];
        let pose = pose.admitted();
        if reset || h.revision == 0 || tick < h.tick {
            h.before = pose;
        } else if tick > h.tick {
            h.before = h.now;
        }
        if h.now != pose || reset || h.revision == 0 {
            h.revision = h.revision.wrapping_add(1);
            for key in &h.children {
                insert(&mut self.pending, key.clone());
            }
        }
        h.now = pose;
        h.tick = tick;
        if h.before != h.now {
            insert(&mut self.moving, key);
        }
    }
    fn evaluate(&mut self, key: &Key, time: (Tick, f32)) -> Option<Option<Matrix>> {
        let i = self.find(key).ok()?;
        #[cfg(debug_assertions)]
        {
            self.palettes.borrow_mut().work.socket_visited += 1;
        }
        let host = host_key(&self.rows[i].look);
        let finite = Matrix::of(self.rows[i].look.offset)
            .0
            .iter()
            .flatten()
            .all(|v| v.is_finite());
        let error = if !finite {
            Some("A-socket-offset")
        } else if host.0.is_some() && host.0 != key.0 {
            Some("A-socket-scope")
        } else if host == *key {
            Some("A-socket-cycle")
        } else if self.find(&host).is_ok() {
            Some("A-socket-chain")
        } else {
            None
        };
        let mut p = self.palettes.borrow_mut();
        let found = p.find(host.0, &host.1);
        let error = error.or_else(|| found.is_none().then_some("A-socket-host"));
        let error = error.or_else(|| {
            p.refused
                .contains_key(key)
                .then_some("A-socket-capacity-increase-instances")
        });
        let error = error.or_else(|| {
            p.find(key.0, &key.1).and_then(|slot| {
                let model = &p.models[p.instances[slot].as_ref().expect("socket instance").model];
                (self.blended.binary_search(&model.handle).is_ok()
                    || (!model.arrived && self.rows[i].stand_blended))
                    .then_some("A-socket-blended-use-opaque-or-cutout")
            })
        });
        let mut result = None;
        #[cfg(debug_assertions)]
        let mut resolved = false;
        let mut error = error;
        if let Some(n) = found.filter(|_| error.is_none()) {
            p.evaluate(n, time);
            let instance = p.instances[n].as_ref().expect("host instance");
            let model = &p.models[instance.model];
            if self.rows[i].node.is_none() {
                if let Some(record) = &model.record {
                    let record = record.view();
                    #[cfg(debug_assertions)]
                    {
                        resolved = true;
                    }
                    self.rows[i].node = Some(
                        (0..record.node_count())
                            .find(|&node| {
                                record
                                    .node(node)
                                    .is_some_and(|n| n.name == self.rows[i].look.name)
                            })
                            .ok_or("A-socket-name"),
                    );
                } else if model.arrived {
                    self.rows[i].node = Some(Err("A-socket-motion"));
                }
            }
            match self.rows[i].node {
                Some(Ok(node)) => {
                    let h = &self.hosts[self
                        .hosts
                        .binary_search_by(|h| h.key.cmp(&host))
                        .expect("retained host")];
                    let phase = if h.tick == time.0 { time.1 } else { 1.0 };
                    let sampled = (
                        instance.revision,
                        instance.sampled.map_or(0, |s| s.1),
                        h.revision,
                        if h.before == h.now {
                            0
                        } else {
                            phase.to_bits()
                        },
                    );
                    if self.rows[i].sampled == Some(sampled) {
                        return Some(self.rows[i].matrix);
                    }
                    let world = Matrix::of(crate::producer::drawn_pose(
                        h.before.lerp(h.now, phase),
                        h.before,
                        h.now,
                    ));
                    result = Some(
                        world
                            .times(instance.rows[node as usize])
                            .times(Matrix::of(self.rows[i].look.offset)),
                    );
                    self.rows[i].sampled = Some(sampled);
                }
                Some(Err(code)) => error = Some(code),
                None => {}
            }
        }
        #[cfg(debug_assertions)]
        {
            p.work.socket_resolved += u64::from(resolved);
            if result.is_some() {
                p.work.socket_composed += 1;
            }
        }
        drop(p);
        let s = &mut self.rows[i];
        let changed = s.matrix != result || s.error != error;
        s.matrix = result;
        s.error = error;
        if changed {
            self.dirty(key);
        }
        Some(result)
    }
}

#[path = "socket_draw.rs"]
mod drawing;

impl<const ENABLED: bool> Motion for Sockets<ENABLED> {
    fn sockets(&self) -> bool {
        true
    }
    fn admit(&self, a: &mut Arrival, digest: u64, bytes: Vec<u8>) -> Result<(), Missed> {
        self.palettes.borrow().admit(a, digest, bytes)
    }
    fn open(&mut self, handle: u64, bytes: Vec<u8>) -> Result<Vec<u8>, Refused> {
        let bytes = self.palettes.borrow_mut().open(handle, bytes)?;
        let record = exact_game_asset::model::ModelRecord::read(&bytes)?;
        let blended = (0..record.counts()[2]).any(|part| {
            let material = record.part(part).expect("checked part").material;
            record.material(material).expect("checked material").flags & 3 == 2
        });
        if blended {
            insert(&mut self.blended, handle);
        } else {
            self.blended.retain(|h| *h != handle);
        }
        {
            let p = self.palettes.borrow();
            for row in &self.rows {
                if p.find(row.key.0, &row.key.1).is_some_and(|i| {
                    p.models[p.instances[i].as_ref().expect("socket instance").model].handle
                        == handle
                }) {
                    insert(&mut self.pending, row.key.clone());
                }
            }
        }
        match self.geometry.binary_search_by_key(&handle, |s| s.0) {
            Ok(at) => self.geometry[at].1.clone_from(&bytes),
            Err(at) => self.geometry.insert(at, (handle, bytes.clone())),
        }
        let keys: Vec<_> = self
            .hosts
            .iter()
            .filter(|h| h.model == Some(handle))
            .map(|h| h.key.clone())
            .collect();
        for key in keys {
            self.invalidate(&key);
            self.queue_host(&key);
        }
        Ok(bytes)
    }
    fn material(&self, handle: u64, part: usize, bytes: &mut [u8]) {
        self.palettes.borrow().material(handle, part, bytes);
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.palettes.borrow_mut().register(r);
        r.look::<AtJoint>();
        r.frame_buffer(
            14,
            u64::from(self.palettes.borrow().capacity) * 64,
            exact_gpu_device::Stages::Vertex,
        );
    }
    fn pipeline(&mut self, r: &mut Registrar<'_>, p: Pipeline) -> PipelineId {
        let original = self.palettes.borrow_mut().pipeline(r, p.clone());
        let vertex = match p.vertex.as_ref() {
            "model_vertex" => "socket_vertex",
            "model_missing_vertex" => "socket_missing_vertex",
            "lit_vertex" => "socket_stand_vertex",
            _ => return original,
        };
        {
            let mut socket = p;
            socket.vertex = vertex.into();
            socket.fragment = Some(
                draw::fragment(
                    socket.fragment.as_deref().unwrap_or("lit_depth"),
                    socket.cull_back,
                )
                .into(),
            );
            socket.cull_back = false;
            self.pipelines.push((original, r.pipeline(socket)));
        }
        original
    }
    fn pick(&self, original: PipelineId, handle: u64) -> PipelineId {
        let animated = self.palettes.borrow().pick(original, handle);
        if animated != original {
            return animated;
        }
        self.pipelines
            .iter()
            .find(|p| p.0 == original)
            .map_or(original, |p| p.1)
    }
    #[cfg(not(exact_baked_shaders))]
    fn text(&self, text: &mut String) {
        self.palettes.borrow().text(text);
        drawing::text::<ENABLED>(text);
    }
    fn defer(
        &mut self,
        slot: u32,
        scope: Option<ViewId>,
        owner: &Owner,
        look: &crate::ModelLook,
        payload: exact_game_render_core::PayloadId,
    ) {
        self.palettes
            .borrow_mut()
            .defer(slot, scope, owner, look, payload);
    }
    fn retry(&mut self) -> Option<Waiting> {
        self.palettes.borrow_mut().retry()
    }
    fn row(&mut self, scope: Option<ViewId>, owner: &Owner, model: Option<u64>) -> Option<u32> {
        let key = (scope, owner.clone());
        let old = self.palettes.borrow().find(scope, owner);
        let slot = self.palettes.borrow_mut().row(scope, owner, model);
        for slot in old
            .map(|i| i as u32)
            .into_iter()
            .chain(slot)
            .filter(|_| old.map(|i| i as u32) != slot)
        {
            for view in &mut self.views {
                if scope.is_none_or(|id| id == view.id) {
                    insert(&mut view.reset, slot);
                }
            }
        }
        if let Ok(host) = self.hosts.binary_search_by(|h| h.key.cmp(&key)) {
            if self.hosts[host].model != model {
                self.hosts[host].model = model;
                self.invalidate(&key);
            }
        }
        self.queue_host(&key);
        if self.find(&key).is_ok() {
            insert(&mut self.pending, key.clone());
            self.dirty(&key);
        }
        slot
    }
    fn stand(&mut self, scope: Option<ViewId>, owner: &Owner, blended: bool) {
        let key = (scope, owner.clone());
        if let Ok(i) = self.find(&key) {
            if self.rows[i].stand_blended != blended {
                self.rows[i].stand_blended = blended;
                self.rows[i].sampled = None;
                insert(&mut self.pending, key);
            }
        }
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.palettes.borrow_mut().sync(c, out);
        let scope = out.view();
        for (owner, _) in c.of::<Animate>() {
            self.queue_host(&(scope, owner.clone()));
        }
        if !c.arrival() {
            for (owner, look) in c.of::<crate::ModelLook>() {
                if look.is_some() {
                    self.pose(
                        (scope, owner.clone()),
                        c.pose(owner),
                        c.tick(),
                        c.starts_over(),
                    );
                }
            }
            for (owner, pose) in c.changed_poses() {
                let reset =
                    c.starts_over() || matches!(owner, Owner::Entity(e) if c.breaks().contains(e));
                self.pose((scope, owner.clone()), *pose, c.tick(), reset);
            }
        }
        for (owner, look) in c.of::<AtJoint>() {
            let key = (scope, owner.clone());
            if let Ok(i) = self.find(&key) {
                let old = self.rows.remove(i);
                self.pending.retain(|k| k != &key);
                let h = self.host(host_key(&old.look));
                self.hosts[h].children.retain(|k| *k != key);
                self.retire(&host_key(&old.look));
            }
            if let Some(look) = look {
                let host = host_key(look);
                let fresh = self.hosts.binary_search_by(|h| h.key.cmp(&host)).is_err();
                let h = self.host(host.clone());
                insert(&mut self.hosts[h].children, key.clone());
                if fresh {
                    let p = self.palettes.borrow();
                    self.hosts[h].model = p.find(host.0, &host.1).map(|i| {
                        p.models[p.instances[i].as_ref().expect("host instance").model].handle
                    });
                    drop(p);
                    if !c.arrival() {
                        self.pose(host.clone(), c.pose(&host.1), c.tick(), true);
                    }
                    insert(&mut self.fresh_hosts, host.clone());
                }
                self.queue_host(&host);
                let i = self.find(&key).unwrap_err();
                self.rows.insert(
                    i,
                    Socket {
                        key: key.clone(),
                        look: look.clone(),
                        stand_blended: false,
                        node: None,
                        sampled: None,
                        matrix: None,
                        error: None,
                    },
                );
                insert(&mut self.pending, key.clone());
            } else if let Some(slot) = self.palettes.borrow().find(scope, owner) {
                for view in &mut self.views {
                    if scope.is_none_or(|id| id == view.id) {
                        insert(&mut view.reset, slot as u32);
                    }
                }
            }
            self.dirty(&key);
            self.invalidate(&key);
        }
        for (owner, look) in c.of::<crate::ModelLook>() {
            if look.is_none() {
                self.retire(&(scope, owner.clone()));
            }
        }
        for (owner, _) in c
            .of::<crate::ModelLook>()
            .map(|(o, _)| (o, ()))
            .chain(c.of::<AtJoint>().map(|(o, _)| (o, ())))
        {
            let attached = self.find(&(scope, owner.clone())).is_ok();
            for part in 1..=crate::producer::MODEL_PARTS {
                let Some(row) = out.record(owner, part) else {
                    break;
                };
                let words = [
                    row.words[0],
                    row.words[1] & !(1 << 29) | (u32::from(attached) << 29),
                ];
                if words != row.words {
                    out.set(
                        owner,
                        part,
                        exact_game_render_core::Draw::new(row.sort)
                            .payload(row.payload.expect("model payload"))
                            .words(words)
                            .ordered_by_pose(true),
                    );
                }
            }
        }
    }
    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>) {
        drawing::frame(self, at, out);
        #[cfg(debug_assertions)]
        {
            self.palettes.borrow_mut().socket_retained = [self.hosts.len(), self.moving.len()];
            self.palettes.borrow_mut().work.socket_pending = self.pending.len() as u64;
        }
    }
    fn until(&self, view: ViewId) -> Option<Tick> {
        self.palettes.borrow().until(view).or_else(|| {
            self.pending
                .iter()
                .any(|k| k.0.is_none_or(|id| id == view))
                .then_some(Tick(u64::MAX))
        })
    }
    fn light(
        &mut self,
        scope: Option<ViewId>,
        owner: &Owner,
        time: (Tick, f32),
    ) -> Option<Option<Matrix>> {
        self.evaluate(&(scope, owner.clone()), time)
    }
    fn lamps(
        &mut self,
        lamps: &mut crate::lamps::Lamps,
        hooks: &crate::lamps::Hooks,
        at: &FrameAt,
        out: &mut FrameData<'_>,
        splits: Option<crate::Shadows>,
    ) {
        (hooks.socket_frame.expect("socket lamp hooks"))(
            lamps,
            at,
            out,
            splits,
            &mut |scope, owner| self.light(scope, owner, (at.tick, at.phase)),
        );
    }
    fn forget(&mut self, view: ViewId) {
        self.palettes.borrow_mut().forget(view);
        self.views.retain(|v| v.id != view);
    }
    fn report(
        &mut self,
        handle: u64,
        part: usize,
        posed: &Posed<'_>,
        at: (Option<ViewId>, (Tick, f32)),
        view: &ViewMath,
    ) -> Option<Option<Placed>> {
        drawing::report(self, handle, part, posed, at, view)
    }
    fn refusals(&mut self, out: &mut Reported<'_>) {
        self.palettes
            .borrow()
            .report_refusals(out, |key| self.find(key).is_ok());
        let scope = out.view();
        let tick = out.frame_time().0;
        out.each(|posed| {
            let (before, now) = posed.pair();
            self.pose_pair(&(scope, posed.owner.clone()), before, now, tick);
            None
        });
        let keys: Vec<_> = self
            .rows
            .iter()
            .filter(|s| s.key.0 == out.view())
            .map(|s| s.key.clone())
            .collect();
        for key in keys {
            self.evaluate(&key, out.frame_time());
            let s = &self.rows[self.find(&key).expect("socket")];
            if let Some(code) = s.error {
                out.reject(&key.1, code);
            }
        }
    }
}
