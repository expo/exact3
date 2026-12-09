//! C ABI bridge for running the upstream `RNTester` sample app
//! natively on iOS (Swift UIKit host) with zero compilers/Contract linked (`--no-default-features --features ios-embed`).

use crate::compiler::CompiledReactApp;
use crate::engine::ReactEngine;
use crate::style::parse_hex_color;
use exact_engine_api::{Acknowledgement, Answered, Engine, Event, Question, Verdict, Viewport};
use exact_scene::{Font, Heading, Kind, Paint, Snapshot, Text, TextColour};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::time::Instant;

#[cfg(all(not(feature = "paper-app"), not(feature = "bsky-app")))]
const UPSTREAM_RN_TESTER_IBC: &[u8] = include_bytes!("../artifacts/upstream_rntester.ibc");
#[cfg(feature = "paper-app")]
const UPSTREAM_RN_TESTER_IBC: &[u8] = include_bytes!("../artifacts/rn_paper.ibc");
#[cfg(feature = "bsky-app")]
const UPSTREAM_RN_TESTER_IBC: &[u8] = include_bytes!("../artifacts/bsky.ibc");

/// Rich C-compatible drawing item handed to Swift UIKit `ExactSceneView`.
#[repr(C)]
pub struct CDrawItem {
    pub node: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub bg_rgba: u32,
    pub border_rgba: u32,
    pub border_width: f32,
    pub border_w_t: f32,
    pub border_w_r: f32,
    pub border_w_b: f32,
    pub border_w_l: f32,
    pub border_c_t: u32,
    pub border_c_r: u32,
    pub border_c_b: u32,
    pub border_c_l: u32,
    pub border_style: u32, // 0=solid, 1=dashed, 2=dotted
    pub border_radius: f32,
    pub text_rgba: u32,
    pub font_size: f32,
    pub font_weight: u32,
    pub italic: u32,
    pub font_family: u32,     // 0=system, 1=mono, 2=serif, 3=rounded
    pub text_decoration: u32, // 0=none, 1=underline, 2=line-through
    pub text_align: u32,      // 0=left, 1=center, 2=right
    pub number_of_lines: u32,
    pub opacity: f32,
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotate_deg: f32,
    pub shadow_rgba: u32,
    pub shadow_radius: f32,
    pub shadow_ox: f32,
    pub shadow_oy: f32,
    pub is_button: u32,
    pub is_field: u32,
    pub is_switch: u32,
    pub switch_on: u32,
    pub switch_thumb_rgba: u32,
    pub is_spinner: u32,
    pub spinner_rgba: u32,
    pub is_modal: u32,
    pub resize_mode: u32, // 0=cover, 1=contain, 2=stretch, 3=center
    pub tint_rgba: u32,
    pub has_clip: u32,
    pub clip_x: f32,
    pub clip_y: f32,
    pub clip_w: f32,
    pub clip_h: f32,
    pub text_ptr: *const c_char,
    pub image_ptr: *const c_char,
}

#[repr(C)]
pub struct CRect {
    pub found: u32,
    pub node: u32,
    pub is_field: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct IosSession {
    engine: ReactEngine,
    snapshot: Snapshot,
    draw_items: Vec<CDrawItem>,
    draw_strings: Vec<CString>,
    native_cmd_queue: VecDeque<String>,
    last_layouts: HashMap<u32, (i32, i32, i32, i32)>,
    scroll_y: f32,
    max_scroll_y: f32,
    boot_ms: f64,
    last_action_us: f64,
}

fn control_owner(s: &Snapshot, node: u32) -> Option<u32> {
    let mut at = s.parent(node);
    let mut owner = None;
    while let Some(parent) = at {
        if Kind::of(s.item(parent)?.node.kind)?.drawn_by_role() {
            owner = Some(parent);
        }
        at = s.parent(parent);
    }
    owner
}

fn face_text(s: &Snapshot, node: u32) -> String {
    let mut texts = Vec::new();
    let mut stack = vec![node];
    while let Some(id) = stack.pop() {
        if let Some((_, text)) = s.row::<Text>(id) {
            texts.push(text.as_str());
        }
        if let Some(item) = s.item(id) {
            stack.extend(item.children.iter().rev().copied());
        }
    }
    texts.join(" ")
}

fn is_dark_bg(rgba: u32) -> bool {
    let a = (rgba & 0xff) as f32 / 255.0;
    if a < 0.35 {
        return false;
    }
    let r = ((rgba >> 24) & 0xff) as f32;
    let g = ((rgba >> 16) & 0xff) as f32;
    let b = ((rgba >> 8) & 0xff) as f32;
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    luma < 155.0
}

impl IosSession {
    fn enclosing_scroll_frame(&self, node: u32) -> Option<(f32, f32, f32, f32)> {
        let s = &self.snapshot;
        let mut at = s.parent(node);
        while let Some(pid) = at {
            if self.engine.is_scroll(pid) {
                return s.window_frame(pid);
            }
            at = s.parent(pid);
        }
        None
    }

