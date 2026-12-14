//! Embedded Contract HUD WebGPU WASM entry for Vector Swarm:
//! exports [`VectorSwarmWeb`] running both the compute-culled `DrawIndexedIndirect`
//! drone overlay and `exact-gpu-painter` Slice 2 (GPU two-pass Gaussian blur +
//! EXGL v3 dual-atlas glyphs backed by browser Worker `OffscreenCanvas` 2D via
//! `exact_os_text`), accepting plain-text commands on `vector-swarm.say` and
//! publishing single-source Rust `hud_json`.
#![deny(unsafe_code)]

use exact_game_core::{
    data, Game, Identity, Input, Present, Publication, Read, Registration, Settings, ViewTick,
    World,
};
use exact_game_vector_swarm::{
    hud_json, producers, Args, OverlayTelemetry, SwarmOverlay, VectorSwarm, IDENTITY, SAY_TOPIC,
};
use exact_gpu_device::{Command, Format, PresentTarget};
use std::cell::Cell;
use std::rc::Rc;

/// Maximum UTF-8 byte length of [`HudJson`] across the Web bridge.
pub const HUD_JSON_MAX_BYTES: u32 = 4096;

/// Publication field name read by `exactSurface("world")` over the Web bridge.
pub const HUD_JSON_NAME: &str = "hud_json";

/// Plain UTF-8 JSON snapshot of Vector Swarm's Contract HUD with an explicit
/// schema capacity (`Shape::Str(Cap(4096))`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HudJson(pub String);

impl data::Data for HudJson {
    fn encode(&self, w: &mut data::Writer) {
        w.str(&self.0);
    }
    fn decode(r: &mut data::Reader) -> Result<Self, data::DecodeError> {
        r.str().map(|s| Self(s.to_owned()))
    }
    fn shape() -> data::Shape {
        data::Shape::Str(data::Cap(HUD_JSON_MAX_BYTES))
    }
    fn skip(r: &mut data::Reader) -> Result<(), data::DecodeError> {
        r.str().map(drop)
    }
}

/// Publication of the plain JSON record read by `exactSurface("world")`.
pub const HUD_JSON: Publication<HudJson> = Publication::named(HUD_JSON_NAME);

/// Web entry wrapper around [`VectorSwarm`] implementing [`exact_game_web::WebGame`].
pub struct VectorSwarmWeb;

impl Game for VectorSwarmWeb {
    type Args = Args;

    fn registration() -> Registration {
        VectorSwarm::registration()
    }

