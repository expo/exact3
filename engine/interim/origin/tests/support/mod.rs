//! The hostless fixture: a Notes session on [`Collecting`] and a worker that performs its
//! collection work against an [`OriginInterim`] behind [`OriginPort`].
#![allow(dead_code)]

use exact_collection_api::{
    origin::{OriginInterim, Uncertain},
    Collection, Cut, Descriptor, Holding, Projection, Row,
};
use exact_collection_door::Write;
use exact_collection_door::*;
use exact_engine_api::*;
use exact_engine_interim::Links;
use exact_engine_origin::{Collecting, CollectionCapability, CollectionLinks, Origin};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::{TypeKind, Value};
use exact_runner::runner::{Draws, RecordedDraw};
use std::collections::{BTreeMap, VecDeque};

pub const APP: &str = "dev.exact.notes";
/// The Notes source of `contract/corpus/origin-collection.contract`.
pub const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  action save(n: Note)
    write notes.put(Note(id=n.id, title=draft))
  action remove(k: string)
    write notes.remove(k)
  view
    column
      input value=draft input=typeTitle aria-label="New or replacement title"
      button "Add note" press=add
      if failed(notes)
        text "Notes are unavailable." role="status"
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48
            text n.title
            button "Save edit" press=save(n) aria-label=`Replace title of ${n.title}`
            button "Remove" press=remove(n.id) aria-label=`Remove ${n.title}`
"#;
pub const VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 384.,
    font: 16.,
};

pub struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

/// Replace `from` once, failing when it is absent or repeated.
pub fn once(source: &str, from: &str, to: &str) -> String {
    assert_eq!(source.matches(from).count(), 1, "anchor {from:?}");
    source.replacen(from, to, 1)
}

/// Notes with test identities on its controls and rows, and optionally `write saved =`.
pub fn notes(named: bool) -> String {
    let mut source = once(
        NOTES,
        "aria-label=\"New or replacement title\"",
        "aria-label=\"New or replacement title\" testId=\"draft\"",
    );
    source = once(&source, "press=add\n", "press=add testId=\"add\"\n");
    source = once(
        &source,
        "row height=48\n",
        "row height=48 testId=`row-${n.id}`\n",
    );
    source = once(
        &source,
        "press=save(n)",
        "press=save(n) testId=`save-${n.title}`",
    );
    source = once(
        &source,
        "press=remove(n.id)",
        "press=remove(n.id) testId=`remove-${n.title}`",
    );
    if named {
        source = once(
            &source,
            "    write notes.put(",
            "    write saved = notes.put(",
        );
    }
    source
}

/// The descriptor version this slice's rows carry, as the slice states it.
pub const VERSION: u32 = 1;

/// The row shape a collection envelope declares, its fields as the descriptor states them
/// and its key's number, read from the lowered source, not from the engine.
pub fn declared(bytes: &[u8]) -> (u32, Vec<exact_collection_api::Field>, u32) {
    let opened = CollectionPlan::decode(bytes, Admission::Open).unwrap();
    let (plan, declaration) = (opened.plan(), opened.declaration());
    let shape = plan.type_(declaration.shape).fields;
    let key = exact_engine_origin::field_number(declaration.key.0 - shape.start);
    let fields = (shape.iter())
        .zip(0..)
        .map(|(id, place)| exact_collection_api::Field {
            number: exact_engine_origin::field_number(place),
            scalar: match plan.type_(plan.field(id).ty).kind {
                TypeKind::Number => exact_collection_api::Scalar::Number,
                TypeKind::Bool => exact_collection_api::Scalar::Boolean,
                _ => exact_collection_api::Scalar::Text,
            },
            nullable: false,
            apart: None,
        })
        .collect();
    // The shape's id is the digest of the collection's name, its key's name and each
    // field's name and kind, in order.
    let name = |id| plan.str(plan.field(id).name);
    let kind = |id| match plan.type_(plan.field(id).ty).kind {
        TypeKind::Number => "number",
        TypeKind::Bool => "bool",
        _ => "string",
    };
    let mut parts = vec![declaration.name.as_str(), name(declaration.key)];
    for id in plan.type_(declaration.shape).fields.iter() {
        parts.extend([name(id), kind(id)]);
    }
    (exact_collection_api::digest_id(parts).unwrap(), fields, key)
}

/// A row of `shape` whose fields are all text.
pub fn text_row(shape: u32, fields: &[&str]) -> Row {
    Row {
        shape,
        version: VERSION,
        fields: fields
            .iter()
            .map(|f| exact_collection_api::Value::Text((*f).into()))
            .collect(),
    }
}

/// Lower `source` for a target with the collection port.
pub fn envelope(source: &str) -> Vec<u8> {
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    match contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap() {
        contract_lower::LoweredPlan::Collection(_, bytes) => bytes,
        contract_lower::LoweredPlan::Ordinary(_) => panic!("a collection selects an envelope"),
    }
}