    fn is_inside_modal(&self, node: u32) -> bool {
        let mut at = Some(node);
        while let Some(cur) = at {
            if self
                .engine
                .node_meta(cur)
                .is_some_and(|m| m.is_modal == Some(true))
            {
                return true;
            }
            at = self.snapshot.parent(cur);
        }
        false
    }

    fn ancestor_visibility(&self, node: u32) -> (f32, f32, f32) {
        let mut opacity = 1.0_f32;
        let mut tx = 0.0_f32;
        let mut ty = 0.0_f32;
        let mut at = self.snapshot.parent(node);
        while let Some(cur) = at {
            if let Some(pf) = self.engine.node_paint(cur) {
                opacity *= pf.opacity;
                tx += pf.translate_x;
                ty += pf.translate_y;
            }
            at = self.snapshot.parent(cur);
        }
        (opacity, tx, ty)
    }

    fn sync_scene(&mut self) {
        self.apply_pending_revision();
        // Deliver real `onLayout` callbacks whenever layout rects change (1 pass max to prevent loops).
        let due = self.engine.layout_callbacks_due();
        let mut fired_any = false;
        for (id, x, y, w, h) in due {
            let key = (
                (x * 10.0) as i32,
                (y * 10.0) as i32,
                (w * 10.0) as i32,
                (h * 10.0) as i32,
            );
            if self.last_layouts.get(&id) != Some(&key) {
                self.last_layouts.insert(id, key);
                if self.engine.dispatch_layout(id, x, y, w, h) {
                    fired_any = true;
                }
            }
        }
        if fired_any {
            self.apply_pending_revision();
        }
        for cmd in self.engine.drain_native_cmds() {
            self.native_cmd_queue.push_back(cmd);
        }
        self.rebuild_draw_items();
    }

    fn apply_pending_revision(&mut self) {
        if let Ok(Some(rev)) = self.engine.take_revision() {
            if self.snapshot.apply(&rev).is_ok() {
                let ack = Acknowledgement {
                    session: rev.header.session,
                    generation: rev.header.generation,
                    revision: rev.header.revision,
                };
                let _ = self.engine.acknowledge(ack);
            }
        }
    }

