//! Reusable native macOS AppKit presenter for Exact Contract UI mounted directly
//! over a Direct Metal `CAMetalLayer` game window (LLP 1187.000 A3, LLP 1115).
//!
//! Supports `Box`, `Button` (hover tracking, hand cursor, VoiceOver button role),
//! `Text` (SF Pro & tabular digits), `ScrollView` (`NSScrollView`), `TextInput`
//! (editable `NSTextField` with keyboard focus capture), `Image` (Apple SF Symbols
//! + portable `symbol:` roles + local images), and live `.contract` hot-reload.
//!
//! Uses only Apple public AppKit, QuartzCore, Foundation, and CoreGraphics APIs.

use crate::session::{
    apple_symbol_name, AxisOffer, ContractSession, PaintKind, PaintNode, TextMeasureRequest,
    TextMeasurer, TextMetrics, ViewId,
};
use exact_game_core::data;
use exact_game_native::Overlay;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    define_class, msg_send, sel, AnyThread, DeclaredClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSAccessibilityRole, NSBorderType, NSColor, NSCursor, NSEvent, NSFocusRingType, NSFont,
    NSFontAttributeName, NSFontWeightBlack, NSFontWeightBold, NSFontWeightHeavy, NSFontWeightLight,
    NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSFontWeightThin,
    NSFontWeightUltraLight, NSForegroundColorAttributeName, NSImage, NSImageScaling, NSImageView,
    NSLineBreakMode, NSScrollView, NSStringDrawingOptions, NSTextField, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSNotification, NSPoint, NSRect, NSSize, NSString,
};
use objc2_quartz_core::CATransaction;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use winit::window::Window;

type PostFn = Box<dyn Fn(String, Vec<u8>) + Send + Sync>;

/// Per-state summary produced by [`AppKitContractOverlay::audit_hud_pngs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditReport {
    pub name: String,
    pub views: usize,
    pub truncated_labels: usize,
    pub png_path: PathBuf,
}

fn font_weight_ns(weight: u16) -> CGFloat {
    // SAFETY: Public AppKit extern constants.
    unsafe {
        match weight {
            0..=149 => NSFontWeightUltraLight,
            150..=249 => NSFontWeightThin,
            250..=349 => NSFontWeightLight,
            350..=449 => NSFontWeightRegular,
            450..=549 => NSFontWeightMedium,
            550..=649 => NSFontWeightSemibold,
            650..=749 => NSFontWeightBold,
            750..=849 => NSFontWeightHeavy,
            _ => NSFontWeightBlack,
        }
    }
}

fn make_ns_font(size: f32, weight: u16, tabular: bool) -> Retained<NSFont> {
    let w = font_weight_ns(weight);
    let sz = CGFloat::from(size.max(8.0));
    if tabular {
        NSFont::monospacedDigitSystemFontOfSize_weight(sz, w)
    } else {
        NSFont::systemFontOfSize_weight(sz, w)
    }
}

fn cg_color(rgba: [f32; 4]) -> CFRetained<CGColor> {
    CGColor::new_srgb(
        CGFloat::from(rgba[0]),
        CGFloat::from(rgba[1]),
        CGFloat::from(rgba[2]),
        CGFloat::from(rgba[3]),
    )
}

fn ns_color(rgba: [f32; 4]) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        CGFloat::from(rgba[0]),
        CGFloat::from(rgba[1]),
        CGFloat::from(rgba[2]),
        CGFloat::from(rgba[3]),
    )
}

fn lift_rgba(rgba: Option<[f32; 4]>, delta: f32) -> [f32; 4] {
    match rgba {
        Some([r, g, b, a]) => [
            (r + delta).clamp(0.0, 1.0),
            (g + delta).clamp(0.0, 1.0),
            (b + delta).clamp(0.0, 1.0),
            a,
        ],
        None => [1.0, 1.0, 1.0, 0.14],
    }
}

/// Real AppKit SF Pro text measurer plugged into `ContractSession`.
pub struct AppKitTextMeasurer;

