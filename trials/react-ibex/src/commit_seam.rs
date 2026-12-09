//! Direct zero-JSON `__exact_commit` host decoder over `ibex3`'s heap cage.
//!
//! Replaces `JSON.stringify(pendingOps)` in JS + `serde_json::from_str` in Rust with:
//! 1. A flat, reused JS op stream (`[OP_CREATE, id, tag, style, meta, text, OP_APPEND, ...]`),
//!    eliminating per-op wrapper object allocations and JSON string allocation.
//! 2. Direct `ShapeId`-cached slot extraction on `StyleInput` and `HostMeta` objects
//!    via `ibex_vm::object::read_own_slot` and direct heap string reads.

use crate::style::{DimInput, FontWeightInput, StyleInput};
use crate::tree::{HostMeta, HostOp};
use ibex_heap::{CellHeader, CellKind};
use ibex_value::{HeapPtr32, Value as JsValue};
use ibex_vm::object::{array_get, array_len, read_own_slot};
use ibex_vm::shape::{PROP_ACCESSOR, PROP_ENUMERABLE};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::Vm;
use std::collections::HashMap;

pub const OP_CREATE: u32 = 0;
pub const OP_STYLE: u32 = 1;
pub const OP_PROPS: u32 = 2;
pub const OP_TEXT: u32 = 3;
pub const OP_APPEND: u32 = 4;
pub const OP_INSERT_BEFORE: u32 = 5;
pub const OP_REMOVE: u32 = 6;
pub const OP_SET_ROOT: u32 = 7;

#[derive(Copy, Clone, Debug)]
enum StyleField {
    Display,
    Position,
    Top,
    Right,
    Bottom,
    Left,
    ZIndex,
    FlexDirection,
    FlexWrap,
    AlignItems,
    AlignSelf,
    JustifyContent,
    FlexGrow,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    Padding,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    Margin,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    Gap,
    RowGap,
    ColumnGap,
    BackgroundColor,
    BorderColor,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    BorderWidth,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    BorderStyle,
    BorderRadius,
    Color,
    FontSize,
    FontWeight,
    FontStyle,
    FontFamily,
    TextDecorationLine,
    TextAlign,
    Opacity,
    TranslateX,
    TranslateY,
    ScaleX,
    ScaleY,
    RotateDeg,
    ShadowColor,
    ShadowOpacity,
    ShadowRadius,
    ShadowOffsetX,
    ShadowOffsetY,
    Elevation,
}

#[derive(Copy, Clone, Debug)]
enum MetaField {
    TestId,
    Role,
    Label,
    Placeholder,
    Value,
    Level,
    Disabled,
    Pressable,
    Editable,
    ImageUri,
    ResizeMode,
    TintColor,
    IsModal,
    IsSwitch,
    SwitchOn,
    TrackColorOn,
    TrackColorOff,
    ThumbColor,
    IsSpinner,
    SpinnerColor,
    IsHorizontal,
    NumberOfLines,
    HasOnLayout,
}