    fn rebuild_draw_items(&mut self) {
        self.draw_items.clear();
        self.draw_strings.clear();
        let s = &self.snapshot;
        let mut max_overflow: f32 = 0.0;
        let mut normal_items: Vec<(i32, CDrawItem)> = Vec::new();
        let mut modal_items: Vec<CDrawItem> = Vec::new();

        for node in s.paint_order() {
            if control_owner(s, node).is_some() {
                continue;
            }
            let Some(item) = s.item(node) else { continue };
            let Some(kind) = Kind::of(item.node.kind) else {
                continue;
            };
            let Some((x, raw_y, w, h)) = s.window_frame(node) else {
                continue;
            };

            let in_modal = self.is_inside_modal(node);
            let scroll_clip = if in_modal {
                None
            } else {
                self.enclosing_scroll_frame(node)
            };

            let (y, has_clip, clip_x, clip_y, clip_w, clip_h) =
                if let Some((sx, sy, sw, sh)) = scroll_clip {
                    let bottom = raw_y + h;
                    let overflow = (bottom - (sy + sh) + 24.0).max(0.0);
                    if overflow > max_overflow {
                        max_overflow = overflow;
                    }
                    let shifted_y = raw_y - self.scroll_y;
                    if shifted_y + h < sy - 48.0 || shifted_y > sy + sh + 48.0 {
                        continue;
                    }
                    (shifted_y, 1u32, sx, sy, sw, sh)
                } else {
                    (raw_y, 0u32, 0.0, 0.0, 0.0, 0.0)
                };

            let meta = self.engine.node_meta(node);
            let pf = self.engine.node_paint(node).unwrap_or_default();
            let (anc_opacity, anc_tx, anc_ty) = self.ancestor_visibility(node);
            let eff_opacity = pf.opacity * anc_opacity;
            if eff_opacity <= 0.001 {
                continue;
            }
            let x = x + anc_tx;
            let y = y + anc_ty;

            let is_switch = u32::from(meta.is_some_and(|m| m.is_switch == Some(true)));
            let switch_on = u32::from(meta.is_some_and(|m| m.switch_on == Some(true)));
            let switch_thumb_rgba = meta
                .and_then(|m| m.thumb_color.as_deref())
                .and_then(parse_hex_color)
                .unwrap_or(0xffffffff);

            let is_spinner = u32::from(meta.is_some_and(|m| m.is_spinner == Some(true)));
            let spinner_rgba = meta
                .and_then(|m| m.spinner_color.as_deref())
                .and_then(parse_hex_color)
                .unwrap_or(0x8e8e93ff);

            let is_modal = u32::from(meta.is_some_and(|m| m.is_modal == Some(true)));
            let resize_mode = match meta.and_then(|m| m.resize_mode.as_deref()) {
                Some("contain") => 1,
                Some("stretch") => 2,
                Some("center") => 3,
                _ => 0,
            };
            let tint_rgba = meta
                .and_then(|m| m.tint_color.as_deref())
                .and_then(parse_hex_color)
                .unwrap_or(0);
            let number_of_lines = meta.and_then(|m| m.number_of_lines).unwrap_or(0);

            let is_field = u32::from(kind == Kind::Field);
            let is_button = u32::from(kind.drawn_by_role() && is_switch == 0 && is_field == 0);

            let mut is_placeholder = false;
            let text = if is_switch != 0 || is_spinner != 0 {
                None
            } else if is_field != 0 {
                self.engine.field_display_text(node).map(|(t, ph)| {
                    is_placeholder = ph;
                    t
                })
            } else if kind.drawn_by_role() {
                let t = face_text(s, node);
                (!t.is_empty()).then_some(t)
            } else {
                s.row::<Text>(node).map(|(_, t)| t.clone())
            };

            let (bg_rgba, border_rgba, border_width, border_radius) = match s.row::<Paint>(node) {
                Some((p, _)) => (p.background_light, p.top_light, p.top, p.top_left_x),
                None => (
                    pf.background.unwrap_or(0),
                    pf.border_color.unwrap_or(0),
                    pf.border_width,
                    pf.border_radius,
                ),
            };

            let child_text_color = if kind.drawn_by_role() {
                let mut stack: Vec<u32> = item.children.iter().rev().copied().collect();
                let mut found = None;
                while let Some(ch) = stack.pop() {
                    if let Some(c) = self
                        .engine
                        .node_paint(ch)
                        .and_then(|p| p.text_color)
                        .or_else(|| s.row::<TextColour>(ch).map(|(c, _)| c.light))
                    {
                        found = Some(c);
                        break;
                    }
                    if let Some(ci) = s.item(ch) {
                        stack.extend(ci.children.iter().rev().copied());
                    }
                }
                found
            } else {
                None
            };
            let parent_text_color = if pf.text_color.is_none() && kind == Kind::Text {
                let mut at = s.parent(node);
                let mut found = None;
                while let Some(p) = at {
                    if let Some(c) = self.engine.node_paint(p).and_then(|pp| pp.text_color) {
                        found = Some(c);
                        break;
                    }
                    at = s.parent(p);
                }
                found
            } else {
                None
            };
            let text_rgba = if is_placeholder {
                0x8e8e93ff
            } else if let Some(c) = pf.text_color {
                c
            } else if let Some(c) = parent_text_color {
                c
            } else if let Some(c) = child_text_color {
                c
            } else if let Some((c, _)) = s.row::<TextColour>(node) {
                c.light
            } else if is_button != 0 && is_dark_bg(bg_rgba) {
                0xffffffff
            } else {
                0x111827ff
            };

            let font_size = pf
                .font_size
                .or_else(|| s.row::<Font>(node).map(|(f, _)| f.size))
                .or_else(|| s.row::<Heading>(node).map(|(hd, _)| hd.size))
                .unwrap_or(14.0);
            let font_weight = pf
                .font_weight
                .map(u32::from)
                .or_else(|| s.row::<Heading>(node).map(|(hd, _)| hd.weight))
                .unwrap_or(400);

            let text_ptr = if let Some(t) = &text {
                if let Ok(cs) = CString::new(t.as_str()) {
                    let p = cs.as_ptr();
                    self.draw_strings.push(cs);
                    p
                } else {
                    std::ptr::null()
                }
            } else {
                std::ptr::null()
            };

            let image_ptr = if let Some(uri) = self.engine.image_uri(node) {
                if let Ok(cs) = CString::new(uri) {
                    let p = cs.as_ptr();
                    self.draw_strings.push(cs);
                    p
                } else {
                    std::ptr::null()
                }
            } else {
                std::ptr::null()
            };

            let draw_item = CDrawItem {
                node,
                x,
                y,
                w,
                h,
                bg_rgba,
                border_rgba,
                border_width,
                border_w_t: pf.border_widths[0],
                border_w_r: pf.border_widths[1],
                border_w_b: pf.border_widths[2],
                border_w_l: pf.border_widths[3],
                border_c_t: pf.border_colors[0],
                border_c_r: pf.border_colors[1],
                border_c_b: pf.border_colors[2],
                border_c_l: pf.border_colors[3],
                border_style: u32::from(pf.border_style),
                border_radius,
                text_rgba,
                font_size,
                font_weight,
                italic: u32::from(pf.italic),
                font_family: u32::from(pf.font_family),
                text_decoration: u32::from(pf.text_decoration),
                text_align: u32::from(pf.text_align),
                number_of_lines,
                opacity: eff_opacity,
                translate_x: pf.translate_x,
                translate_y: pf.translate_y,
                scale_x: pf.scale_x,
                scale_y: pf.scale_y,
                rotate_deg: pf.rotate_deg,
                shadow_rgba: pf.shadow_rgba,
                shadow_radius: pf.shadow_radius,
                shadow_ox: pf.shadow_ox,
                shadow_oy: pf.shadow_oy,
                is_button,
                is_field,
                is_switch,
                switch_on,
                switch_thumb_rgba,
                is_spinner,
                spinner_rgba,
                is_modal,
                resize_mode,
                tint_rgba,
                has_clip,
                clip_x,
                clip_y,
                clip_w,
                clip_h,
                text_ptr,
                image_ptr,
            };

            if in_modal {
                modal_items.push(draw_item);
            } else {
                normal_items.push((pf.z_index, draw_item));
            }
        }
        normal_items.sort_by_key(|(z, _)| *z);
        self.draw_items
            .extend(normal_items.into_iter().map(|(_, item)| item));
        self.draw_items.extend(modal_items);
        self.max_scroll_y = max_overflow;
    }