impl TextMeasurer for AppKitTextMeasurer {
    fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
        let mut combined = String::new();
        for run in request.runs {
            combined.push_str(&run.text);
        }
        let style = request.runs[0].style;
        let font = make_ns_font(
            style.font_size,
            style.font_weight,
            style.font_variant_numeric != 0,
        );
        let line_h = (font.ascender() - font.descender() + font.leading()).ceil() as f32;
        if combined.is_empty() {
            return TextMetrics {
                width: 0.0,
                height: line_h.max(style.font_size),
                first_baseline: Some(font.ascender() as f32),
                pending: false,
            };
        }
        let max_w = match request.width {
            AxisOffer::Definite(w) if w.is_finite() && w > 0.0 => CGFloat::from(w),
            _ => 10_000.0,
        };
        let ns_str = NSString::from_str(&combined);
        let font_obj: &AnyObject = &font;
        // SAFETY: NSFontAttributeName is a public AppKit key and NSFont is its value type.
        let attrs = unsafe { NSDictionary::from_slices(&[NSFontAttributeName], &[font_obj]) };
        let attr_str = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &ns_str,
                Some(&attrs),
            )
        };
        let bounds = unsafe {
            let rect: CGRect = msg_send![
                &attr_str,
                boundingRectWithSize: CGSize::new(max_w, 10_000.0),
                options: NSStringDrawingOptions::UsesLineFragmentOrigin.union(NSStringDrawingOptions::UsesFontLeading),
                context: std::ptr::null::<AnyObject>()
            ];
            rect
        };
        TextMetrics {
            // Return true visual glyph width (+1.5 pt subpixel safety); `sync_views` expands
            // NSTextField frames by (-2 pt, +4.5 pt) to cancel NSTextFieldCell's 2 pt side insets.
            width: (bounds.size.width.ceil() as f32 + 1.5).min(max_w as f32),
            height: (bounds.size.height.ceil() as f32 + 1.0).max(line_h + 1.0),
            first_baseline: Some(font.ascender() as f32),
            pending: false,
        }
    }
}

struct RootIvars {
    interactive: RefCell<Vec<(CGRect, bool, Retained<NSView>)>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RootIvars]
    struct ExactHudRootView;

    impl ExactHudRootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            false
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let superview = unsafe { self.superview() };
            let local = self.convertPoint_fromView(point, superview.as_deref());
            let items = self.ivars().interactive.borrow();
            for (rect, delegate_hit, view) in items.iter().rev() {
                let inside = local.x >= rect.origin.x
                    && local.x <= rect.origin.x + rect.size.width
                    && local.y >= rect.origin.y
                    && local.y <= rect.origin.y + rect.size.height;
                if inside {
                    if *delegate_hit {
                        if let Some(hit) = view.hitTest(local) {
                            return Retained::as_ptr(&hit) as *mut NSView;
                        }
                    }
                    return Retained::as_ptr(view) as *mut NSView;
                }
            }
            std::ptr::null_mut()
        }
    }
);

impl ExactHudRootView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(RootIvars {
            interactive: RefCell::new(Vec::new()),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setZPosition(100.0);
        }
        view
    }
}

struct BoxIvars;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BoxIvars]
    struct ExactHudBoxView;

    impl ExactHudBoxView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if let Some(win) = self.window() {
                win.makeFirstResponder(None);
            }
        }
    }
);

impl ExactHudBoxView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(BoxIvars);
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        view
    }
}

struct LabelIvars;

define_class!(
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[ivars = LabelIvars]
    struct ExactHudLabel;

    impl ExactHudLabel {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl ExactHudLabel {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(LabelIvars);
        let label: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        label.setDrawsBackground(false);
        label.setBezeled(false);
        label.setEditable(false);
        label.setSelectable(false);
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label
    }
}

struct ImageIvars {
    loaded_source: RefCell<Option<String>>,
}

define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ImageIvars]
    struct ExactHudImageView;

    impl ExactHudImageView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl ExactHudImageView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(ImageIvars {
            loaded_source: RefCell::new(None),
        });
        let img: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        img.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        img
    }

    fn apply_source(&self, source: Option<&str>, tint: [f32; 4]) {
        let needs_reload = self.ivars().loaded_source.borrow().as_deref() != source;
        if needs_reload {
            *self.ivars().loaded_source.borrow_mut() = source.map(str::to_string);
            let loaded = source.and_then(resolve_ns_image);
            self.setImage(loaded.as_deref());
        }
        if source.is_some_and(|s| s.starts_with("symbol:")) {
            let color = ns_color(tint);
            self.setContentTintColor(Some(&color));
        } else {
            self.setContentTintColor(None);
        }
    }
}

fn resolve_ns_image(source: &str) -> Option<Retained<NSImage>> {
    if let Some(rest) = source.strip_prefix("symbol:") {
        let sf_name = apple_symbol_name(rest);
        if sf_name.is_empty() {
            return None;
        }
        let ns_name = NSString::from_str(sf_name);
        return NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns_name, None);
    }
    let path = Path::new(source);
    let candidate = if path.is_absolute() || path.exists() {
        path.to_path_buf()
    } else if let Ok(exe) = std::env::current_exe() {
        exe.parent()
            .map(|p| p.join(path))
            .unwrap_or_else(|| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let ns_path = NSString::from_str(&candidate.to_string_lossy());
    NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path)
}

