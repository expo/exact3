//! Exact kernel.
//!
//! A copied-in, borrow-parsed binary command stream with transactional apply,
//! Taffy layout, and columnar binary exports:
//!
//! - **One declaration authority.** `tables/schema.json` generates every node
//!   type, prop id and kind, style row, enum vocabulary, opcode, and the schema
//!   digest a frame must carry ([`generated`]).
//! - **Typed props in a columnar arena.** Nodes are slots; attributes are
//!   columns; identity is generation-checked ([`arena`], [`id`], [`props`]).
//! - **One wire, one write path.** EXWF frames and in-process ops both enter
//!   the validate-then-apply engine; a rejection changes nothing ([`wire`],
//!   [`txn`]).
//! - **Layout proportional to change.** Per-node dirty flags, an epoch, and
//!   changed-geometry receipts ([`layout`]).
//! - **One crossing per sync.** EXNODE exports the tree as typed rows or one
//!   sectioned envelope ([`export`]).
//! - **One seam to motion.** A commit restated as what the motion engine needs
//!   to hear — new targets and `transition` rows, nothing else ([`motion`]).
//! - **Injected host services.** Text measurement is a per-kernel trait object,
//!   never a process-global callback ([`text`]).
//!
//! The crate adds no threads, links no platform libraries, and builds for
//! `wasm32-unknown-unknown`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod arena;
pub mod bars;
pub use exact_kernel_style::{clip, corner, gradient, ratio, row_json};
pub mod confirmation;
pub mod control;
pub mod control_measurement;
pub mod error;
pub mod export;
mod flow;
pub mod fragment;
pub mod generated;
pub mod grouped;
pub mod handoff;
pub mod id;
pub mod invocation;
pub mod kernel;
#[doc(hidden)]
pub use layout::engine as taffy;
pub mod layout;
pub mod motion;
pub mod node;
pub mod paint_order;
pub mod position_try;
pub mod props;
pub mod region;
mod replaced;
pub mod rows;
pub mod segmented;
pub mod selector;
mod shared_style;
pub mod sorted;
pub mod style;
pub mod svg;
pub mod text;
pub mod textflow;
pub mod time;
pub mod timeline;
pub mod transform;
pub mod txn;
pub mod wire;

pub use arena::text_style::bolder;
pub use bars::{Bar, HeaderShape, RootTabs};
pub use control::{Choice, ControlKind, PressFace, Progress, Range, RoleStep, RoleStop};
pub use control_measurement::{
    ButtonFaceStyle, ButtonFonts, ButtonImagePlacement, ButtonMeasure, ButtonMeasureRequest,
    ControlFont, ControlTextStyles, FieldChrome, FieldChromeRequest, FieldKind,
};
pub use error::{
    ApplyError, DecodeError, KernelError, LayoutError, StyleDomainError, StyleValueError,
};
pub use generated::*;
pub use grouped::{
    Accessory, GroupedList, GroupedMargins, GroupedRow, GroupedSection, GroupedSeparator, TextFont,
    TextLook,
};
pub use handoff::Handoff;
pub use id::{AxisOffer, Frame, NodeFlags, NodeKey, Offer, ViewId};
pub use invocation::Invocation;
pub use kernel::{
    credited_edges, BlockAxis, BlockMeasure, CanonicalKernel, CanonicalKernelOptions, HostBlock,
    HostCover, Kernel, NodeRef, PresentedHeight, StickyConstraint,
};
pub use layout::LayoutReceipt;
pub use motion::{motion_node, MotionSync};
pub use node::NodeFacts;
pub use props::{PropList, PropValue};
pub use replaced::{apple_symbol_name, symbol_path, symbol_path_in, Icon, SymbolPath, SymbolSet};
pub use segmented::SegmentPlace;
pub use sorted::{SortedMap, SortedSet};
pub use style::{
    link_segments, uses_env, BoxShadow, Color, ColorValue, Dimension, Edge, Env, EnvRefusal,
    GridFitContent, GridLine, GridPlacement, GridRepeat, GridRepeatCount, GridTrack,
    GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks, LineHeight, Rect, Region, RowValue,
    SegmentVar, StyleTaffy, StyleValue, TitleBarVar, Transitions, Vec2, ViewportUnit,
};
pub use text::case::link as link_text_transform;
pub use text::case::{
    linked_lowercase, linked_uppercase, lowercase_bounded, uppercase_bounded, CaseMapping,
};
pub use text::inline_box::{FontEdges, InlineBox, INLINE_BOX_TEXT};
pub use text::{
    FromStyleRows, InlineEdges, Markup, MarkupAtoms, MonospaceMeasurer, OverEdge, ParagraphStamp,
    SymbolRequest, TextEdges, TextMeasureRequest, TextMeasurer, TextMetrics, TextRun, TextStyle,
    UnderEdge,
};
pub use transform::TransformDragBinding;
#[cfg(exact_native)]
pub use txn::proposed::Proposed;
pub use txn::{CommitReceipt, Exit, MAX_DEPTH};
pub use wire::{look_rows, FrameBuilder, Op, LOOK_FOCUS_VISIBLE, LOOK_HOVER};