    fn hit_test_interactive(&self, x: f32, y: f32) -> Option<(u32, bool)> {
        let s = &self.snapshot;
        for node in s.paint_order().into_iter().rev() {
            if !s.takes_input(node) || s.inert(node) {
                continue;
            }
            let is_field = s
                .item(node)
                .and_then(|it| Kind::of(it.node.kind))
                .is_some_and(|k| k == Kind::Field);
            let (anc_op, anc_tx, anc_ty) = self.ancestor_visibility(node);
            let own_op = self
                .engine
                .node_paint(node)
                .map(|p| p.opacity)
                .unwrap_or(1.0);
            if anc_op * own_op <= 0.001 {
                continue;
            }
            if let Some((rx, raw_y, rw, rh)) = s.window_frame(node) {
                let rx = rx + anc_tx;
                let ry = if let Some((_, sy, _, sh)) = self.enclosing_scroll_frame(node) {
                    if y < sy || y > sy + sh {
                        continue;
                    }
                    raw_y + anc_ty - self.scroll_y
                } else {
                    raw_y + anc_ty
                };
                if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                    return Some((node, is_field));
                }
            }
        }
        None
    }

    fn visible_rect_of(&self, node: u32) -> CRect {
        let Some((x, raw_y, w, h)) = self.snapshot.window_frame(node) else {
            return CRect {
                found: 0,
                node: 0,
                is_field: 0,
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            };
        };
        let is_field = u32::from(
            self.snapshot
                .item(node)
                .and_then(|it| Kind::of(it.node.kind))
                .is_some_and(|k| k == Kind::Field),
        );
        let y = if self.enclosing_scroll_frame(node).is_some() {
            raw_y - self.scroll_y
        } else {
            raw_y
        };
        CRect {
            found: 1,
            node,
            is_field,
            x,
            y,
            w,
            h,
        }
    }