    fn setup(w: &mut World, args: &Args) {
        VectorSwarm::setup(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        VectorSwarm::tick(w, input, args);
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        VectorSwarm::present(read, out, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        VectorSwarm::view(read, view);
    }
}

impl exact_game_web::WebGame for VectorSwarmWeb {
    fn producers(renderer: &mut exact_game_web::Renderer) {
        producers(renderer);
    }

    fn identity() -> Identity {
        IDENTITY
    }
}

/// Session-owned overlay + telemetry state living beside [`exact_game_web::Session`]
/// inside [`SwarmSession`] (`#[repr(C)]`, `P12`: zero process-wide mutable state,
/// `0` bytes added to `exact_game_web::Session` for non-overlay games).
#[repr(C)]
pub struct SwarmSession {
    pub inner: exact_game_web::Session,
    pub overlay: Option<SwarmOverlay>,
    pub telemetry: Rc<Cell<OverlayTelemetry>>,
    pub generation: u32,
}

impl SwarmSession {
    pub fn new(generation: u32, identity: u64) -> Self {
        Self {
            inner: exact_game_web::Session::new(generation, identity),
            overlay: None,
            telemetry: Rc::new(Cell::new(OverlayTelemetry::default())),
            generation,
        }
    }

    pub fn ensure_overlay(&mut self) -> &mut SwarmOverlay {
        if self.overlay.is_none() {
            let caps = self.inner.shared().capabilities();
            let mut overlay = SwarmOverlay::new(caps, Rc::clone(&self.telemetry));
            #[cfg(target_arch = "wasm32")]
            overlay.set_host_os_text_bridge(
                "WebCanvas2D",
                std::sync::Arc::new(exact_game_os_text::wasm_ffi::WebOsTextBridge::new()),
            );
            overlay.init_wgsl(Format::Rgba8Unorm, self.generation);
            self.overlay = Some(overlay);
        }
        self.overlay.as_mut().expect("overlay initialized")
    }

    /// Encodes one Vector Swarm frame with the compute-culled drone pass + `exact-gpu-painter`
    /// Slice 2 overlay appended immediately before the trailing `Command::Present`.
    pub fn encode_frame(&mut self, id: u32, phase: f32) -> u32 {
        let _ = self.ensure_overlay();
        let overlay = self.overlay.as_mut().expect("overlay initialized");
        let gen_slot = &mut self.generation;
        self.inner.frame_with(id, phase, |session, frame| {
            let Some(present) = frame.commands.pop() else {
                return Ok(());
            };
            let Command::Present {
                target: PresentTarget::Surface { texture, .. },
            } = &present
            else {
                frame.commands.push(present);
                return Ok(());
            };
            let picture = *texture;
            let view_id = exact_game_core::ViewId(id);
            let pixels = session
                .view(view_id)
                .map(|v| v.size_pixels())
                .unwrap_or([320, 480]);
            let generation = picture.generation;
            if *gen_slot != generation {
                *gen_slot = generation;
                overlay.on_rebuild(generation);
            }
            if let Some(sim) = session.sim() {
                let _ = overlay.encode_frame(
                    sim,
                    picture,
                    pixels,
                    generation,
                    Format::Rgba8Unorm,
                    frame,
                );
            }
            frame.commands.push(present);
            // Keep the live animation loop awake even when only the GPU overlay animates.
            session.wake();
            Ok(())
        })
    }

    /// Runs one live clock turn while keeping the Vector Swarm animation clock awake.
    pub fn live(&mut self, now: f64) -> u32 {
        self.inner.shared().wake();
        let code = self.inner.live(now);
        if code == 0 && self.inner.output.len() == 9 {
            self.inner.output[0] = (self.inner.output[0] | 1) & !2;
        }
        code
    }

    /// Resets both the renderer and the overlay/painter handles on device recovery.
    pub fn rebuild(&mut self, generation: u32) -> u32 {
        let code = self.inner.rebuild(generation);
        if code == 0 {
            self.generation = generation;
            if let Some(overlay) = self.overlay.as_mut() {
                overlay.on_rebuild(generation);
            }
        }
        code
    }

    /// Decodes raw `EGRP` reply bytes from WebGPU `device.poll()` and forwards them to
    /// `SwarmOverlay::observe_replies` so `Painter`'s 2 flight slots retire on GPU completion.
    pub fn observe_replies(&mut self) -> u32 {
        if let Ok(replies) = exact_gpu_device::decode_replies(&self.inner.bytes) {
            if let Some(overlay) = self.overlay.as_mut() {
                overlay.observe_replies(&replies);
            }
        }
        0
    }
}

/// Session-owned Contract HUD bridge for Web (`embed.mjs`): emits `hud_json`
/// (`HudJson`) plus snapshot-end markers (`kind = 5`) on changes or history resets.
pub struct ContractTold {
    publications: Option<exact_game_session::PublicationReader>,
    telemetry: Rc<Cell<OverlayTelemetry>>,
    last_json: String,
    epoch: u64,
    omit_hud: bool,
}

impl ContractTold {
    pub fn new(s: &mut SwarmSession, publications: bool) -> Self {
        let _ = s.ensure_overlay();
        let telemetry = Rc::clone(&s.telemetry);
        Self {
            publications: publications.then(|| s.inner.shared().publications()),
            telemetry,
            last_json: String::new(),
            epoch: 0,
            omit_hud: false,
        }
    }

    pub fn omit(&mut self, s: &mut exact_game_web::Session) -> u32 {
        match data::decode::<String>(&s.bytes) {
            Ok(name) => {
                if name == HUD_JSON_NAME {
                    self.omit_hud = true;
                }
                0
            }
            Err(_) => 1,
        }
    }

    pub fn history(&mut self, s: &mut exact_game_web::Session) -> u64 {
        self.publications.as_mut().map_or(0, |reader| {
            s.shared()
                .publication_history(reader)
                .unwrap_or_else(|_| panic!("a live publication reader"))
        })
    }

    pub fn take(&mut self, s: &mut exact_game_web::Session) -> u32 {
        use exact_game_web::HostRecord;

        let epoch = self.history(s);
        let snapshot = epoch != std::mem::replace(&mut self.epoch, epoch);
        if snapshot {
            self.last_json.clear();
        }

        let mut rows = Vec::new();
        if self.publications.is_some() && !self.omit_hud {
            let tel = self.telemetry.get();
            let json = s.shared().read(|sim| {
                let next = hud_json(sim, tel);
                if snapshot || next != self.last_json {
                    self.last_json = next.clone();
                    Some(next)
                } else {
                    None
                }
            });
            match json {
                Ok(Some(text)) => {
                    let encoded = data::encode(&HudJson(text));
                    if encoded.len() <= HUD_JSON_MAX_BYTES as usize + 4 {
                        rows.push(HostRecord {
                            kind: 0,
                            name: HUD_JSON_NAME.into(),
                            payload: encoded,
                        });
                    } else {
                        let mut payload = vec![0u8];
                        payload.extend((encoded.len() as u32).to_le_bytes());
                        payload.extend(HUD_JSON_MAX_BYTES.to_le_bytes());
                        payload.extend(HUD_JSON_NAME.as_bytes());
                        rows.push(HostRecord {
                            kind: 4,
                            name: HUD_JSON_NAME.into(),
                            payload,
                        });
                    }
                }
                Ok(None) => {}
                Err(why) => return s.done(Err(why)),
            }
        }

        if snapshot {
            rows.push(HostRecord {
                kind: 5,
                name: String::new(),
                payload: Vec::new(),
            });
        }

        s.output = if rows.is_empty() {
            Vec::new()
        } else {
            data::encode(&rows)
        };
        0
    }
}

/// Topic string exported for schema generation.
pub const SAY: &str = SAY_TOPIC;

#[cfg(target_arch = "wasm32")]
mod page {
    use super::{ContractTold, SwarmSession, VectorSwarmWeb};

    exact_game_web::export!(VectorSwarmWeb, custom_hooks);

    /// Allocates one `#[repr(C)]` `SwarmSession` whose prefix field `inner` is `exact_game_web::Session`.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn session_new(generation: u32, identity: u64) -> *mut SwarmSession {
        if !exact_game_web::panic::claim() {
            return std::ptr::null_mut();
        }
        Box::into_raw(Box::new(SwarmSession::new(generation, identity)))
    }

    /// Releases a healthy `SwarmSession`; poisoned worlds are leaked.
    /// # Safety
    /// `s` was returned by `session_new` and is released at most once.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn session_free(s: *mut SwarmSession) {
        if !unsafe { &*s }.inner.panicked() {
            drop(unsafe { Box::from_raw(s) });
        }
    }

    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn live(s: &mut SwarmSession, now: f64) -> u32 {
        s.live(now)
    }

    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn frame(s: &mut SwarmSession, id: u32, phase: f32) -> u32 {
        s.encode_frame(id, phase)
    }

    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn rebuild(s: &mut SwarmSession, generation: u32) -> u32 {
        s.rebuild(generation)
    }

    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn replies(s: &mut SwarmSession) -> u32 {
        s.observe_replies()
    }

    #[no_mangle]
    #[allow(unsafe_code)]
    pub extern "C" fn bridge_new(s: &mut SwarmSession, publications: bool) -> *mut ContractTold {
        Box::into_raw(Box::new(ContractTold::new(s, publications)))
    }

    exact_game_web::calls! {
        bridge_omit(s, told: &mut ContractTold) -> u32 = told.omit(s);
        bridge_holding(s) -> u32 = exact_game_web::bridge_holding(s);
        bridge_history(s, told: &mut ContractTold) -> u64 = told.history(s);
        bridge_take(s, told: &mut ContractTold) -> u32 = told.take(s);
    }
}