struct HotReloadWatch {
    path: PathBuf,
    last_mtime: Option<SystemTime>,
    last_check: Instant,
}

struct SharedState {
    command_topic: String,
    session: ContractSession,
    post: Option<PostFn>,
    root: Option<Retained<ExactHudRootView>>,
    views: HashMap<ViewId, Retained<NSView>>,
    scroll_docs: HashMap<ViewId, Retained<ExactHudBoxView>>,
    kinds: HashMap<ViewId, PaintKind>,
    focused_input: Cell<Option<ViewId>>,
    watch: Option<HotReloadWatch>,
}

struct ButtonIvars {
    node_id: Cell<ViewId>,
    state: Rc<RefCell<SharedState>>,
    base_opacity: Cell<f32>,
    base_bg: Cell<Option<[f32; 4]>>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ButtonIvars]
    struct ExactHudButtonView;

    impl ExactHudButtonView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            false
        }

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method(accessibilityRole))]
        fn accessibility_role(&self) -> *const NSAccessibilityRole {
            unsafe { objc2_app_kit::NSAccessibilityButtonRole as *const NSAccessibilityRole }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            let bounds = self.bounds();
            let cursor = NSCursor::pointingHandCursor();
            self.addCursorRect_cursor(bounds, &cursor);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if let Some(old) = self.ivars().tracking.borrow_mut().take() {
                self.removeTrackingArea(&old);
            }
            let opts = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    self.bounds(),
                    opts,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            *self.ivars().tracking.borrow_mut() = Some(area);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.refresh_highlight();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.refresh_highlight();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if let Some(win) = self.window() {
                if self.ivars().state.borrow().focused_input.get().is_some() {
                    win.makeFirstResponder(None);
                }
            }
            self.ivars().pressed.set(true);
            self.refresh_highlight();
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let was_pressed = self.ivars().pressed.replace(false);
            self.refresh_highlight();
            if !was_pressed {
                return;
            }
            let loc = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            let inside = loc.x >= b.origin.x
                && loc.x <= b.origin.x + b.size.width
                && loc.y >= b.origin.y
                && loc.y <= b.origin.y + b.size.height;
            if inside {
                let id = self.ivars().node_id.get();
                let shared = self.ivars().state.clone();
                handle_button_press(&shared, id);
            }
        }
    }
);

impl ExactHudButtonView {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        id: ViewId,
        state: Rc<RefCell<SharedState>>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(ButtonIvars {
            node_id: Cell::new(id),
            state,
            base_opacity: Cell::new(1.0),
            base_bg: Cell::new(None),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            tracking: RefCell::new(None),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        view
    }

    fn refresh_highlight(&self) {
        let Some(layer) = self.layer() else {
            return;
        };
        let base_op = self.ivars().base_opacity.get();
        if self.ivars().pressed.get() {
            layer.setOpacity((base_op * 0.72).clamp(0.1, 1.0));
        } else {
            layer.setOpacity(base_op);
        }
        if self.ivars().hovered.get() && !self.ivars().pressed.get() {
            let lifted = cg_color(lift_rgba(self.ivars().base_bg.get(), 0.08));
            layer.setBackgroundColor(Some(&lifted));
        } else if let Some(bg) = self.ivars().base_bg.get() {
            let c = cg_color(bg);
            layer.setBackgroundColor(Some(&c));
        } else {
            layer.setBackgroundColor(None);
        }
    }
}

struct TextFieldIvars {
    node_id: Cell<ViewId>,
    state: Rc<RefCell<SharedState>>,
    base_border: Cell<Option<[f32; 4]>>,
}

define_class!(
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TextFieldIvars]
    struct ExactHudTextField;