/// Draws that count up from `start`, so keys sort in issue order.
pub fn counting(start: u8) -> Draws {
    let mut next = start;
    Draws::Live(Box::new(move || {
        let mut bytes = [0u8; 16];
        bytes[0] = next;
        next = next.wrapping_add(1);
        bytes
    }))
}

/// A worker's misbehaviour, for a seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Worker {
    #[default]
    Faithful,
    /// Read every window twice.
    ReadsTwice,
    /// Read the whole collection instead of the limit.
    ReadsAll,
}

pub struct World {
    pub engine: Collecting,
    /// The row shape the source declares.
    pub shape: u32,
    pub port: OriginInterim<'static>,
    pub held: VecDeque<CollectionWork<CollectionCapability>>,
    pub worker: Worker,
    pub port_reads: usize,
    pub port_rows: usize,
    pub port_edits: usize,
}

impl World {
    pub fn new(source: &str, draws: Draws) -> Self {
        Self::with_rows(source, draws, 0)
    }

    /// A session whose origin already holds `rows` notes keyed `r00000…`.
    pub fn with_rows(source: &str, draws: Draws, rows: usize) -> Self {
        Self::from_envelope(&envelope(source), draws, rows)
    }

    /// A session over an envelope built by hand, whose origin holds `rows` notes.
    pub fn from_envelope(bytes: &[u8], draws: Draws, rows: usize) -> Self {
        let (shape, declared_fields, key) = declared(bytes);
        let version = VERSION;
        let fields: &'static [_] = Box::leak(declared_fields.into_boxed_slice());
        let order: &'static [_] = Box::leak(Box::new([Projection {
            field: key,
            descending: false,
        }]));
        let id = collection_id(APP, "notes").unwrap();
        let collections: &'static [_] = Box::leak(Box::new([Collection {
            id,
            holding: Holding::Windowed,
            shape,
            version,
            fields,
            primary: Box::leak(Box::new([key])),
            order,
            prefix_len: 0,
        }]));
        let catalog: &'static Descriptor<'static> = Box::leak(Box::new(Descriptor {
            sources: &[],
            collections,
        }));
        let mut world = Self::with_catalog(bytes, draws, catalog);
        world
            .seed((0..rows).map(|i| text_row(shape, &[&format!("r{i:08}"), &format!("note {i}")])));
        world
    }

    pub fn with_catalog(bytes: &[u8], draws: Draws, catalog: &'static Descriptor<'static>) -> Self {
        let origin = Origin {
            app_id: APP.into(),
            epoch: 3,
            draws,
        };
        let plan = CollectionPlan::decode(bytes, Admission::Open).unwrap();
        let collection = if plan.declaration().projected_order().is_some() {
            CollectionLinks::FLAT.with_projected_order()
        } else {
            CollectionLinks::FLAT
        };
        let engine = Collecting::new_selected(
            bytes,
            7,
            Box::new(Fixed),
            VIEWPORT,
            Links::ALL.into(),
            collection,
            origin,
        )
        .unwrap();
        let (shape, version) = engine.shape();
        assert_eq!((shape, version), (catalog.collections[0].shape, VERSION));
        Self {
            engine,
            shape,
            port: OriginInterim::admit_selected(catalog, APP, "notes", collection.interim_edit())
                .unwrap(),
            held: VecDeque::new(),
            worker: Worker::Faithful,
            port_reads: 0,
            port_rows: 0,
            port_edits: 0,
        }
    }

    pub fn seed(&mut self, rows: impl IntoIterator<Item = Row>) {
        let rows: Vec<_> = rows.into_iter().collect();
        if rows.is_empty() {
            return;
        }
        let mut head = self.port.open(APP, "notes").unwrap();
        let collection = collection_id(APP, "notes").unwrap();
        for (i, chunk) in rows.chunks(8).enumerate() {
            let delivery = self.port.edit(Edit {
                collection,
                op: OperationId {
                    epoch: 1,
                    counter: i as u64 + 1,
                },
                expected_head: head,
                writes: chunk.iter().cloned().map(Write::Put).collect(),
            });
            let EditDelivery::Answer(EditReply::Committed { head: next, .. }) = delivery else {
                panic!("seeding rows: {delivery:?}");
            };
            head = next;
        }
    }

    /// Open the session and present its first revision.
    pub fn open(&mut self) {
        self.engine.open("/").unwrap();
        self.present();
    }

    /// Take and acknowledge every published revision.
    pub fn present(&mut self) {
        while let Some(revision) = self.engine.take_revision().unwrap() {
            let h = revision.header;
            let shown = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(self.engine.acknowledge(shown), Verdict::Accepted);
        }
    }

    /// Take released work into the hold, in issue order.
    pub fn take(&mut self) -> usize {
        let work = self.engine.take_collection_work();
        let n = work.len();
        self.held.extend(work);
        n
    }

    /// What the port answers for `op`.
    pub fn perform(&mut self, op: &CollectionOp) -> CollectionReply {
        match op {
            CollectionOp::Open { app_id, name } => {
                CollectionReply::Opened(self.port.open(app_id, name))
            }
            CollectionOp::Edit(edit) => {
                self.port_edits += 1;
                CollectionReply::Edited(self.port.edit(edit.clone()))
            }
            CollectionOp::Read { from, limit } => {
                let limit = if self.worker == Worker::ReadsAll {
                    usize::MAX
                } else {
                    *limit
                };
                let times = if self.worker == Worker::ReadsTwice {
                    2
                } else {
                    1
                };
                let mut window = None;
                for _ in 0..times {
                    let read = self.port.read(from, false, limit);
                    self.port_reads += 1;
                    if let Ok(w) = &read {
                        self.port_rows += w.rows.len();
                    }
                    window = Some(read);
                }
                CollectionReply::Read(window.unwrap())
            }
            // The origin port holds no source's rows.
            CollectionOp::Replace { .. } => {
                CollectionReply::Replaced(Err(exact_collection_door::ReplaceRefusal::NotServed))
            }
            CollectionOp::CommitPage(_) => {
                CollectionReply::Paged(Box::new(Err(exact_collection_door::PageRefused::Replace(
                    exact_collection_door::ReplaceRefusal::NotServed,
                ))))
            }
        }
    }

    /// Perform and deliver the oldest held item.
    pub fn answer_one(&mut self) -> Verdict {
        let work = self.held.pop_front().expect("held work");
        let reply = self.perform(&work.op);
        let verdict = self.engine.deliver_collection(&work.capability, reply);
        self.present();
        verdict
    }

    /// Take, perform and deliver until no work is released.
    pub fn serve(&mut self) -> Vec<Verdict> {
        let mut verdicts = Vec::new();
        loop {
            self.take();
            if self.held.is_empty() {
                return verdicts;
            }
            verdicts.push(self.answer_one());
        }
    }

    pub fn arrange_uncertain(&mut self, outcome: Uncertain) {
        self.port.uncertain_next(outcome);
    }

    pub fn node(&mut self, id: &str) -> Option<Node> {
        match self.engine.sync(Question::Find { test_id: id.into() }) {
            Ok(Answered::Node(node)) => node,
            other => panic!("find {id}: {other:?}"),
        }
    }

    pub fn press(&mut self, id: &str) -> Verdict {
        let node = self.node(id).unwrap_or_else(|| panic!("no node {id}"));
        assert_eq!(self.engine.post(Event::Press { node }), Verdict::Queued);
        let verdict = self.engine.run();
        self.present();
        verdict
    }

    pub fn type_draft(&mut self, text: &str) {
        let node = self.node("draft").expect("draft field");
        let event = Event::Text {
            node,
            text: text.into(),
        };
        assert_eq!(self.engine.post(event), Verdict::Queued);
        assert_eq!(self.engine.run(), Verdict::Accepted);
        self.present();
    }

    /// A root slot's value, by name.
    pub fn slot(&self, name: &str) -> Value {
        let runner = self.engine.runner().expect("open");
        runner
            .slot(name)
            .unwrap_or_else(|| panic!("no slot {name}"))
            .clone()
    }

    /// The presented window, as (key, title) pairs.
    pub fn window(&self) -> Vec<(String, String)> {
        let Value::List(rows) = self.slot("notes") else {
            panic!("the window is a list");
        };
        rows.iter()
            .map(|row| {
                let Value::Record(fields) = row else {
                    panic!("a row")
                };
                (
                    fields[0].as_str().unwrap().to_owned(),
                    fields[1].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The titles the mounted rows show, top to bottom.
    pub fn shown_titles(&mut self) -> Vec<String> {
        let keys: Vec<String> = self.window().into_iter().map(|(k, _)| k).collect();
        let mut out = Vec::new();
        for key in keys {
            let Some(node) = self.node(&format!("row-{key}")) else {
                break;
            };
            let Ok(Answered::Texts(texts)) = self.engine.sync(Question::Text { node }) else {
                panic!("row text");
            };
            out.push(texts.first().cloned().unwrap_or_default());
        }
        out
    }

    pub fn draws(&self) -> Vec<RecordedDraw> {
        self.engine.draws()
    }
}

/// The independent presentation model: rows by key in ascending order.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Model {
    pub rows: BTreeMap<String, String>,
}

impl Model {
    pub fn window(&self, limit: usize) -> Vec<(String, String)> {
        self.rows
            .iter()
            .take(limit)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// The lowercase hexadecimal key a draw makes.
pub fn key(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_cut() -> Cut {
    Cut::Low
}
