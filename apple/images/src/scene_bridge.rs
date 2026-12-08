//! CoreEngine-backed companion image/vector scene publisher for Apple image archives.
use exact_apple_session::CoreEngine;
use exact_engine_api::*;
use exact_image_api::ImageSize;
use exact_scene as scene;
use std::collections::BTreeMap;

/// Thin wrapper around `exact_scene_images::Producer` exposing `snapshot()`.
pub struct ImageProducer {
    inner: scene::Producer,
    generation: u32,
    taken: bool,
}

impl ImageProducer {
    pub fn new(session: u64) -> Result<Self, String> {
        Ok(Self {
            inner: scene::Producer::new(session, 1)?,
            generation: 1,
            taken: false,
        })
    }

    pub fn snapshot(&self) -> &scene::Snapshot {
        self.inner.snapshot()
    }
}

/// Companion image/vector publisher synchronized with [`CoreEngine`].
pub struct CoreImageScene {
    pub producer: ImageProducer,
    inner_flight: Option<Acknowledgement>,
    inner_shown: Option<(u64, u64)>,
    applied_sizes: BTreeMap<u32, (f32, f32)>,
    with_access: bool,
}

impl CoreImageScene {
    pub fn new(session: u64) -> Result<Self, String> {
        Ok(Self {
            producer: ImageProducer::new(session)?,
            inner_flight: None,
            inner_shown: None,
            applied_sizes: BTreeMap::new(),
            with_access: false,
        })
    }

    #[cfg(test)]
    pub fn applied_size(&self, node: u32) -> Option<(f32, f32)> {
        self.applied_sizes.get(&node).copied()
    }

    fn session(&self) -> u64 {
        self.producer.inner.session()
    }

    fn inner_revision(&self, outer: u64) -> Option<u64> {
        self.inner_shown
            .filter(|&(shown_outer, _)| shown_outer == outer)
            .map(|(_, inner)| inner)
            .or_else(|| {
                self.inner_flight
                    .filter(|_| self.producer.snapshot().header.revision == outer)
                    .map(|ack| ack.revision)
            })
    }

    pub fn take(&mut self, engine: &mut CoreEngine) -> Result<Option<scene::Revision>, String> {
        self.take_with_access(engine, None)
    }

    pub fn project_live(&self, engine: &CoreEngine) -> Result<Option<scene::Tables>, String> {
        let Some(core_tables) = engine.project_tables()? else {
            return Ok(None);
        };
        let (images, vectors) = engine.image_and_vector_rows()?;
        convert_tables(core_tables, &images, &vectors, true).map(Some)
    }