    impl ExactHudTextField {
        #[unsafe(method(textDidBeginEditing:))]
        fn text_did_begin_editing(&self, notif: &NSNotification) {
            let _: () = unsafe { msg_send![super(self), textDidBeginEditing: notif] };
            let id = self.ivars().node_id.get();
            self.ivars().state.borrow().focused_input.set(Some(id));
            if let Some(layer) = self.layer() {
                let focus_c = cg_color([0.48, 0.85, 0.56, 0.95]);
                layer.setBorderColor(Some(&focus_c));
            }
        }

        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, notif: &NSNotification) {
            let _: () = unsafe { msg_send![super(self), textDidChange: notif] };
            let id = self.ivars().node_id.get();
            let text = self.stringValue().to_string();
            let shared = self.ivars().state.clone();
            handle_text_input(&shared, id, text);
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_did_end_editing(&self, notif: &NSNotification) {
            let _: () = unsafe { msg_send![super(self), textDidEndEditing: notif] };
            let id = self.ivars().node_id.get();
            let shared = self.ivars().state.clone();
            if shared.borrow().focused_input.get() == Some(id) {
                shared.borrow().focused_input.set(None);
            }
            if let Some(layer) = self.layer() {
                if let Some(bc) = self.ivars().base_border.get() {
                    let c = cg_color(bc);
                    layer.setBorderColor(Some(&c));
                }
            }
            let text = self.stringValue().to_string();
            handle_text_change(&shared, id, text);
        }

        #[unsafe(method(exactCommitInput:))]
        fn exact_commit_input(&self, _sender: Option<&AnyObject>) {
            if let Some(win) = self.window() {
                win.makeFirstResponder(None);
            }
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if let Some(win) = self.window() {
                win.makeFirstResponder(None);
            }
        }
    }
);

impl ExactHudTextField {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        id: ViewId,
        state: Rc<RefCell<SharedState>>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TextFieldIvars {
            node_id: Cell::new(id),
            state,
            base_border: Cell::new(None),
        });
        let field: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        field.setWantsLayer(true);
        field.setDrawsBackground(false);
        field.setBezeled(false);
        field.setEditable(true);
        field.setSelectable(true);
        field.setFocusRingType(NSFocusRingType::None);
        field.setLineBreakMode(NSLineBreakMode::ByClipping);
        unsafe {
            field.setTarget(Some(&field));
            field.setAction(Some(sel!(exactCommitInput:)));
        }
        field
    }
}

fn forward_posts(shared: &Rc<RefCell<SharedState>>, posts: Vec<String>) {
    let st = shared.borrow();
    if let Some(post) = st.post.as_ref() {
        for cmd in posts {
            post(st.command_topic.clone(), data::encode(&cmd));
        }
    }
}

fn handle_button_press(shared: &Rc<RefCell<SharedState>>, id: ViewId) {
    let posts = {
        let mut st = shared.borrow_mut();
        match st.session.press(id) {
            Ok(posts) => posts,
            Err(err) => {
                eprintln!("contract press error: {err}");
                return;
            }
        }
    };
    forward_posts(shared, posts);
    sync_views(shared);
}

fn handle_text_input(shared: &Rc<RefCell<SharedState>>, id: ViewId, text: String) {
    let posts = {
        let mut st = shared.borrow_mut();
        match st.session.input_text(id, text) {
            Ok(posts) => posts,
            Err(err) => {
                eprintln!("contract input error: {err}");
                return;
            }
        }
    };
    forward_posts(shared, posts);
    sync_views(shared);
}

fn handle_text_change(shared: &Rc<RefCell<SharedState>>, id: ViewId, text: String) {
    let posts = {
        let mut st = shared.borrow_mut();
        match st.session.change_text(id, text) {
            Ok(posts) => posts,
            Err(err) => {
                eprintln!("contract change error: {err}");
                return;
            }
        }
    };
    forward_posts(shared, posts);
    sync_views(shared);
}

fn apply_layer_style(view: &NSView, node: &PaintNode) {
    view.setWantsLayer(true);
    let Some(layer) = view.layer() else {
        return;
    };
    if let Some(bg) = node.bg {
        let c = cg_color(bg);
        layer.setBackgroundColor(Some(&c));
    } else {
        layer.setBackgroundColor(None);
    }
    if let Some(bc) = node.border_color {
        let c = cg_color(bc);
        layer.setBorderColor(Some(&c));
        layer.setBorderWidth(CGFloat::from(node.border_width));
    } else {
        layer.setBorderColor(None);
        layer.setBorderWidth(0.0);
    }
    layer.setCornerRadius(CGFloat::from(node.radius));
    layer.setMasksToBounds(node.radius > 0.0 || node.kind == PaintKind::ScrollView);
    layer.setOpacity(node.opacity);
}