    fn find_pressable_by_text(&self, needle: &str) -> Option<u32> {
        let s = &self.snapshot;
        for node in s.paint_order() {
            let (anc_op, _, _) = self.ancestor_visibility(node);
            if anc_op <= 0.001 {
                continue;
            }
            if let Some((_, t)) = s.row::<Text>(node) {
                if t == needle {
                    let mut cur = Some(node);
                    while let Some(id) = cur {
                        if s.takes_input(id) && !s.inert(id) {
                            return Some(id);
                        }
                        cur = s.parent(id);
                    }
                }
            }
        }
        None
    }

    fn find_pressable_by_label(&self, needle: &str) -> Option<u32> {
        let s = &self.snapshot;
        for node in s.paint_order() {
            let (anc_op, _, _) = self.ancestor_visibility(node);
            let own_op = self
                .engine
                .node_paint(node)
                .map(|p| p.opacity)
                .unwrap_or(1.0);
            if anc_op * own_op <= 0.001 {
                continue;
            }
            if s.takes_input(node) && !s.inert(node) {
                if let Some((_, l)) = s.row::<exact_scene::Label>(node) {
                    if l == needle {
                        return Some(node);
                    }
                }
            }
        }
        None
    }

    fn find_button_by_text(&self, wanted: &str) -> Option<u32> {
        let s = &self.snapshot;
        for node in s.paint_order() {
            let Some(item) = s.item(node) else { continue };
            let Some(kind) = Kind::of(item.node.kind) else {
                continue;
            };
            if kind.drawn_by_role() && face_text(s, node).trim() == wanted {
                return Some(node);
            }
        }
        None
    }

    fn find_button_in_scroll(&self, index: usize) -> Option<u32> {
        let s = &self.snapshot;
        let mut seen = 0usize;
        for node in s.paint_order() {
            let Some(item) = s.item(node) else { continue };
            let Some(kind) = Kind::of(item.node.kind) else {
                continue;
            };
            if kind.drawn_by_role() && !s.inert(node) && self.enclosing_scroll_frame(node).is_some()
            {
                if seen == index {
                    return Some(node);
                }
                seen += 1;
            }
        }
        None
    }
}