pub use region::{
    ContentRegion, RegionArtifact, RegionFrame, RegionInputs, RegionLayoutReceipt,
    RegionPublication, RegionSelection, RegionTextRequest, RegionTextSource, RegionTicket,
};

/// CSS authored and resolved exclusion geometry (LLP 1043.000).
pub use exact_kernel_style::ShapeOutside;
pub use crate::textflow::FlowShape;
pub use flow::FlowRefusal;

use crate::style::wide::{Colors, Settle, WideMark};

impl Colors for crate::wire::Op {
    fn colors(&self, m: &mut WideMark) {
        match self {
            crate::wire::Op::SetStyle { patch, .. } => patch.colors(m),
            crate::wire::Op::SetLooks { looks, .. } => {
                for (_, patch) in looks {
                    patch.colors(m);
                }
            }
            _ => {}
        }
    }
}

impl Colors for crate::svg::scene::ShapePaint {
    fn colors(&self, m: &mut WideMark) {
        m.color(self.color);
        if let Some(server) = &self.server {
            for s in &server.stops {
                m.color(s.color);
            }
        }
        if let Some(pattern) = &self.pattern {
            pattern.items.colors(m);
        }
    }
}

impl Colors for crate::svg::Item {
    fn colors(&self, m: &mut WideMark) {
        if let Some(mask) = &self.mask {
            mask.items.colors(m);
        }
        match &self.kind {
            crate::svg::Kind::Group(items)
            | crate::svg::Kind::Viewport {
                children: items, ..
            } => items.colors(m),
            crate::svg::Kind::Shape(s) => {
                s.fill.colors(m);
                s.stroke.colors(m);
                s.markers.colors(m);
            }
            crate::svg::Kind::Text(t) => {
                for chunk in &t.chunks {
                    for run in &chunk.runs {
                        run.fill.colors(m);
                        run.stroke.colors(m);
                    }
                }
            }
        }
    }
}

impl Colors for crate::svg::Scene {
    fn colors(&self, m: &mut WideMark) {
        self.items.colors(m);
    }
}

impl Settle for crate::svg::scene::ShapePaint {
    fn settle(&mut self) {
        self.color.settle();
        if let Some(server) = &mut self.server {
            for s in &mut server.stops {
                s.color.settle();
            }
        }
        if let Some(pattern) = &mut self.pattern {
            pattern.items.settle();
        }
    }
}

impl Settle for crate::svg::Item {
    fn settle(&mut self) {
        if let Some(mask) = &mut self.mask {
            mask.items.settle();
        }
        match &mut self.kind {
            crate::svg::Kind::Group(items)
            | crate::svg::Kind::Viewport {
                children: items, ..
            } => items.settle(),
            crate::svg::Kind::Shape(s) => {
                s.fill.settle();
                s.stroke.settle();
                s.markers.settle();
            }
            crate::svg::Kind::Text(t) => {
                for chunk in &mut t.chunks {
                    for run in &mut chunk.runs {
                        run.fill.settle();
                        run.stroke.settle();
                    }
                }
            }
        }
    }
}

impl Settle for crate::svg::Scene {
    fn settle(&mut self) {
        self.items.settle();
    }
}

pub use control::{
    resolve_focus_gaps, FocusGap, FocusHistory, FocusIdentity, FocusMembers, FocusOrder,
    FocusPolicy, FocusQuery, FormerFocusTree,
};