fn make_scroll_view(
    mtm: MainThreadMarker,
    frame: NSRect,
) -> (Retained<NSScrollView>, Retained<ExactHudBoxView>) {
    let scroll = NSScrollView::initWithFrame(mtm.alloc::<NSScrollView>(), frame);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(false);
    scroll.setAutohidesScrollers(true);
    scroll.setWantsLayer(true);
    let doc = ExactHudBoxView::new(mtm, NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
    scroll.setDocumentView(Some(&doc));
    (scroll, doc)
}

fn make_placeholder_attr(text: &str, font: &NSFont) -> Retained<NSAttributedString> {
    let ns_str = NSString::from_str(text);
    let color = ns_color([0.62, 0.74, 0.66, 0.85]);
    let font_obj: &AnyObject = font;
    let color_obj: &AnyObject = &color;
    let attrs = unsafe {
        NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font_obj, color_obj],
        )
    };
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &ns_str,
            Some(&attrs),
        )
    }
}

fn sync_views(shared: &Rc<RefCell<SharedState>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let nodes = {
        let mut st = shared.borrow_mut();
        match st.session.layout() {
            Ok(nodes) => nodes,
            Err(err) => {
                eprintln!("contract layout error: {err}");
                return;
            }
        }
    };

    CATransaction::begin();
    CATransaction::setDisableActions(true);

    let mut st = shared.borrow_mut();
    let Some(root) = st.root.clone() else {
        CATransaction::commit();
        return;
    };

    let mut alive = HashSet::with_capacity(nodes.len());
    let mut root_order: Vec<Retained<NSView>> = Vec::with_capacity(nodes.len());
    let mut scroll_orders: HashMap<ViewId, Vec<Retained<NSView>>> = HashMap::new();
    let mut interactive: Vec<(CGRect, bool, Retained<NSView>)> = Vec::new();

    for node in &nodes {
        if node.kind == PaintKind::Canvas {
            continue;
        }
        if node.kind == PaintKind::Box
            && node.bg.is_none()
            && node.border_color.is_none()
            && node.pointer_events_none
        {
            continue;
        }

        alive.insert(node.id);
        let lf = node.local_frame;
        let rect = if node.kind == PaintKind::Text {
            NSRect::new(
                NSPoint::new(CGFloat::from(lf[0] - 2.0), CGFloat::from(lf[1])),
                NSSize::new(
                    CGFloat::from((lf[2] + 4.5).max(0.0)),
                    CGFloat::from((lf[3] + 1.0).max(0.0)),
                ),
            )
        } else {
            NSRect::new(
                NSPoint::new(CGFloat::from(lf[0]), CGFloat::from(lf[1])),
                NSSize::new(CGFloat::from(lf[2].max(0.0)), CGFloat::from(lf[3].max(0.0))),
            )
        };

        let kind_changed = st.kinds.get(&node.id) != Some(&node.kind);
        if kind_changed {
            if let Some(old) = st.views.remove(&node.id) {
                old.removeFromSuperview();
            }
            st.scroll_docs.remove(&node.id);
        }

        let target_container: Retained<NSView> = match node.scroll_parent {
            Some(pid) => st
                .scroll_docs
                .get(&pid)
                .map(|d| d.clone().into_super())
                .unwrap_or_else(|| root.clone().into_super()),
            None => root.clone().into_super(),
        };

        let view: Retained<NSView> = match st.views.get(&node.id).cloned() {
            Some(existing) => existing,
            None => {
                let created: Retained<NSView> = match node.kind {
                    PaintKind::Button => {
                        ExactHudButtonView::new(mtm, rect, node.id, shared.clone()).into_super()
                    }
                    PaintKind::Text => ExactHudLabel::new(mtm, rect)
                        .into_super()
                        .into_super()
                        .into_super(),
                    PaintKind::Image => ExactHudImageView::new(mtm, rect)
                        .into_super()
                        .into_super()
                        .into_super(),
                    PaintKind::TextInput => {
                        ExactHudTextField::new(mtm, rect, node.id, shared.clone())
                            .into_super()
                            .into_super()
                            .into_super()
                    }
                    PaintKind::ScrollView => {
                        let (scroll, doc) = make_scroll_view(mtm, rect);
                        st.scroll_docs.insert(node.id, doc);
                        scroll.into_super()
                    }
                    PaintKind::Box | PaintKind::Canvas => {
                        ExactHudBoxView::new(mtm, rect).into_super()
                    }
                };
                target_container.addSubview(&created);
                st.views.insert(node.id, created.clone());
                st.kinds.insert(node.id, node.kind);
                created
            }
        };

        view.setFrame(rect);
        let on_root = node.scroll_parent.is_none();

        match node.kind {
            PaintKind::Text => {
                if let Ok(lbl) = view.clone().downcast::<ExactHudLabel>() {
                    let s = NSString::from_str(node.text.as_deref().unwrap_or(""));
                    lbl.setStringValue(&s);
                    let font = make_ns_font(node.font_size, node.font_weight, node.tabular_nums);
                    lbl.setFont(Some(&font));
                    let color = ns_color(node.text_color);
                    lbl.setTextColor(Some(&color));
                    lbl.setAlphaValue(CGFloat::from(node.opacity));
                }
            }
            PaintKind::Image => {
                apply_layer_style(&view, node);
                if let Ok(img) = view.clone().downcast::<ExactHudImageView>() {
                    img.apply_source(node.image_source.as_deref(), node.text_color);
                }
            }
            PaintKind::ScrollView => {
                apply_layer_style(&view, node);
                if let Some(doc) = st.scroll_docs.get(&node.id) {
                    let doc_w = node.content_size[0].max(node.frame[2]).max(1.0);
                    let doc_h = node.content_size[1].max(node.frame[3]).max(1.0);
                    let cur = doc.frame();
                    if (cur.size.width as f32 - doc_w).abs() > 0.5
                        || (cur.size.height as f32 - doc_h).abs() > 0.5
                    {
                        doc.setFrameSize(NSSize::new(CGFloat::from(doc_w), CGFloat::from(doc_h)));
                    }
                }
                if on_root {
                    interactive.push((
                        CGRect::new(
                            CGPoint::new(
                                CGFloat::from(node.frame[0]),
                                CGFloat::from(node.frame[1]),
                            ),
                            CGSize::new(CGFloat::from(node.frame[2]), CGFloat::from(node.frame[3])),
                        ),
                        true,
                        view.clone(),
                    ));
                }
            }
            PaintKind::TextInput => {
                apply_layer_style(&view, node);
                if let Ok(field) = view.clone().downcast::<ExactHudTextField>() {
                    field.ivars().base_border.set(node.border_color);
                    let font = make_ns_font(node.font_size, node.font_weight, node.tabular_nums);
                    field.setFont(Some(&font));
                    let color = ns_color(node.text_color);
                    field.setTextColor(Some(&color));
                    if let Some(ph) = node.placeholder.as_deref() {
                        let attr = make_placeholder_attr(ph, &font);
                        field.setPlaceholderAttributedString(Some(&attr));
                    } else {
                        field.setPlaceholderAttributedString(None);
                    }
                    let val = node.value.as_deref().unwrap_or("");
                    if field.stringValue().to_string() != val {
                        let s = NSString::from_str(val);
                        field.setStringValue(&s);
                    }
                    if st.focused_input.get() == Some(node.id) {
                        if let Some(layer) = field.layer() {
                            let focus_c = cg_color([0.48, 0.85, 0.56, 0.95]);
                            layer.setBorderColor(Some(&focus_c));
                        }
                    }
                }
                if on_root {
                    interactive.push((
                        CGRect::new(
                            CGPoint::new(
                                CGFloat::from(node.frame[0]),
                                CGFloat::from(node.frame[1]),
                            ),
                            CGSize::new(CGFloat::from(node.frame[2]), CGFloat::from(node.frame[3])),
                        ),
                        true,
                        view.clone(),
                    ));
                }
            }
            PaintKind::Button => {
                apply_layer_style(&view, node);
                if let Ok(btn) = view.clone().downcast::<ExactHudButtonView>() {
                    btn.ivars().base_opacity.set(node.opacity);
                    btn.ivars().base_bg.set(node.bg);
                    btn.refresh_highlight();
                }
                if on_root {
                    interactive.push((
                        CGRect::new(
                            CGPoint::new(
                                CGFloat::from(node.frame[0]),
                                CGFloat::from(node.frame[1]),
                            ),
                            CGSize::new(CGFloat::from(node.frame[2]), CGFloat::from(node.frame[3])),
                        ),
                        false,
                        view.clone(),
                    ));
                }
            }
            PaintKind::Box => {
                apply_layer_style(&view, node);
                if on_root
                    && !node.pointer_events_none
                    && (node.bg.is_some() || node.border_color.is_some())
                {
                    interactive.push((
                        CGRect::new(
                            CGPoint::new(
                                CGFloat::from(node.frame[0]),
                                CGFloat::from(node.frame[1]),
                            ),
                            CGSize::new(CGFloat::from(node.frame[2]), CGFloat::from(node.frame[3])),
                        ),
                        false,
                        view.clone(),
                    ));
                }
            }
            PaintKind::Canvas => {}
        }

        if let Some(pid) = node.scroll_parent {
            scroll_orders.entry(pid).or_default().push(view);
        } else {
            root_order.push(view);
        }
    }

    let stale: Vec<ViewId> = st
        .views
        .keys()
        .copied()
        .filter(|id| !alive.contains(id))
        .collect();
    for id in stale {
        if st.focused_input.get() == Some(id) {
            st.focused_input.set(None);
            if let Some(win) = root.window() {
                win.makeFirstResponder(None);
            }
        }
        if let Some(v) = st.views.remove(&id) {
            v.removeFromSuperview();
        }
        st.scroll_docs.remove(&id);
        st.kinds.remove(&id);
    }

    for v in &root_order {
        root.addSubview(v);
    }
    for (pid, children) in &scroll_orders {
        if let Some(doc) = st.scroll_docs.get(pid) {
            for v in children {
                doc.addSubview(v);
            }
        }
    }
    *root.ivars().interactive.borrow_mut() = interactive;

    CATransaction::commit();
}

