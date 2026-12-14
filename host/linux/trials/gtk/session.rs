use exact_linux::{paint, Host, Painted, Rect};
use exact_scene::{flag, Kind, Text};
use futures_channel::mpsc::UnboundedSender;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub enum Input {
    Press(u32),
    Edit(u32, String, u64),
    Resize(u32, u32),
    Close,
}

pub struct Face {
    pub id: u32,
    pub rect: Rect,
    pub kind: Kind,
    pub enabled: bool,
    pub name: String,
    pub text: String,
    pub placeholder: Option<String>,
    pub secure: bool,
}

pub struct Page {
    pub pixels: Vec<u8>,
    pub size: (u32, u32),
    pub faces: Vec<Face>,
    pub edited: u64,
    pub shown: Sender<()>,
}

// A flat form puts its GTK leaves over the shared painter's boxes. Refuse other
// controls instead of showing something that looks live but cannot take input.
fn project(host: &Host) -> Result<(Painted, Vec<Face>), String> {
    let scene = host.snapshot();
    let mut faces = Vec::new();
    let mut unsupported = None;
    let painted = host.stage_with(|id, kind, rect| {
        let flags = scene.item(id).unwrap().node.flags;
        let meta = host.companion().nodes.get(&id);
        let text = match kind {
            Kind::Field => host.field_text(id).to_owned(),
            Kind::Button => paint::label(scene, id),
            Kind::Text => scene
                .row::<Text>(id)
                .map(|(_, text)| text.clone())
                .unwrap_or_default(),
            Kind::Box if flags & (flag::SCROLLS | flag::PRESSABLE | flag::EDITABLE) == 0 => {
                return false
            }
            _ => {
                unsupported = Some(kind);
                return false;
            }
        };
        if !rect.is_empty() {
            faces.push(Face {
                id,
                rect,
                kind,
                enabled: !scene.inert(id) && flags & flag::DISABLED == 0,
                name: scene.name(id).unwrap_or_default(),
                text,
                placeholder: meta.and_then(|m| m.placeholder.clone()),
                secure: meta.is_some_and(|m| m.secure),
            });
        }
        true
    });
    if let Some(kind) = unsupported {
        return Err(format!(
            "unsupported {kind:?}: use boxes, text, buttons and fields for this trial"
        ));
    }
    if !host.companion().open_modals.is_empty() {
        return Err("use a flat form without dialogs for this trial".into());
    }
    Ok((painted, faces))
}

// The CPU surface and its GTK copy are both four bytes per pixel.
fn size(w: u32, h: u32) -> Result<(u32, u32), String> {
    match w.checked_mul(h) {
        Some(1..=16_777_216) => Ok((w, h)),
        _ => Err("resize the trial to at most 16 megapixels".into()),
    }
}

pub fn drive(
    path: &Path,
    input: Receiver<Input>,
    pages: &UnboundedSender<Result<Page, String>>,
) -> Result<(), String> {
    let plan =
        contract::compile_path(path).map_err(|error| format!("{}: {error:?}", path.display()))?;
    let Ok(Input::Resize(w, h)) = input.recv() else {
        return Ok(());
    };
    let mut host = Host::boot(plan, "/", (), (), size(w, h)?)?;
    let start = Instant::now();
    let now = move || start.elapsed().as_secs_f64() * 1000.0;
    host.lend_clock(Box::new(now))?;
    let mut edited = 0;
    loop {
        if host.stale() {
            let (painted, faces) = project(&host)?;
            let (shown, receipt) = mpsc::channel();
            let page = Page {
                pixels: painted
                    .frame
                    .pixels
                    .iter()
                    .flat_map(|p| p.to_ne_bytes())
                    .collect(),
                size: host.size(),
                edited,
                faces,
                shown,
            };
            // Only the worker can wait. No second frame can overtake this one.
            if pages.unbounded_send(Ok(page)).is_err() || receipt.recv().is_err() {
                return Ok(());
            }
            host.present(painted)?;
            continue;
        }
        let next = match host.deadline() {
            None => input.recv().ok(),
            Some(at) => {
                match input.recv_timeout(Duration::from_secs_f64((at - now()).max(0.0) / 1000.0)) {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Disconnected) => None,
                    Err(RecvTimeoutError::Timeout) => {
                        host.wake(now())?;
                        continue;
                    }
                }
            }
        };
        let accepts = |id, kind| {
            host.presented()
                .is_some_and(|p| p.controls.iter().any(|c| c.node == id))
                && host.snapshot().item(id).is_some_and(|i| {
                    Kind::of(i.node.kind) == Some(kind) && i.node.flags & flag::DISABLED == 0
                })
        };
        match next {
            Some(Input::Press(id)) if accepts(id, Kind::Button) => host.press(id)?,
            Some(Input::Edit(id, value, serial)) if accepts(id, Kind::Field) => {
                edited = serial;
                host.enter(id, value)?;
            }
            Some(Input::Resize(w, h)) if host.size() != (w, h) => host.resize(size(w, h)?)?,
            None | Some(Input::Close) => return Ok(()),
            _ => {}
        }
    }
}