#[no_mangle]
pub extern "C" fn exact_rn_create(width: f32, height: f32) -> *mut IosSession {
    let t0 = Instant::now();
    let vp = Viewport {
        width: if width > 0.0 { width } else { 390.0 },
        height: if height > 0.0 { height } else { 844.0 },
        font: 17.0,
    };
    let compiled =
        CompiledReactApp::from_precompiled("upstream_rntester.ibc", UPSTREAM_RN_TESTER_IBC);
    let Ok(mut engine) = ReactEngine::from_compiled(&compiled, 1, vp) else {
        return std::ptr::null_mut();
    };
    if engine.open("/").is_err() {
        return std::ptr::null_mut();
    }
    #[cfg(feature = "paper-app")]
    {
        for ms in [16.0, 50.0] {
            let _ = engine.tick(ms);
        }
    }
    let _ = engine.resize(vp);
    let mut sess = Box::new(IosSession {
        engine,
        snapshot: Snapshot::default(),
        draw_items: Vec::new(),
        draw_strings: Vec::new(),
        native_cmd_queue: VecDeque::new(),
        last_layouts: HashMap::new(),
        scroll_y: 0.0,
        max_scroll_y: 0.0,
        boot_ms: 0.0,
        last_action_us: 0.0,
    });
    sess.sync_scene();
    sess.boot_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Box::into_raw(sess)
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_destroy(ptr: *mut IosSession) {
    if !ptr.is_null() {
        drop(Box::from_raw(ptr));
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_resize(ptr: *mut IosSession, width: f32, height: f32) {
    let Some(sess) = ptr.as_mut() else { return };
    let vp = Viewport {
        width: width.max(1.0),
        height: height.max(1.0),
        font: 17.0,
    };
    if sess.engine.resize(vp) == Verdict::Accepted {
        sess.sync_scene();
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_set_color_scheme(ptr: *mut IosSession, is_dark: u32) {
    let Some(sess) = ptr.as_mut() else { return };
    let scheme = if is_dark != 0 { "dark" } else { "light" };
    if sess.engine.set_color_scheme(scheme) {
        sess.sync_scene();
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_has_timers(ptr: *mut IosSession) -> u32 {
    let Some(sess) = ptr.as_mut() else { return 0 };
    u32::from(sess.engine.has_pending_timers())
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_tick(ptr: *mut IosSession, now_ms: f64) -> u32 {
    let Some(sess) = ptr.as_mut() else { return 0 };
    if sess.engine.tick(now_ms) {
        sess.sync_scene();
        1
    } else {
        0
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_pop_native_cmd(ptr: *mut IosSession) -> *mut c_char {
    let Some(sess) = ptr.as_mut() else {
        return std::ptr::null_mut();
    };
    let Some(cmd) = sess.native_cmd_queue.pop_front() else {
        return std::ptr::null_mut();
    };
    CString::new(cmd)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_fire_callback(
    ptr: *mut IosSession,
    cb_id: u32,
    payload_utf8: *const c_char,
) {
    let Some(sess) = ptr.as_mut() else { return };
    let payload = if payload_utf8.is_null() {
        ""
    } else {
        CStr::from_ptr(payload_utf8).to_str().unwrap_or("")
    };
    if sess.engine.fire_callback(cb_id, payload) {
        sess.sync_scene();
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_set_scroll_y(ptr: *mut IosSession, y: f32) {
    let Some(sess) = ptr.as_mut() else { return };
    let clamped = y.clamp(0.0, sess.max_scroll_y.max(0.0));
    if (clamped - sess.scroll_y).abs() > 0.1 {
        sess.scroll_y = clamped;
        sess.rebuild_draw_items();
    }
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_scroll_max_y(ptr: *const IosSession) -> f32 {
    ptr.as_ref().map_or(0.0, |s| s.max_scroll_y)
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_boot_ms(ptr: *const IosSession) -> f64 {
    ptr.as_ref().map_or(0.0, |s| s.boot_ms)
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_last_action_us(ptr: *const IosSession) -> f64 {
    ptr.as_ref().map_or(0.0, |s| s.last_action_us)
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_ibc_bytes() -> usize {
    UPSTREAM_RN_TESTER_IBC.len()
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_tap(ptr: *mut IosSession, x: f32, y: f32) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    let Some((node, is_field)) = sess.hit_test_interactive(x, y) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    if !is_field {
        let t0 = Instant::now();
        sess.engine.post(Event::Press { node });
        sess.engine.run();
        sess.sync_scene();
        sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    }
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_set_node_text(
    ptr: *mut IosSession,
    node: u32,
    text_utf8: *const c_char,
) {
    let Some(sess) = ptr.as_mut() else { return };
    if text_utf8.is_null() {
        return;
    }
    let Ok(s) = CStr::from_ptr(text_utf8).to_str() else {
        return;
    };
    sess.engine.post(Event::Text {
        node,
        text: s.to_string(),
    });
    sess.engine.run();
    sess.sync_scene();
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_tap_testid(
    ptr: *mut IosSession,
    test_id_utf8: *const c_char,
) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    if test_id_utf8.is_null() {
        return empty;
    }
    let Ok(tid) = CStr::from_ptr(test_id_utf8).to_str() else {
        return empty;
    };
    let Ok(Answered::Node(Some(node))) = sess.engine.sync(Question::Find {
        test_id: tid.to_string(),
    }) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Press { node });
    sess.engine.run();
    sess.scroll_y = 0.0;
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_press_back(ptr: *mut IosSession) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    let Some(node) = sess.find_button_by_text("Back") else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Press { node });
    sess.engine.run();
    sess.scroll_y = 0.0;
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_press_scroll_button(ptr: *mut IosSession, index: usize) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    let Some(node) = sess.find_button_in_scroll(index) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Press { node });
    sess.engine.run();
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_type_testid(
    ptr: *mut IosSession,
    test_id_utf8: *const c_char,
    text_utf8: *const c_char,
) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    if test_id_utf8.is_null() || text_utf8.is_null() {
        return empty;
    }
    let (Ok(tid), Ok(txt)) = (
        CStr::from_ptr(test_id_utf8).to_str(),
        CStr::from_ptr(text_utf8).to_str(),
    ) else {
        return empty;
    };
    let Ok(Answered::Node(Some(node))) = sess.engine.sync(Question::Find {
        test_id: tid.to_string(),
    }) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Text {
        node,
        text: txt.to_string(),
    });
    sess.engine.run();
    sess.scroll_y = 0.0;
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_open_url(ptr: *mut IosSession, url_utf8: *const c_char) {
    let Some(sess) = ptr.as_mut() else { return };
    if url_utf8.is_null() {
        return;
    }
    let Ok(url) = CStr::from_ptr(url_utf8).to_str() else {
        return;
    };
    let t0 = Instant::now();
    if sess.engine.open_url(url) {
        sess.scroll_y = 0.0;
        sess.sync_scene();
    }
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_tap_text(
    ptr: *mut IosSession,
    text_utf8: *const c_char,
) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    if text_utf8.is_null() {
        return empty;
    }
    let Ok(txt) = CStr::from_ptr(text_utf8).to_str() else {
        return empty;
    };
    let Some(node) = sess.find_pressable_by_text(txt) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Press { node });
    sess.engine.run();
    sess.scroll_y = 0.0;
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_tap_label(
    ptr: *mut IosSession,
    label_utf8: *const c_char,
) -> CRect {
    let empty = CRect {
        found: 0,
        node: 0,
        is_field: 0,
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };
    let Some(sess) = ptr.as_mut() else {
        return empty;
    };
    if label_utf8.is_null() {
        return empty;
    }
    let Ok(lbl) = CStr::from_ptr(label_utf8).to_str() else {
        return empty;
    };
    let Some(node) = sess.find_pressable_by_label(lbl) else {
        return empty;
    };
    let rect = sess.visible_rect_of(node);
    let t0 = Instant::now();
    sess.engine.post(Event::Press { node });
    sess.engine.run();
    sess.scroll_y = 0.0;
    sess.sync_scene();
    sess.last_action_us = t0.elapsed().as_secs_f64() * 1e6;
    rect
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_draw_count(ptr: *const IosSession) -> usize {
    ptr.as_ref().map_or(0, |s| s.draw_items.len())
}

#[no_mangle]
pub unsafe extern "C" fn exact_rn_draw_items(ptr: *const IosSession) -> *const CDrawItem {
    ptr.as_ref()
        .map_or(std::ptr::null(), |s| s.draw_items.as_ptr())
}