/// Reusable AppKit Contract UI overlay mounted over any Direct Metal game window.
pub struct AppKitContractOverlay {
    shared: Rc<RefCell<SharedState>>,
}

impl AppKitContractOverlay {
    /// Compiles and boots `contract_source` bound to `surface_name` and `command_topic`.
    pub fn new(
        surface_name: impl Into<String>,
        command_topic: impl Into<String>,
        contract_source: &str,
    ) -> Result<Self, String> {
        let session = ContractSession::boot(
            surface_name,
            contract_source,
            Box::new(AppKitTextMeasurer),
            [1200.0, 760.0],
        )?;
        Ok(Self {
            shared: Rc::new(RefCell::new(SharedState {
                command_topic: command_topic.into(),
                session,
                post: None,
                root: None,
                views: HashMap::new(),
                scroll_docs: HashMap::new(),
                kinds: HashMap::new(),
                focused_input: Cell::new(None),
                watch: None,
            })),
        })
    }

    /// Watches `path` for on-disk edits and hot-reloads the Contract UI in place
    /// without restarting the underlying 3D Metal world.
    pub fn with_hot_reload(self, path: PathBuf) -> Self {
        let mtime = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok());
        self.shared.borrow_mut().watch = Some(HotReloadWatch {
            path,
            last_mtime: mtime,
            last_check: Instant::now(),
        });
        self
    }

    fn poll_hot_reload(&self) -> bool {
        let maybe_source = {
            let mut st = self.shared.borrow_mut();
            let Some(watch) = st.watch.as_mut() else {
                return false;
            };
            if watch.last_check.elapsed() < Duration::from_millis(200) {
                return false;
            }
            watch.last_check = Instant::now();
            let mtime = std::fs::metadata(&watch.path)
                .ok()
                .and_then(|m| m.modified().ok());
            if mtime == watch.last_mtime {
                return false;
            }
            watch.last_mtime = mtime;
            std::fs::read_to_string(&watch.path).ok()
        };
        let Some(source) = maybe_source else {
            return false;
        };
        let mut st = self.shared.borrow_mut();
        match st.session.reload(&source, Box::new(AppKitTextMeasurer)) {
            Ok(()) => {
                // Retire previous AppKit views so ViewIds from the fresh Runner recreate cleanly.
                st.focused_input.set(None);
                for (_, v) in st.views.drain() {
                    v.removeFromSuperview();
                }
                st.scroll_docs.clear();
                st.kinds.clear();
                eprintln!("exact-game-ui: hot-reloaded Contract HUD");
                true
            }
            Err(err) => {
                eprintln!("exact-game-ui: hot-reload refused (keeping previous HUD): {err}");
                false
            }
        }
    }

    /// Renders `states` (each `(name, optional_button_test_id_to_press)`) of this
    /// AppKit Contract UI to PNGs in `out_dir` and checks every `ExactHudLabel`
    /// against `NSTextField::fittingSize`.
    pub fn audit_hud_pngs(
        &self,
        json: &str,
        viewport: [f32; 2],
        backdrop: [f32; 4],
        states: &[(&str, Option<&str>)],
        out_dir: &Path,
    ) -> Result<Vec<AuditReport>, String> {
        use objc2_app_kit::{NSApplication, NSBitmapImageFileType};
        use objc2_foundation::NSDictionary;

        let mtm = MainThreadMarker::new().ok_or("must run on main thread")?;
        let _app = NSApplication::sharedApplication(mtm);
        std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;

        let bounds = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(CGFloat::from(viewport[0]), CGFloat::from(viewport[1])),
        );
        let root = ExactHudRootView::new(mtm, bounds);
        if let Some(layer) = root.layer() {
            let bg = cg_color(backdrop);
            layer.setBackgroundColor(Some(&bg));
        }
        {
            let mut st = self.shared.borrow_mut();
            st.root = Some(root.clone());
            st.session.set_viewport(viewport[0], viewport[1]);
            st.session.set_world_record(json)?;
        }

        let mut reports = Vec::with_capacity(states.len());
        for &(name, press_test_id) in states {
            if let Some(test_id) = press_test_id {
                let target = {
                    let mut st = self.shared.borrow_mut();
                    let nodes = st.session.layout()?;
                    nodes
                        .into_iter()
                        .find(|n| n.test_id.as_deref() == Some(test_id))
                        .map(|n| n.id)
                        .ok_or_else(|| format!("missing testId={test_id}"))?
                };
                handle_button_press(&self.shared, target);
            } else {
                sync_views(&self.shared);
            }

            let (views, truncated) = {
                let st = self.shared.borrow();
                let mut truncated = 0usize;
                for (&id, view) in &st.views {
                    if let Ok(lbl) = view.clone().downcast::<ExactHudLabel>() {
                        let fit: NSSize = unsafe { msg_send![&lbl, fittingSize] };
                        let fr = lbl.frame();
                        let s = lbl.stringValue().to_string();
                        if fit.width > fr.size.width + 0.5 || fit.height > fr.size.height + 0.5 {
                            truncated += 1;
                            println!(
                                "  [TRUNC {name}] id={id:?} text={s:?} frame=({:.1}x{:.1}) fit=({:.1}x{:.1})",
                                fr.size.width, fr.size.height, fit.width, fit.height
                            );
                        }
                    }
                }
                (st.views.len(), truncated)
            };

            let Some(rep) = root.bitmapImageRepForCachingDisplayInRect(bounds) else {
                return Err("bitmapImageRepForCachingDisplayInRect returned nil".into());
            };
            root.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
            let empty_props: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
            let data = unsafe {
                rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props)
            }
            .ok_or("PNG representation returned nil")?;
            let path = out_dir.join(format!("{name}.png"));
            std::fs::write(&path, data.to_vec()).map_err(|e| e.to_string())?;
            println!("[AUDIT {name}] views={views} truncated_labels={truncated}");
            println!("wrote {}", path.display());
            reports.push(AuditReport {
                name: name.to_string(),
                views,
                truncated_labels: truncated,
                png_path: path,
            });
        }
        Ok(reports)
    }
}