fn match_style_field(name: &str) -> Option<StyleField> {
    use StyleField::*;
    Some(match name {
        "display" => Display,
        "position" => Position,
        "top" => Top,
        "right" => Right,
        "bottom" => Bottom,
        "left" => Left,
        "zIndex" => ZIndex,
        "flexDirection" => FlexDirection,
        "flexWrap" => FlexWrap,
        "alignItems" => AlignItems,
        "alignSelf" => AlignSelf,
        "justifyContent" => JustifyContent,
        "flexGrow" => FlexGrow,
        "width" => Width,
        "height" => Height,
        "minWidth" => MinWidth,
        "minHeight" => MinHeight,
        "maxWidth" => MaxWidth,
        "maxHeight" => MaxHeight,
        "padding" => Padding,
        "paddingTop" => PaddingTop,
        "paddingRight" => PaddingRight,
        "paddingBottom" => PaddingBottom,
        "paddingLeft" => PaddingLeft,
        "margin" => Margin,
        "marginTop" => MarginTop,
        "marginRight" => MarginRight,
        "marginBottom" => MarginBottom,
        "marginLeft" => MarginLeft,
        "gap" => Gap,
        "rowGap" => RowGap,
        "columnGap" => ColumnGap,
        "backgroundColor" => BackgroundColor,
        "borderColor" => BorderColor,
        "borderTopColor" => BorderTopColor,
        "borderRightColor" => BorderRightColor,
        "borderBottomColor" => BorderBottomColor,
        "borderLeftColor" => BorderLeftColor,
        "borderWidth" => BorderWidth,
        "borderTopWidth" => BorderTopWidth,
        "borderRightWidth" => BorderRightWidth,
        "borderBottomWidth" => BorderBottomWidth,
        "borderLeftWidth" => BorderLeftWidth,
        "borderStyle" => BorderStyle,
        "borderRadius" => BorderRadius,
        "color" => Color,
        "fontSize" => FontSize,
        "fontWeight" => FontWeight,
        "fontStyle" => FontStyle,
        "fontFamily" => FontFamily,
        "textDecorationLine" => TextDecorationLine,
        "textAlign" => TextAlign,
        "opacity" => Opacity,
        "translateX" => TranslateX,
        "translateY" => TranslateY,
        "scaleX" => ScaleX,
        "scaleY" => ScaleY,
        "rotateDeg" => RotateDeg,
        "shadowColor" => ShadowColor,
        "shadowOpacity" => ShadowOpacity,
        "shadowRadius" => ShadowRadius,
        "shadowOffsetX" => ShadowOffsetX,
        "shadowOffsetY" => ShadowOffsetY,
        "elevation" => Elevation,
        _ => return None,
    })
}

fn match_meta_field(name: &str) -> Option<MetaField> {
    use MetaField::*;
    Some(match name {
        "testId" => TestId,
        "role" => Role,
        "label" => Label,
        "placeholder" => Placeholder,
        "value" => Value,
        "level" => Level,
        "disabled" => Disabled,
        "pressable" => Pressable,
        "editable" => Editable,
        "imageUri" => ImageUri,
        "resizeMode" => ResizeMode,
        "tintColor" => TintColor,
        "isModal" => IsModal,
        "isSwitch" => IsSwitch,
        "switchOn" => SwitchOn,
        "trackColorOn" => TrackColorOn,
        "trackColorOff" => TrackColorOff,
        "thumbColor" => ThumbColor,
        "isSpinner" => IsSpinner,
        "spinnerColor" => SpinnerColor,
        "isHorizontal" => IsHorizontal,
        "numberOfLines" => NumberOfLines,
        "hasOnLayout" => HasOnLayout,
        _ => return None,
    })
}

/// Per-VM `ShapeId`-cached decoder turning flat JS commit arrays straight into `Vec<HostOp>`.
///
/// Sound for a single VM realm lifetime because non-dict `ShapeId`s are monotonic and never
/// recycled (dict shapes bypass the cache). Clear or recreate if the realm is ever rewound.
#[derive(Default)]
pub struct CommitDecoder {
    style_shapes: HashMap<u32, Box<[(StyleField, u32)]>>,
    meta_shapes: HashMap<u32, Box<[(MetaField, u32)]>>,
}

#[inline]
fn js_as_u32(v: JsValue) -> Option<u32> {
    let n = v.as_f64()?;
    if n.is_finite() && n >= 0.0 && n <= u32::MAX as f64 {
        Some(n as u32)
    } else {
        None
    }
}

#[inline]
fn js_as_f32(v: JsValue) -> Option<f32> {
    let n = v.as_f64()?;
    if n.is_finite() {
        Some(n as f32)
    } else {
        None
    }
}

#[inline]
fn js_as_i32(v: JsValue) -> Option<i32> {
    let n = v.as_f64()?;
    if n.is_finite() {
        Some(n.round() as i32)
    } else {
        None
    }
}