    pub fn take_with_access(
        &mut self,
        engine: &mut CoreEngine,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String> {
        if self.producer.taken {
            return Ok(None);
        }
        let inner = engine.take_revision()?;
        let force_project = inner.is_some() || self.producer.snapshot().header.revision == 0;
        if !force_project {
            return Ok(None);
        }
        if let Some(inner_rev) = &inner {
            let h = inner_rev.header;
            if self.producer.snapshot().header.revision == 0
                && self.producer.generation != h.generation
            {
                self.producer.inner = scene::Producer::new(h.session, h.generation)?;
                self.producer.generation = h.generation;
            }
        }
        let Some(core_tables) = engine.project_tables()? else {
            return Ok(None);
        };
        let (images, vectors) = engine.image_and_vector_rows()?;
        self.with_access = access.is_some();
        let tables = convert_tables(core_tables, &images, &vectors, access.is_some())?;
        let Some(rev) = self.producer.inner.walked(tables)? else {
            if let Some(inner_rev) = inner {
                let h = inner_rev.header;
                let ack = Acknowledgement::new(h.session, h.revision, h.generation);
                let _ = engine.acknowledge(ack);
                self.inner_shown = Some((self.producer.snapshot().header.revision, h.revision));
            }
            return Ok(None);
        };
        if let Some(inner_rev) = inner {
            let h = inner_rev.header;
            self.inner_flight = Some(Acknowledgement::new(h.session, h.revision, h.generation));
        }
        self.producer.taken = true;
        Ok(Some(rev))
    }

    #[cfg(feature = "reports")]
    pub fn take_paired_with_access(
        &mut self,
        engine: &mut CoreEngine,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String> {
        self.take_with_access(engine, access)
    }

    fn check_flight(&self, a: Acknowledgement) -> Result<(), Verdict> {
        if a.session != self.session() {
            return Err(Verdict::WrongSession);
        }
        if !self.producer.taken || a.revision != self.producer.snapshot().header.revision {
            return Err(Verdict::OutOfOrder);
        }
        if let Some(inner) = self.inner_flight {
            if a.generation != inner.generation {
                return Err(Verdict::OutOfOrder);
            }
        } else if a.generation != self.producer.snapshot().header.generation {
            return Err(Verdict::OutOfOrder);
        }
        Ok(())
    }

    pub fn acknowledge(&mut self, engine: &mut CoreEngine, a: Acknowledgement) -> Verdict {
        if let Err(v) = self.check_flight(a) {
            return v;
        }
        let scene_ack = scene::Acknowledgement::new(a.session, a.revision, a.generation);
        if self.producer.inner.acknowledge(&scene_ack).is_err() {
            return Verdict::OutOfOrder;
        }
        if let Some(inner) = self.inner_flight.take() {
            let v = engine.acknowledge(inner);
            if v != Verdict::Accepted {
                self.inner_flight = Some(inner);
                return v;
            }
            self.inner_shown = Some((a.revision, inner.revision));
        }
        self.producer.taken = false;
        Verdict::Accepted
    }

    #[cfg(exact_native)]
    pub fn acknowledge_dialogs(
        &mut self,
        engine: &mut CoreEngine,
        a: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        self.check_flight(a)?;
        let scene_ack = scene::Acknowledgement::new(a.session, a.revision, a.generation);
        if self.producer.inner.acknowledge(&scene_ack).is_err() {
            return Err(Verdict::OutOfOrder);
        }
        let commands = if let Some(inner) = self.inner_flight.take() {
            match engine.acknowledge_dialogs(inner) {
                Ok(commands) => {
                    self.inner_shown = Some((a.revision, inner.revision));
                    commands
                }
                Err(v) => {
                    self.inner_flight = Some(inner);
                    return Err(v);
                }
            }
        } else {
            Vec::new()
        };
        self.producer.taken = false;
        Ok(commands)
    }

    #[cfg(exact_native)]
    pub fn set_presented_dialogs(&mut self, engine: &mut CoreEngine, open: &[Node]) {
        engine.set_presented_dialogs(open);
    }

    pub fn refuse(&mut self, engine: &mut CoreEngine, a: Acknowledgement) -> Verdict {
        if let Err(v) = self.check_flight(a) {
            return v;
        }
        if let Some(inner) = self.inner_flight.take() {
            let v = engine.refuse(inner);
            if v != Verdict::Accepted {
                self.inner_flight = Some(inner);
                return v;
            }
        }
        self.producer.inner.refused();
        self.producer.taken = false;
        Verdict::Accepted
    }

    pub fn sizes<const SEED: u8>(
        &mut self,
        engine: &mut CoreEngine,
        sizes: &[ImageSize],
    ) -> Verdict {
        if sizes.is_empty() {
            return Verdict::Idle;
        }
        let header = self.producer.snapshot().header;
        if sizes.iter().any(|s| s.session != header.session) {
            return Verdict::WrongSession;
        }
        let verdict =
            engine.image_sizes_for_scene(header.session, header.revision, header.generation, sizes);
        if verdict == Verdict::Accepted {
            for size in sizes {
                if size.source.is_empty() {
                    self.applied_sizes.remove(&size.node);
                } else {
                    self.applied_sizes
                        .insert(size.node, (size.width, size.height));
                }
            }
        }
        verdict
    }

    pub fn dispatch_shown(
        &self,
        engine: &mut CoreEngine,
        shown: ShownIdentity,
        target: exact_core_scene::Target,
        mut event: Event,
        #[cfg(exact_native)] secure: bool,
    ) -> Verdict {
        if shown.construction.session != self.session() {
            return Verdict::WrongSession;
        }
        let held = scene::Target::new(target.revision, target.node, target.generation);
        let live_ok = self.producer.snapshot().resolve(&held).is_ok()
            && engine.node_generation(target.node) == Some(target.generation);
        #[cfg(exact_native)]
        let use_shown = secure
            || matches!(
                event,
                Event::Native { .. } | Event::Submit { .. } | Event::Observed { .. }
            );
        #[cfg(not(exact_native))]
        let use_shown = matches!(event, Event::Observed { .. });
        if !use_shown {
            if engine.posted_len() != 0 {
                return Verdict::OutOfOrder;
            }
            if !live_ok {
                return Verdict::Dropped;
            }
            let posted = engine.post(event);
            if posted != Verdict::Queued {
                return posted;
            }
            return engine.run();
        }
        let Some(inner_rev) = self.inner_revision(target.revision) else {
            return Verdict::Dropped;
        };
        match &mut event {
            #[cfg(exact_native)]
            Event::Native {
                target: inner_target,
                ..
            } => {
                inner_target.revision = inner_rev;
            }
            #[cfg(exact_native)]
            Event::Submit {
                target: inner_target,
            } => {
                inner_target.revision = inner_rev;
            }
            _ => {}
        }
        #[cfg(exact_native)]
        let input: ShownInput = match event {
            Event::Text { node, text } => ShownInput::text(node, text, secure),
            Event::Native {
                target: inner_target,
                kind: exact_core_scene::NativeEvent::Key,
                value,
                ..
            } => ShownInput::key(inner_target, value, secure),
            other => ShownInput::from(other),
        };
        #[cfg(not(exact_native))]
        let input = ShownInput::from(event);
        let posted = engine.post_shown(shown, inner_rev, target.generation, input);
        if posted != Verdict::Queued {
            return posted;
        }
        engine.run()
    }

    #[cfg(any(feature = "reports", test))]
    pub fn scroll_target<const ALLOW_OLD: bool>(
        &self,
        engine: &CoreEngine,
        t: exact_core_scene::Target,
    ) -> Result<bool, String> {
        let shown = self.producer.snapshot();
        if !(t.revision == shown.header.revision
            || ALLOW_OLD && t.revision != 0 && t.revision < shown.header.revision)
            || shown.inert(t.node)
            || !shown.item(t.node).is_some_and(|item| {
                item.node.generation == t.generation && item.node.flags & scene::flag::SCROLLS != 0
            })
        {
            return Ok(false);
        }
        let Some(core_tables) = engine.project_tables()? else {
            return Ok(false);
        };
        if ALLOW_OLD {
            return Ok(true);
        }
        let (images, vectors) = engine.image_and_vector_rows()?;
        let live = convert_tables(core_tables, &images, &vectors, self.with_access)?;
        Ok(live == shown.tables())
    }
}

impl exact_apple_session::LifecyclePublisher<CoreEngine> for CoreImageScene {
    type Publication = scene::Revision;
    const SCOPED_INPUT: bool = false;

    fn run(&mut self, engine: &mut CoreEngine) -> Verdict {
        engine.run()
    }

    fn take(&mut self, engine: &mut CoreEngine) -> Result<Option<Self::Publication>, String> {
        self.take_with_access(engine, None)
    }

    fn acknowledge(&mut self, engine: &mut CoreEngine, shown: Acknowledgement) -> Verdict {
        CoreImageScene::acknowledge(self, engine, shown)
    }

    fn refuse(&mut self, engine: &mut CoreEngine, shown: Acknowledgement) -> Verdict {
        CoreImageScene::refuse(self, engine, shown)
    }
}

fn map_kind(kind: u32) -> u32 {
    exact_core_scene::Kind::of(kind)
        .and_then(|k| scene::Kind::named(k.name()))
        .map_or(kind, |k| k as u32)
}

fn map_role(role: u32) -> u32 {
    exact_core_scene::Role::of(role)
        .and_then(|r| scene::Role::named(r.name()))
        .map_or(role, |r| r as u32)
}

fn convert_tables(
    core: exact_core_scene::Tables,
    images: &[exact_apple_session::ImageNodeRow],
    vectors: &[exact_apple_session::VectorNodeRow],
    accessible: bool,
) -> Result<scene::Tables, String> {
    let mut base = serde_json::to_value(scene::Sides::default()).map_err(|e| e.to_string())?;
    let src = serde_json::to_value(&core.sides).map_err(|e| e.to_string())?;
    if let (Some(dst_map), Some(src_map)) = (base.as_object_mut(), src.as_object()) {
        for (k, v) in src_map {
            if dst_map.contains_key(k) {
                dst_map.insert(k.clone(), v.clone());
            }
        }
    }
    let mut sides: scene::Sides = serde_json::from_value(base).map_err(|e| e.to_string())?;
    for (authored, _) in sides.roles.values_mut() {
        authored.role = map_role(authored.role);
        if !accessible {
            authored.state = 0;
            authored.value = 0;
        }
    }
    let image_nodes: BTreeMap<u32, &exact_apple_session::ImageNodeRow> =
        images.iter().map(|row| (row.node, row)).collect();
    let mut items = Vec::with_capacity(core.items.len());
    for item in core.items {
        let mut node: scene::Node =
            serde_json::from_value(serde_json::to_value(item.node).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if image_nodes.contains_key(&node.node) {
            node.kind = scene::Kind::Image as u32;
            node.flags |= scene::Kind::Image.flags();
        } else {
            node.kind = map_kind(node.kind);
        }
        items.push(scene::Item {
            node,
            children: item.children,
        });
    }
    for row in images {
        sides.images.insert(
            u64::from(row.node),
            (
                scene::ImageSource::new(row.node, row.kind),
                row.source.clone(),
            ),
        );
        if row.fit != 0 || row.tint.is_some() {
            let (has_tint, light, dark) = match row.tint {
                Some([l, d]) => (1, l, d),
                None => (0, 0, 0),
            };
            sides.imagery.insert(
                u64::from(row.node),
                (
                    scene::ImageStyle::new(row.node, row.fit, has_tint, light, dark),
                    String::new(),
                ),
            );
        }
    }
    #[cfg(exact_vectors)]
    for row in vectors {
        sides.vectors.insert(
            u64::from(row.node),
            (
                scene::VectorPaint::new(
                    row.node,
                    row.site,
                    row.current.0,
                    row.current.1,
                    row.current.2,
                    row.fill.0,
                    row.fill.1,
                    row.fill.2,
                    row.stroke.0,
                    row.stroke.1,
                    row.stroke.2,
                ),
                String::new(),
            ),
        );
    }
    #[cfg(not(exact_vectors))]
    let _ = vectors;
    Ok(scene::Tables {
        roots: core.roots,
        items,
        sides,
    })
}