impl Overlay for AppKitContractOverlay {
    fn attach(&mut self, window: Arc<Window>, post: PostFn) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        // SAFETY: winit guarantees `ns_view` is a live `NSView` on the main thread.
        let host_view: &NSView = unsafe { &*(appkit.ns_view.as_ptr() as *const NSView) };
        host_view.setWantsLayer(true);
        let bounds = host_view.bounds();
        let root = ExactHudRootView::new(mtm, bounds);
        host_view.addSubview(&root);

        {
            let mut st = self.shared.borrow_mut();
            st.post = Some(post);
            st.root = Some(root);
            st.session
                .set_viewport(bounds.size.width as f32, bounds.size.height as f32);
        }
        sync_views(&self.shared);
    }

    fn resize(&mut self, points: [f32; 2], _scale: f64) {
        self.poll_hot_reload();
        {
            let mut st = self.shared.borrow_mut();
            st.session.set_viewport(points[0], points[1]);
            if let Some(root) = st.root.as_ref() {
                root.setFrame(NSRect::new(
                    NSPoint::new(0.0, 0.0),
                    NSSize::new(CGFloat::from(points[0]), CGFloat::from(points[1])),
                ));
            }
        }
        sync_views(&self.shared);
    }

    fn record(&mut self, json: &str) {
        let reloaded = self.poll_hot_reload();
        let changed = {
            let mut st = self.shared.borrow_mut();
            match st.session.set_world_record(json) {
                Ok(changed) => changed,
                Err(err) => {
                    eprintln!("contract surface record error: {err}");
                    false
                }
            }
        };
        if reloaded || changed {
            sync_views(&self.shared);
        }
    }

    fn captures_keyboard(&self) -> bool {
        self.shared.borrow().focused_input.get().is_some()
    }

    fn detach(&mut self) {
        let mut st = self.shared.borrow_mut();
        st.post = None;
        st.focused_input.set(None);
        for (_, v) in st.views.drain() {
            v.removeFromSuperview();
        }
        st.scroll_docs.clear();
        st.kinds.clear();
        if let Some(root) = st.root.take() {
            root.removeFromSuperview();
        }
    }
}