#[inline]
fn js_as_string(vm: &Vm, v: JsValue) -> Option<String> {
    let ptr = v.as_ptr().filter(|_| v.is_string())?;
    // SAFETY: `ptr` is verified as a live string cell inside `vm.heap`.
    Some(unsafe { heap_string_to_rust(&vm.heap, ptr) })
}

#[inline]
fn js_as_dim(vm: &Vm, v: JsValue) -> Option<DimInput> {
    if let Some(f) = js_as_f32(v) {
        return Some(DimInput::Number(f));
    }
    js_as_string(vm, v).map(DimInput::Text)
}

#[inline]
fn js_as_font_weight(vm: &Vm, v: JsValue) -> Option<FontWeightInput> {
    if let Some(n) = js_as_u32(v) {
        return Some(FontWeightInput::Number(n.min(u16::MAX as u32) as u16));
    }
    js_as_string(vm, v).map(FontWeightInput::Text)
}

#[inline]
fn apply_style_field(vm: &Vm, out: &mut StyleInput, field: StyleField, v: JsValue) {
    if v.is_null() || v.is_undefined() || v.is_empty() {
        return;
    }
    use StyleField::*;
    match field {
        Display => out.display = js_as_string(vm, v),
        Position => out.position = js_as_string(vm, v),
        Top => out.top = js_as_dim(vm, v),
        Right => out.right = js_as_dim(vm, v),
        Bottom => out.bottom = js_as_dim(vm, v),
        Left => out.left = js_as_dim(vm, v),
        ZIndex => out.z_index = js_as_i32(v),
        FlexDirection => out.flex_direction = js_as_string(vm, v),
        FlexWrap => out.flex_wrap = js_as_string(vm, v),
        AlignItems => out.align_items = js_as_string(vm, v),
        AlignSelf => out.align_self = js_as_string(vm, v),
        JustifyContent => out.justify_content = js_as_string(vm, v),
        FlexGrow => out.flex_grow = js_as_f32(v),
        Width => out.width = js_as_dim(vm, v),
        Height => out.height = js_as_dim(vm, v),
        MinWidth => out.min_width = js_as_dim(vm, v),
        MinHeight => out.min_height = js_as_dim(vm, v),
        MaxWidth => out.max_width = js_as_dim(vm, v),
        MaxHeight => out.max_height = js_as_dim(vm, v),
        Padding => out.padding = js_as_f32(v),
        PaddingTop => out.padding_top = js_as_f32(v),
        PaddingRight => out.padding_right = js_as_f32(v),
        PaddingBottom => out.padding_bottom = js_as_f32(v),
        PaddingLeft => out.padding_left = js_as_f32(v),
        Margin => out.margin = js_as_f32(v),
        MarginTop => out.margin_top = js_as_f32(v),
        MarginRight => out.margin_right = js_as_f32(v),
        MarginBottom => out.margin_bottom = js_as_f32(v),
        MarginLeft => out.margin_left = js_as_f32(v),
        Gap => out.gap = js_as_f32(v),
        RowGap => out.row_gap = js_as_f32(v),
        ColumnGap => out.column_gap = js_as_f32(v),
        BackgroundColor => out.background_color = js_as_string(vm, v),
        BorderColor => out.border_color = js_as_string(vm, v),
        BorderTopColor => out.border_top_color = js_as_string(vm, v),
        BorderRightColor => out.border_right_color = js_as_string(vm, v),
        BorderBottomColor => out.border_bottom_color = js_as_string(vm, v),
        BorderLeftColor => out.border_left_color = js_as_string(vm, v),
        BorderWidth => out.border_width = js_as_f32(v),
        BorderTopWidth => out.border_top_width = js_as_f32(v),
        BorderRightWidth => out.border_right_width = js_as_f32(v),
        BorderBottomWidth => out.border_bottom_width = js_as_f32(v),
        BorderLeftWidth => out.border_left_width = js_as_f32(v),
        BorderStyle => out.border_style = js_as_string(vm, v),
        BorderRadius => out.border_radius = js_as_f32(v),
        Color => out.color = js_as_string(vm, v),
        FontSize => out.font_size = js_as_f32(v),
        FontWeight => out.font_weight = js_as_font_weight(vm, v),
        FontStyle => out.font_style = js_as_string(vm, v),
        FontFamily => out.font_family = js_as_string(vm, v),
        TextDecorationLine => out.text_decoration_line = js_as_string(vm, v),
        TextAlign => out.text_align = js_as_string(vm, v),
        Opacity => out.opacity = js_as_f32(v),
        TranslateX => out.translate_x = js_as_f32(v),
        TranslateY => out.translate_y = js_as_f32(v),
        ScaleX => out.scale_x = js_as_f32(v),
        ScaleY => out.scale_y = js_as_f32(v),
        RotateDeg => out.rotate_deg = js_as_f32(v),
        ShadowColor => out.shadow_color = js_as_string(vm, v),
        ShadowOpacity => out.shadow_opacity = js_as_f32(v),
        ShadowRadius => out.shadow_radius = js_as_f32(v),
        ShadowOffsetX => out.shadow_offset_x = js_as_f32(v),
        ShadowOffsetY => out.shadow_offset_y = js_as_f32(v),
        Elevation => out.elevation = js_as_f32(v),
    }
}

