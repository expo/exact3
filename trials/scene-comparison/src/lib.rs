//! Bounded experiment for LLP 1177.000 §5. The engine is identical in both builds.
//! ABI pointers belong to their session/publication until the matching release.
#![allow(clippy::missing_safety_doc)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{
    Answered, Engine, Event, Measurement, Metrics, Platform, Question, Reply, StyledPlatform,
    Verdict, DEFAULT_VIEWPORT,
};
use std::{
    ffi::{c_char, CStr},
    path::Path,
};
include!(concat!(env!("OUT_DIR"), "/records.rs"));

struct FixedPlatform;
impl Platform for FixedPlatform {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let natural = text.chars().count() as f32 * size * 0.5;
        let lines = if width > 0. {
            (natural / width).ceil().max(1.)
        } else {
            text.len().max(1) as f32
        };
        Metrics {
            width: natural.min(width),
            height: size * lines,
            baseline: size * 0.8,
        }
    }
}
impl StyledPlatform for FixedPlatform {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Facts {
    url: String,
    rows: Vec<(u32, String)>,
    field: u32,
    value: String,
    save: u32,
    focused: bool,
    marked: bool,
}

pub struct Session {
    engine: CoreEngine,
    facts: Facts,
    revision: u64,
    width: f32,
    height: f32,
    saved: String,
    focused: bool,
    marked: bool,
}

pub struct Publication {
    state: State,
    nodes: Vec<Node>,
    removed: Vec<u32>,
    retained: usize,
}

fn find(engine: &mut impl Engine, id: &str) -> u32 {
    match engine
        .sync(Question::Find { test_id: id.into() })
        .expect("find succeeds")
    {
        Answered::Node(node) => node.unwrap_or(0),
        _ => panic!("find must answer a node"),
    }
}
fn text(engine: &mut impl Engine, node: u32) -> String {
    match engine.sync(Question::Text { node }).expect("text succeeds") {
        Answered::Texts(texts) => texts.join(""),
        _ => panic!("text must answer texts"),
    }
}
impl Session {
    pub fn new(app: &Path, width: f32, height: f32) -> Self {
        let plan = contract::compile_path(app).expect("bundle the notes source and design");
        let mut engine = CoreEngine::new(
            &plan,
            1,
            HostInputs {
                viewport: DEFAULT_VIEWPORT,
                platform: Box::new(FixedPlatform),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .expect("start core engine for notes");
        engine.open("/").expect("notes has a list route");
        let mut me = Self {
            engine,
            facts: Facts {
                url: String::new(),
                rows: vec![],
                field: 0,
                value: String::new(),
                save: 0,
                focused: false,
                marked: false,
            },
            revision: 0,
            width,
            height,
            saved: String::new(),
            focused: false,
            marked: false,
        };
        me.settle();
        me
    }
    fn settle(&mut self) {
        for _ in 0..8 {
            let work = self.engine.take_work();
            if work.is_empty() {
                return;
            }
            for w in work {
                let data = if w.url.ends_with("/notes") {
                    serde_json::Value::Array(
                        (1..=40)
                            .map(|i| serde_json::json!({"id":i,"title":if i==1 && !self.saved.is_empty() {self.saved.clone()} else {format!("Note {i:02}")}}))
                            .collect(),
                    )
                } else {
                    let id: u32 = w.url.rsplit('/').next().unwrap().parse().expect("note id");
                    let title = if w.method == "PATCH" {
                        let body: serde_json::Value =
                            serde_json::from_slice(&w.body).expect("mutation JSON");
                        self.saved = body["title"].as_str().expect("title in mutation").into();
                        self.saved.clone()
                    } else {
                        format!("Note {id:02}")
                    };
                    serde_json::json!({"id":id,"title":title})
                };
                assert_eq!(
                    self.engine.deliver(
                        &w.capability,
                        Reply::Response {
                            status: 200,
                            headers: vec![],
                            body: serde_json::to_vec(&data).unwrap()
                        }
                    ),
                    Verdict::Accepted
                );
            }
        }
        panic!("fixture did not settle; inspect its refresh cycle");
    }
    fn read(&mut self) -> Facts {
        let rows = (1..=40)
            .map(|i| {
                let id = find(&mut self.engine, &format!("row-{i}"));
                assert_ne!(id, 0, "list fixture has forty rows");
                (id, text(&mut self.engine, id))
            })
            .collect();
        let field = find(&mut self.engine, "title");
        let value = if field == 0 {
            String::new()
        } else {
            text(&mut self.engine, field)
        };
        Facts {
            url: self.engine.url(),
            rows,
            field,
            value,
            save: find(&mut self.engine, "save"),
            focused: self.focused,
            marked: self.marked,
        }
    }
    pub fn event(
        &mut self,
        kind: u32,
        target: u32,
        value: &str,
        marked: bool,
    ) -> Option<Publication> {
        let event = match kind {
            EVENTS_ROW => Some(Event::Press { node: target }),
            EVENTS_TEXT => {
                self.marked = marked;
                Some(Event::Text {
                    node: target,
                    text: value.into(),
                })
            }
            EVENTS_BACK => {
                self.focused = false;
                self.marked = false;
                Some(Event::Back)
            }
            EVENTS_SAVE => Some(Event::Press { node: target }),
            EVENTS_FOCUS => {
                self.focused = true;
                None
            }
            EVENTS_BLUR => {
                self.focused = false;
                None
            }
            _ => panic!("unknown input; use the generated event constants"),
        };
        if let Some(event) = event {
            assert_eq!(self.engine.post(event), Verdict::Queued);
            assert_eq!(self.engine.run(), Verdict::Accepted);
            self.settle();
        }
        self.publish()
    }
    pub fn publish(&mut self) -> Option<Publication> {
        let next = self.read();
        if next == self.facts {
            return None;
        }
        let old = nodes(&self.facts, self.width, self.height);
        let all = nodes(&next, self.width, self.height);
        let removed = old
            .iter()
            .filter(|n| !all.iter().any(|a| a.id == n.id))
            .map(|n| n.id)
            .collect();
        #[cfg(feature = "scene")]
        let changed = all;
        #[cfg(not(feature = "scene"))]
        let changed: Vec<_> = all.into_iter().filter(|n| !old.contains(n)).collect();
        let base = self.revision;
        self.revision += 1;
        let state = State {
            revision: self.revision,
            base,
            depth: if next.field == 0 { 1 } else { 2 },
            focused: next.focused as u32,
            marked: next.marked as u32,
            url: format!("{}\0", next.url),
        };
        let facts_bytes = string_bytes(&next.url)
            + string_bytes(&next.value)
            + allocation(
                next.rows.as_ptr().cast(),
                next.rows.capacity() * std::mem::size_of::<(u32, String)>(),
            )
            + next.rows.iter().map(|r| string_bytes(&r.1)).sum::<usize>();
        self.facts = next;
        let retained = std::mem::size_of::<Facts>() + facts_bytes;
        Some(Publication {
            state,
            nodes: changed,
            removed,
            retained,
        })
    }
}

fn nodes(f: &Facts, width: f32, height: f32) -> Vec<Node> {
    if f.url.is_empty() {
        return vec![];
    }
    let mut out = vec![Node {
        id: 1,
        kind: KINDS_LIST,
        role: ROLES_LIST,
        name: "Notes\0".into(),
        width,
        height,
        ..Default::default()
    }];
    for (order, (target, name)) in f.rows.iter().enumerate() {
        out.push(Node {
            id: 100 + order as u32,
            parent: 1,
            order: order as u32,
            kind: KINDS_ROW,
            role: ROLES_BUTTON,
            target: *target,
            focusable: 1,
            y: order as f32 * 52.,
            width,
            height: 52.,
            name: format!("{name}\0"),
            ..Default::default()
        });
    }
    if f.field != 0 {
        out.push(Node {
            id: 2,
            kind: KINDS_FIELD,
            role: ROLES_TEXTFIELD,
            target: f.field,
            focusable: 1,
            x: 20.,
            y: 24.,
            width: width - 40.,
            height: 48.,
            name: "Title\0".into(),
            value: format!("{}\0", f.value),
            ..Default::default()
        });
        out.push(Node {
            id: 3,
            kind: KINDS_SAVE,
            role: ROLES_BUTTON,
            target: f.save,
            focusable: 1,
            x: 20.,
            y: 88.,
            width: width - 40.,
            height: 48.,
            name: "Save\0".into(),
            ..Default::default()
        });
    }
    // Empty strings must also be safe C strings.
    for n in &mut out {
        if n.value.is_empty() {
            n.value.push('\0');
        }
    }
    out
}

#[no_mangle]
pub unsafe extern "C" fn sc_create(path: *const c_char, width: f32, height: f32) -> *mut Session {
    Box::into_raw(Box::new(Session::new(
        Path::new(CStr::from_ptr(path).to_str().unwrap()),
        width,
        height,
    )))
}
#[no_mangle]
pub unsafe extern "C" fn sc_event(
    p: *mut Session,
    kind: u32,
    target: u32,
    value: *const c_char,
    marked: u32,
) -> *mut Publication {
    let value = if value.is_null() {
        ""
    } else {
        CStr::from_ptr(value).to_str().expect("UTF-8 input")
    };
    (*p).event(kind, target, value, marked != 0)
        .map_or(std::ptr::null_mut(), |p| Box::into_raw(Box::new(p)))
}
#[no_mangle]
pub unsafe extern "C" fn sc_initial(p: *mut Session) -> *mut Publication {
    Box::into_raw(Box::new((*p).publish().expect("initial revision")))
}
#[no_mangle]
pub unsafe extern "C" fn sc_free(p: *mut Session) {
    drop(Box::from_raw(p));
}
#[no_mangle]
pub unsafe extern "C" fn sc_release(p: *mut Publication) {
    drop(Box::from_raw(p));
}
#[no_mangle]
pub unsafe extern "C" fn sc_count(p: *const Publication) -> usize {
    (*p).nodes.len()
}
#[no_mangle]
pub unsafe extern "C" fn sc_removed_count(p: *const Publication) -> usize {
    (*p).removed.len()
}
#[no_mangle]
pub unsafe extern "C" fn sc_removed(p: *const Publication, i: usize) -> u32 {
    (&(*p).removed)[i]
}
#[no_mangle]
pub unsafe extern "C" fn sc_retained(p: *const Publication) -> usize {
    let p = &*p;
    p.retained
        + allocation(
            p as *const Publication as *const u8,
            std::mem::size_of::<Publication>(),
        )
        + allocation(
            p.nodes.as_ptr().cast(),
            p.nodes.capacity() * std::mem::size_of::<Node>(),
        )
        + allocation(p.removed.as_ptr().cast(), p.removed.capacity() * 4)
        + string_bytes(&p.state.url)
        + p.nodes
            .iter()
            .map(|n| string_bytes(&n.name) + string_bytes(&n.value))
            .sum::<usize>()
}

#[no_mangle]
pub unsafe extern "C" fn sc_shared_bytes(p: *const Publication) -> usize {
    (*p).retained
}

#[cfg(test)]
mod tests;

// Allocation sizes use the same simulator allocator as Swift's projection ledger.
fn allocation(_ptr: *const u8, requested: usize) -> usize {
    if requested == 0 {
        return 0;
    }
    #[cfg(target_vendor = "apple")]
    {
        unsafe extern "C" {
            fn malloc_size(ptr: *const std::ffi::c_void) -> usize;
        }
        unsafe { malloc_size(_ptr.cast()) }
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        requested
    }
}
fn string_bytes(s: &String) -> usize {
    allocation(s.as_ptr(), s.capacity())
}