#[inline]
fn apply_meta_field(vm: &Vm, out: &mut HostMeta, field: MetaField, v: JsValue) {
    if v.is_null() || v.is_undefined() || v.is_empty() {
        return;
    }
    use MetaField::*;
    match field {
        TestId => out.test_id = js_as_string(vm, v),
        Role => out.role = js_as_string(vm, v),
        Label => out.label = js_as_string(vm, v),
        Placeholder => out.placeholder = js_as_string(vm, v),
        Value => out.value = js_as_string(vm, v),
        Level => out.level = js_as_u32(v),
        Disabled => out.disabled = v.as_bool(),
        Pressable => out.pressable = v.as_bool(),
        Editable => out.editable = v.as_bool(),
        ImageUri => out.image_uri = js_as_string(vm, v),
        ResizeMode => out.resize_mode = js_as_string(vm, v),
        TintColor => out.tint_color = js_as_string(vm, v),
        IsModal => out.is_modal = v.as_bool(),
        IsSwitch => out.is_switch = v.as_bool(),
        SwitchOn => out.switch_on = v.as_bool(),
        TrackColorOn => out.track_color_on = js_as_string(vm, v),
        TrackColorOff => out.track_color_off = js_as_string(vm, v),
        ThumbColor => out.thumb_color = js_as_string(vm, v),
        IsSpinner => out.is_spinner = v.as_bool(),
        SpinnerColor => out.spinner_color = js_as_string(vm, v),
        IsHorizontal => out.is_horizontal = v.as_bool(),
        NumberOfLines => out.number_of_lines = js_as_u32(v),
        HasOnLayout => out.has_on_layout = v.as_bool(),
    }
}

impl CommitDecoder {
    fn decode_style(&mut self, vm: &mut Vm, val: JsValue) -> Option<StyleInput> {
        let ptr = val.as_ptr().filter(|_| val.is_object())?;
        // SAFETY: `ptr` is a verified object pointer in `vm.heap`.
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if hdr.kind() != Some(CellKind::Object) {
            return None;
        }
        let shape_id = hdr.extra;
        let mut out = StyleInput::default();
        if vm.shapes.is_dict(shape_id) || vm.shapes.has_accessor(shape_id) {
            for (atom, desc) in vm.shapes.own_keys_in_order(shape_id) {
                if (desc.attrs & PROP_ENUMERABLE) == 0 || (desc.attrs & PROP_ACCESSOR) != 0 {
                    continue;
                }
                if let Some(field) = match_style_field(vm.roots.atoms.get_str(atom)) {
                    let v = read_own_slot(vm, ptr, desc.slot);
                    apply_style_field(vm, &mut out, field, v);
                }
            }
            return Some(out);
        }
        let plan = self.style_shapes.entry(shape_id).or_insert_with(|| {
            let cache = vm.shapes.get_or_build_enum_cache(shape_id, &vm.roots.atoms);
            cache
                .str_keys
                .iter()
                .filter_map(|&(atom, slot)| {
                    match_style_field(vm.roots.atoms.get_str(atom)).map(|f| (f, slot))
                })
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        for &(field, slot) in plan.iter() {
            let v = read_own_slot(vm, ptr, slot);
            apply_style_field(vm, &mut out, field, v);
        }
        Some(out)
    }

    fn decode_meta(&mut self, vm: &mut Vm, val: JsValue) -> Option<HostMeta> {
        let ptr = val.as_ptr().filter(|_| val.is_object())?;
        // SAFETY: `ptr` is a verified object pointer in `vm.heap`.
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if hdr.kind() != Some(CellKind::Object) {
            return None;
        }
        let shape_id = hdr.extra;
        let mut out = HostMeta::default();
        if vm.shapes.is_dict(shape_id) || vm.shapes.has_accessor(shape_id) {
            for (atom, desc) in vm.shapes.own_keys_in_order(shape_id) {
                if (desc.attrs & PROP_ENUMERABLE) == 0 || (desc.attrs & PROP_ACCESSOR) != 0 {
                    continue;
                }
                if let Some(field) = match_meta_field(vm.roots.atoms.get_str(atom)) {
                    let v = read_own_slot(vm, ptr, desc.slot);
                    apply_meta_field(vm, &mut out, field, v);
                }
            }
            return Some(out);
        }
        let plan = self.meta_shapes.entry(shape_id).or_insert_with(|| {
            let cache = vm.shapes.get_or_build_enum_cache(shape_id, &vm.roots.atoms);
            cache
                .str_keys
                .iter()
                .filter_map(|&(atom, slot)| {
                    match_meta_field(vm.roots.atoms.get_str(atom)).map(|f| (f, slot))
                })
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        for &(field, slot) in plan.iter() {
            let v = read_own_slot(vm, ptr, slot);
            apply_meta_field(vm, &mut out, field, v);
        }
        Some(out)
    }

    /// Decode a flat JS op array directly out of `vm.heap` without JSON serialization.
    pub fn decode_flat_array(
        &mut self,
        vm: &mut Vm,
        arr_ptr: HeapPtr32,
    ) -> Result<Vec<HostOp>, String> {
        // SAFETY: `arr_ptr` is a verified object pointer in `vm.heap`.
        let hdr = unsafe { *(vm.heap.ptr_to_raw(arr_ptr) as *const CellHeader) };
        if hdr.kind() != Some(CellKind::Array) {
            return Err("commit payload must be a flat JS Array".to_string());
        }
        let len = array_len(vm, arr_ptr);
        let mut ops = Vec::with_capacity(len / 3 + 1);
        let mut i = 0usize;
        while i < len {
            let code = js_as_u32(array_get(vm, arr_ptr, i))
                .ok_or_else(|| format!("invalid op code at index {i}"))?;
            i += 1;
            match code {
                OP_CREATE => {
                    if i + 5 > len {
                        return Err("truncated OP_CREATE".to_string());
                    }
                    let id = js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_CREATE missing id")?;
                    let tag = js_as_string(vm, array_get(vm, arr_ptr, i + 1))
                        .unwrap_or_else(|| "box".to_string());
                    let style_val = array_get(vm, arr_ptr, i + 2);
                    let meta_val = array_get(vm, arr_ptr, i + 3);
                    let text_val = array_get(vm, arr_ptr, i + 4);
                    let style = self.decode_style(vm, style_val);
                    let meta = self.decode_meta(vm, meta_val);
                    let text = js_as_string(vm, text_val);
                    i += 5;
                    ops.push(HostOp::Create {
                        id,
                        tag,
                        style,
                        meta,
                        text,
                    });
                }
                OP_STYLE => {
                    if i + 2 > len {
                        return Err("truncated OP_STYLE".to_string());
                    }
                    let id = js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_STYLE missing id")?;
                    let style_val = array_get(vm, arr_ptr, i + 1);
                    let style = self.decode_style(vm, style_val);
                    i += 2;
                    ops.push(HostOp::Style { id, style });
                }
                OP_PROPS => {
                    if i + 2 > len {
                        return Err("truncated OP_PROPS".to_string());
                    }
                    let id = js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_PROPS missing id")?;
                    let meta_val = array_get(vm, arr_ptr, i + 1);
                    let meta = self.decode_meta(vm, meta_val);
                    i += 2;
                    ops.push(HostOp::Props { id, meta });
                }
                OP_TEXT => {
                    if i + 2 > len {
                        return Err("truncated OP_TEXT".to_string());
                    }
                    let id = js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_TEXT missing id")?;
                    let text = js_as_string(vm, array_get(vm, arr_ptr, i + 1)).unwrap_or_default();
                    i += 2;
                    ops.push(HostOp::Text { id, text });
                }
                OP_APPEND => {
                    if i + 2 > len {
                        return Err("truncated OP_APPEND".to_string());
                    }
                    let parent =
                        js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_APPEND missing parent")?;
                    let child = js_as_u32(array_get(vm, arr_ptr, i + 1))
                        .ok_or("OP_APPEND missing child")?;
                    i += 2;
                    ops.push(HostOp::Append { parent, child });
                }
                OP_INSERT_BEFORE => {
                    if i + 3 > len {
                        return Err("truncated OP_INSERT_BEFORE".to_string());
                    }
                    let parent = js_as_u32(array_get(vm, arr_ptr, i))
                        .ok_or("OP_INSERT_BEFORE missing parent")?;
                    let child = js_as_u32(array_get(vm, arr_ptr, i + 1))
                        .ok_or("OP_INSERT_BEFORE missing child")?;
                    let before = js_as_u32(array_get(vm, arr_ptr, i + 2))
                        .ok_or("OP_INSERT_BEFORE missing before")?;
                    i += 3;
                    ops.push(HostOp::InsertBefore {
                        parent,
                        child,
                        before,
                    });
                }
                OP_REMOVE => {
                    if i + 1 > len {
                        return Err("truncated OP_REMOVE".to_string());
                    }
                    let id = js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_REMOVE missing id")?;
                    i += 1;
                    ops.push(HostOp::Remove { id });
                }
                OP_SET_ROOT => {
                    if i + 1 > len {
                        return Err("truncated OP_SET_ROOT".to_string());
                    }
                    let id =
                        js_as_u32(array_get(vm, arr_ptr, i)).ok_or("OP_SET_ROOT missing id")?;
                    i += 1;
                    ops.push(HostOp::SetRoot { id });
                }
                other => return Err(format!("unknown commit op code {other}")),
            }
        }
        Ok(ops)
    }
}

#[cfg(all(test, feature = "host-compilers"))]
mod tests {
    use super::*;
    use ibex_compile::{compile_module_with_exports, CompileOptions};
    use ibex_vm::{CapSlot, VmConfig};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    #[test]
    fn direct_commit_seam_vs_json_microbench() {
        let js = r##"
const rows = 500;
export function runJson() {
  const ops = [];
  for (let i = 0; i < rows; i++) {
    const base = i * 3 + 1;
    ops.push({ op: "create", id: base, tag: "box", style: { display: "flex", flexDirection: "row", padding: 12, backgroundColor: "#ffffff", borderRadius: 8 }, meta: { testId: "row-" + i }, text: null });
    ops.push({ op: "create", id: base + 1, tag: "text", style: { fontSize: 15, color: "#111827", fontWeight: 600 }, meta: null, text: "Item " + i });
    ops.push({ op: "append", parent: base, child: base + 1 });
    ops.push({ op: "create", id: base + 2, tag: "pressable", style: { paddingLeft: 12, paddingRight: 12, backgroundColor: "#2563eb", borderRadius: 6 }, meta: { testId: "btn-" + i, pressable: true }, text: "Bump" });
    ops.push({ op: "append", parent: base, child: base + 2 });
    ops.push({ op: "append", parent: 0, child: base });
  }
  __bench_commit(JSON.stringify(ops));
}

const flat = [];
export function runDirect() {
  for (let i = 0; i < rows; i++) {
    const base = i * 3 + 1;
    flat.push(0, base, "box", { display: "flex", flexDirection: "row", padding: 12, backgroundColor: "#ffffff", borderRadius: 8 }, { testId: "row-" + i }, null);
    flat.push(0, base + 1, "text", { fontSize: 15, color: "#111827", fontWeight: 600 }, null, "Item " + i);
    flat.push(4, base, base + 1);
    flat.push(0, base + 2, "pressable", { paddingLeft: 12, paddingRight: 12, backgroundColor: "#2563eb", borderRadius: 6 }, { testId: "btn-" + i, pressable: true }, "Bump");
    flat.push(4, base, base + 2);
    flat.push(4, 0, base);
  }
  __bench_commit(flat);
  flat.length = 0;
}
"##;
        let opts = CompileOptions {
            is_typescript: false,
            filename: "commit_bench.mjs".to_string(),
            return_module_namespace: true,
            ..CompileOptions::default()
        };
        let ibc = compile_module_with_exports(js, &opts).expect("compile");

        let run_case = |fn_name: &str| -> (f64, u64, usize) {
            let mut vm = Vm::new(VmConfig {
                max_heap_bytes: 64 * 1024 * 1024,
                fuel_budget: u64::MAX,
                lockdown: false,
                ..VmConfig::default()
            })
            .expect("vm");
            let count = Rc::new(RefCell::new(0usize));
            let count_cb = count.clone();
            let decoder = RefCell::new(CommitDecoder::default());
            let cb = Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let val = args[0];
                let ops = if let Some(ptr) = val.as_ptr().filter(|_| val.is_object()) {
                    decoder.borrow_mut().decode_flat_array(vm, ptr).unwrap()
                } else {
                    let ptr = val.as_ptr().unwrap();
                    let s = unsafe { heap_string_to_rust(&vm.heap, ptr) };
                    serde_json::from_str::<Vec<HostOp>>(&s).unwrap()
                };
                *count_cb.borrow_mut() = ops.len();
                Ok(JsValue::TRUE)
            });
            let (cap, _) = vm.mint_host_cap("__bench_commit", cb).unwrap();
            let r = vm.push_root(cap);
            let live = vm.root_at(r);
            vm.set_global("__bench_commit", live).unwrap();
            vm.pop_roots(r);

            let exports = vm.run_module(ibc.clone()).unwrap();
            let ex_r = vm.push_root(exports);
            let atom = vm.roots.atoms.intern(fn_name);
            let ex_val = vm.root_at(ex_r);
            let func = ibex_vm::object::get_prop_result(&mut vm, ex_val, atom, None).unwrap();
            let f_r = vm.push_root(func);

            // Warmup
            for _ in 0..3 {
                let f = vm.root_at(f_r);
                vm.call_value(f, JsValue::UNDEFINED, &[]).unwrap();
            }
            let gc_before = vm.heap_stats().minor_gc_count;
            let mut times = Vec::with_capacity(20);
            for _ in 0..20 {
                let t = Instant::now();
                let f = vm.root_at(f_r);
                vm.call_value(f, JsValue::UNDEFINED, &[]).unwrap();
                times.push(t.elapsed().as_secs_f64() * 1e6);
            }
            let gc_delta = vm.heap_stats().minor_gc_count - gc_before;
            times.sort_by(|a, b| a.total_cmp(b));
            let med = times[times.len() / 2];
            let ops_n = *count.borrow();
            (med, gc_delta, ops_n)
        };

        let (json_us, json_gc, json_ops) = run_case("runJson");
        let (direct_us, direct_gc, direct_ops) = run_case("runDirect");
        assert_eq!(json_ops, 3000);
        assert_eq!(direct_ops, 3000);
        eprintln!(
            "ISOLATED 3000-OP COMMIT (500 rows, median of 20 runs):\n  JSON.stringify + serde_json: {:.1} us (minor_gcs={})\n  Direct Flat Array + ShapeId: {:.1} us (minor_gcs={})\n  Speedup: {:.2}x",
            json_us,
            json_gc,
            direct_us,
            direct_gc,
            json_us / direct_us
        );
    }

    #[test]
    fn direct_commit_decoder_matches_json_for_all_ops_and_rejects_non_array() {
        let js = r##"
export function buildJson() {
  return JSON.stringify([
    { op: "create", id: 1, tag: "box", style: { display: "flex", flexDirection: "row", padding: 12, width: "100%", backgroundColor: "#ffffff", fontWeight: 600, opacity: 0.75 }, meta: { testId: "root", pressable: true, numberOfLines: 2 }, text: null },
    { op: "style", id: 1, style: { borderRadius: 8, zIndex: -3 } },
    { op: "props", id: 1, meta: { label: "Hello", disabled: false } },
    { op: "text", id: 1, text: "Updated" },
    { op: "append", parent: 1, child: 2 },
    { op: "insertBefore", parent: 1, child: 3, before: 2 },
    { op: "remove", id: 2 },
    { op: "setRoot", id: 1 },
  ]);
}
export function buildFlat() {
  const s1 = { display: "flex", flexDirection: "row", padding: 12, width: "100%", backgroundColor: "#ffffff", fontWeight: 600, opacity: 0.75 };
  Object.defineProperty(s1, "color", { get() { return "#000000"; }, enumerable: true });
  return [
    0, 1, "box", s1, { testId: "root", pressable: true, numberOfLines: 2 }, null,
    1, 1, { borderRadius: 8, zIndex: -3 },
    2, 1, { label: "Hello", disabled: false },
    3, 1, "Updated",
    4, 1, 2,
    5, 1, 3, 2,
    6, 2,
    7, 1,
  ];
}
export function buildNonArray() { return { notAnArray: true }; }
"##;
        let opts = CompileOptions {
            is_typescript: false,
            filename: "parity.mjs".to_string(),
            return_module_namespace: true,
            ..CompileOptions::default()
        };
        let ibc = compile_module_with_exports(js, &opts).expect("compile");
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .expect("vm");
        let exports = vm.run_module(ibc).expect("run");
        let ex_r = vm.push_root(exports);

        let call_export = |vm: &mut Vm, name: &str| -> JsValue {
            let atom = vm.roots.atoms.intern(name);
            let ex = vm.root_at(ex_r);
            let f = ibex_vm::object::get_prop_result(vm, ex, atom, None).unwrap();
            let fr = vm.push_root(f);
            let f_live = vm.root_at(fr);
            let out = vm.call_value(f_live, JsValue::UNDEFINED, &[]).unwrap();
            vm.pop_roots(fr);
            out
        };

        let json_val = call_export(&mut vm, "buildJson");
        let json_str = unsafe { heap_string_to_rust(&vm.heap, json_val.as_ptr().unwrap()) };
        let expected: Vec<HostOp> = serde_json::from_str(&json_str).expect("serde");

        let flat_val = call_export(&mut vm, "buildFlat");
        let flat_r = vm.push_root(flat_val);
        let mut dec = CommitDecoder::default();
        let flat_ptr = vm.root_at(flat_r).as_ptr().unwrap();
        let actual = dec
            .decode_flat_array(&mut vm, flat_ptr)
            .expect("flat decode");
        vm.pop_roots(flat_r);
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));

        let bad_val = call_export(&mut vm, "buildNonArray");
        let bad_r = vm.push_root(bad_val);
        let bad_ptr = vm.root_at(bad_r).as_ptr().unwrap();
        let err = dec
            .decode_flat_array(&mut vm, bad_ptr)
            .expect_err("non-array object must be rejected");
        vm.pop_roots(bad_r);
        assert!(err.contains("flat JS Array"), "unexpected err: {err}");
    }
}
