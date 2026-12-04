//! Unified Contract-derived packed binary slab (`TypedSlab` / `IBSL` v1) shared
//! across native `ibex-seam`, Rust WebAssembly (`exact-js-value`), and Web JS
//! (`host/web-js/typed-slab.js`) (`LLP 1208` D6).
//!
//! Layout (little-endian, 8-byte aligned):
//! - Header (64 bytes):
//!   - `0..4`:   `magic` (`"IBSL"`, `0x4C53_4249`)
//!   - `4..8`:   `version` (`1`)
//!   - `8..16`:  `schema_id` (`u64` deterministic FNV-1a digest or explicit id)
//!   - `16..24`: `slab_id` (`u64`)
//!   - `24..28`: `row_count` (`u32`)
//!   - `28..32`: `row_stride` (`u32`, positive multiple of 8)
//!   - `32..36`: `flags` (`FLAG_ASCII_ONLY`, `FLAG_STR_OFFS_UTF16`, `FLAG_HAS_NULL_MASK`)
//!   - `36..40`: `dir_offset` (`u32`, 8-byte aligned, `>= 64`)
//!   - `40..44`: `rows_offset` (`u32`, 8-byte aligned)
//!   - `44..48`: `pool_offset` (`u32`, 8-byte aligned)
//!   - `48..52`: `pool_len` (`u32`)
//!   - `52..56`: `pool_utf16_len` (`u32`, exact UTF-16 code-unit length when `UTF16` flag set, else 0)
//!   - `56..64`: `total_bytes` (`u64`, 8-byte aligned)
//! - Row directory (`row_count * 24` bytes): `(key_hash: u64, row_rev: u64, flags: u32, reserved: u32)`.
//! - Row data (`row_count * row_stride` bytes): optional 8-byte `u64` null bitmap at offset 0
//!   (`bit i == 1` => field `i` is `null`/`None`), then fields in declared order with natural
//!   alignment (`f64`/`i64` align 8 size 8, `u32`/`bool` align 4 size 4, `str` align 4 size 8
//!   `(off: u32, len: u32)`, `unit` align 1 size 0), padded to a positive multiple of 8.
//! - String pool (`pool_offset..pool_offset + pool_len`): contiguous UTF-8 bytes, zero-padded
//!   to 8-byte alignment at `total_bytes`.

use crate::Shape;
use exact_plan::Value;
use std::rc::Rc;

/// Little-endian magic bytes `"IBSL"`.
pub const SLAB_MAGIC: u32 = 0x4C53_4249;
/// Canonical `TypedSlab` wire version.
pub const SLAB_VERSION: u32 = 1;
/// Fixed 8-byte-aligned header byte length.
pub const SLAB_HEADER_BYTES: usize = 64;
/// Fixed 8-byte-aligned row-directory entry length (`key_hash`, `row_rev`, `flags`, `reserved`).
pub const SLAB_DIR_ENTRY_BYTES: usize = 24;
/// Flag bit 0: every byte in the contiguous UTF-8 string pool is pure ASCII (`< 0x80`).
pub const FLAG_ASCII_ONLY: u32 = 1 << 0;
/// Flag bit 1: string `(offset, len)` pairs are UTF-16 code-unit indices into the decoded UTF-8 pool.
pub const FLAG_STR_OFFS_UTF16: u32 = 1 << 1;
/// Flag bit 2: each row begins with an 8-byte `u64` null bitmap at byte offset 0.
pub const FLAG_HAS_NULL_MASK: u32 = 1 << 2;
/// Maximum JS exact safe integer (`2^53 - 1`).
pub const JS_MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
/// Minimum JS exact safe integer (`-(2^53 - 1)`).
pub const JS_MIN_SAFE_INT: i64 = -9_007_199_254_740_991;

/// Unit used for string `(offset, len)` pairs in a slab's row table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringOffsetUnit {
    /// UTF-8 byte offsets and lengths into the raw string pool (native and Web JS -> Rust).
    Utf8Bytes,
    /// UTF-16 code-unit offsets and lengths into `TextDecoder.decode(pool)` (Rust -> Web).
    Utf16CodeUnits,
}

/// Scalar storage kind for a column inside an `IBSL` v1 row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    F64,
    I64,
    U32,
    Bool,
    String,
    Unit,
}

impl ColumnKind {
    const fn tag(self) -> u8 {
        match self {
            ColumnKind::F64 => 1,
            ColumnKind::I64 => 2,
            ColumnKind::U32 => 3,
            ColumnKind::Bool => 4,
            ColumnKind::String => 5,
            ColumnKind::Unit => 6,
        }
    }

    const fn align(self) -> usize {
        match self {
            ColumnKind::F64 | ColumnKind::I64 => 8,
            ColumnKind::U32 | ColumnKind::Bool | ColumnKind::String => 4,
            ColumnKind::Unit => 1,
        }
    }

    const fn byte_size(self) -> usize {
        match self {
            ColumnKind::F64 | ColumnKind::I64 | ColumnKind::String => 8,
            ColumnKind::U32 | ColumnKind::Bool => 4,
            ColumnKind::Unit => 0,
        }
    }
}

/// Per-row directory metadata (`key_hash`, `row_rev`, `flags`) for O(changed) skip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowMeta {
    pub key_hash: u64,
    pub row_rev: u64,
    pub flags: u32,
}

/// One compiled column inside a [`SlabLayout`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlabColumn {
    /// Declared Contract field name.
    pub name: String,
    /// Storage kind.
    pub kind: ColumnKind,
    /// Whether this field is optional (`Shape::Option(_)`), tracked via bit `index` in the row null mask.
    pub nullable: bool,
    /// Byte offset within each row (`0` for `Unit`).
    pub byte_offset: usize,
}

/// Deterministic compiled `IBSL` v1 row layout matching `ibex_seam::TypedSlabSchema` and
/// `host/web-js/typed-slab.js` byte-for-byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlabLayout {
    columns: Vec<SlabColumn>,
    has_null_mask: bool,
    row_stride: usize,
    schema_id: u64,
}

impl SlabLayout {
    /// Compile a flat Contract `Shape::Record` into the canonical `IBSL` v1 layout.
    pub fn compile(shape: &Shape) -> Result<Self, String> {
        let Shape::Record(fields) = shape else {
            return Err("TypedSlab requires a flat record shape".into());
        };
        let mut specs = Vec::with_capacity(fields.len());
        for (name, field_shape) in fields {
            let (kind, nullable) = match field_shape {
                Shape::Number => (ColumnKind::F64, false),
                Shape::Bool => (ColumnKind::Bool, false),
                Shape::String => (ColumnKind::String, false),
                Shape::Unit => (ColumnKind::Unit, false),
                Shape::Option(inner) => match inner.as_ref() {
                    Shape::Number => (ColumnKind::F64, true),
                    Shape::Bool => (ColumnKind::Bool, true),
                    Shape::String => (ColumnKind::String, true),
                    _ => {
                        return Err(format!(
                            "field `{name}` uses nested option type not supported in flat TypedSlab"
                        ));
                    }
                },
                _ => {
                    return Err(format!(
                        "field `{name}` uses nested type not supported in flat TypedSlab"
                    ));
                }
            };
            specs.push((name.clone(), kind, nullable));
        }
        Self::from_fields(None, specs)
    }

    /// Compile an explicit `IBSL` v1 field table (supporting `F64`, `I64`, `U32`, `Bool`, `String`, `Unit`).
    /// When `explicit_schema_id` is `None`, computes the deterministic FNV-1a 64-bit schema digest.
    pub fn from_fields(
        explicit_schema_id: Option<u64>,
        fields: Vec<(String, ColumnKind, bool)>,
    ) -> Result<Self, String> {
        if fields.len() > 64 {
            return Err("TypedSlab schema exceeds 64-field limit".into());
        }
        let has_null_mask = fields.iter().any(|(_, _, nullable)| *nullable);
        let mut cursor = if has_null_mask { 8usize } else { 0usize };
        let mut columns = Vec::with_capacity(fields.len());
        for (name, kind, nullable) in fields {
            let align = kind.align();
            cursor = (cursor + (align - 1)) & !(align - 1);
            let byte_offset = if kind == ColumnKind::Unit { 0 } else { cursor };
            columns.push(SlabColumn {
                name,
                kind,
                nullable,
                byte_offset,
            });
            cursor += kind.byte_size();
        }
        let row_stride = ((cursor + 7) & !7).max(8);
        let schema_id = explicit_schema_id.unwrap_or_else(|| compute_schema_id(&columns));
        Ok(Self {
            columns,
            has_null_mask,
            row_stride,
            schema_id,
        })
    }

    /// Compiled columns in declared Contract field order.
    pub fn columns(&self) -> &[SlabColumn] {
        &self.columns
    }

    /// Whether rows start with an 8-byte `u64` null bitmap.
    pub fn has_null_mask(&self) -> bool {
        self.has_null_mask
    }

    /// Fixed byte stride per row (always a positive multiple of 8).
    pub fn row_stride(&self) -> usize {
        self.row_stride
    }

    /// 64-bit schema identifier (FNV-1a digest or explicit id).
    pub fn schema_id(&self) -> u64 {
        self.schema_id
    }
}

fn compute_schema_id(columns: &[SlabColumn]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h = (*h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&mut h, &(columns.len() as u32).to_le_bytes());
    for col in columns {
        mix(&mut h, &[col.kind.tag(), u8::from(col.nullable)]);
        mix(&mut h, &(col.name.len() as u32).to_le_bytes());
        mix(&mut h, col.name.as_bytes());
    }
    h
}

#[inline]
fn utf16_len_fast(s: &str) -> u32 {
    if s.is_ascii() {
        s.len() as u32
    } else {
        s.encode_utf16().count() as u32
    }
}

/// Encode `Value::Record` rows into a newly allocated canonical `IBSL` v1 buffer.
pub fn encode_rows(
    rows: &[Value],
    layout: &SlabLayout,
    unit: StringOffsetUnit,
) -> Result<Vec<u8>, String> {
    encode_rows_with_meta(rows, None, 0, layout, unit)
}

/// Encode `Value::Record` rows with optional per-row directory metadata (`RowMeta`) and `slab_id`.
pub fn encode_rows_with_meta(
    rows: &[Value],
    metas: Option<&[RowMeta]>,
    slab_id: u64,
    layout: &SlabLayout,
    unit: StringOffsetUnit,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_rows_into_with_meta(rows, metas, slab_id, layout, unit, &mut out)?;
    Ok(out)
}

/// Encode `Value::Record` rows into a reusable `Vec<u8>` buffer (`out` is cleared).
pub fn encode_rows_into(
    rows: &[Value],
    layout: &SlabLayout,
    unit: StringOffsetUnit,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    encode_rows_into_with_meta(rows, None, 0, layout, unit, out)
}

/// Encode `Value::Record` rows with optional `RowMeta` and `slab_id` into a reusable buffer.
pub fn encode_rows_into_with_meta(
    rows: &[Value],
    metas: Option<&[RowMeta]>,
    slab_id: u64,
    layout: &SlabLayout,
    unit: StringOffsetUnit,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if let Some(m) = metas {
        if m.len() != rows.len() {
            return Err(format!(
                "row metadata length {} does not match row count {}",
                m.len(),
                rows.len()
            ));
        }
    }
    let row_count = u32::try_from(rows.len()).map_err(|_| "row count exceeds u32")?;
    let dir_bytes = rows
        .len()
        .checked_mul(SLAB_DIR_ENTRY_BYTES)
        .ok_or("row directory size overflow")?;
    let rows_bytes = rows
        .len()
        .checked_mul(layout.row_stride)
        .ok_or("row table size overflow")?;
    let dir_offset = SLAB_HEADER_BYTES;
    let rows_offset = dir_offset
        .checked_add(dir_bytes)
        .ok_or("rows_offset overflow")?;
    let pool_offset = rows_offset
        .checked_add(rows_bytes)
        .ok_or("pool_offset overflow")?;

    let mut pool_bytes = 0usize;
    let mut ascii_only = true;
    for (row_idx, row) in rows.iter().enumerate() {
        let Value::Record(fields) = row else {
            return Err(format!("row {row_idx} is not a record"));
        };
        if fields.len() != layout.columns.len() {
            return Err(format!(
                "row {row_idx} has {} fields, expected {}",
                fields.len(),
                layout.columns.len()
            ));
        }
        for (col, val) in layout.columns.iter().zip(fields.iter()) {
            if col.kind == ColumnKind::String {
                if let Some(s) = extract_str_opt(val, col.nullable, row_idx, &col.name)? {
                    if ascii_only && !s.is_ascii() {
                        ascii_only = false;
                    }
                    pool_bytes = pool_bytes
                        .checked_add(s.len())
                        .ok_or("string pool size overflow")?;
                }
            }
        }
    }

    let pool_len_u32 = u32::try_from(pool_bytes).map_err(|_| "string pool exceeds u32")?;
    let raw_end = pool_offset
        .checked_add(pool_bytes)
        .ok_or("total slab size overflow")?;
    let total_bytes = (raw_end + 7) & !7;
    u32::try_from(dir_offset).map_err(|_| "dir_offset exceeds u32")?;
    u32::try_from(rows_offset).map_err(|_| "rows_offset exceeds u32")?;
    u32::try_from(pool_offset).map_err(|_| "pool_offset exceeds u32")?;

    out.clear();
    out.resize(total_bytes, 0);

    // Write row directory entries.
    if let Some(metas) = metas {
        for (i, meta) in metas.iter().enumerate() {
            let off = dir_offset + i * SLAB_DIR_ENTRY_BYTES;
            out[off..off + 8].copy_from_slice(&meta.key_hash.to_le_bytes());
            out[off + 8..off + 16].copy_from_slice(&meta.row_rev.to_le_bytes());
            out[off + 16..off + 20].copy_from_slice(&meta.flags.to_le_bytes());
        }
    }

    let mut pool_byte_cursor = 0u32;
    let mut pool_utf16_cursor = 0u32;

    for (row_idx, row) in rows.iter().enumerate() {
        let Value::Record(fields) = row else {
            unreachable!("validated above");
        };
        let row_base = rows_offset + row_idx * layout.row_stride;
        let mut null_mask: u64 = 0;

        for (col_idx, (col, val)) in layout.columns.iter().zip(fields.iter()).enumerate() {
            let inner_val = if col.nullable {
                match val {
                    Value::Option(None) => {
                        null_mask |= 1u64 << col_idx;
                        continue;
                    }
                    Value::Option(Some(v)) => v.as_ref(),
                    _ => {
                        return Err(format!(
                            "row {row_idx} field `{}`: expected option value",
                            col.name
                        ));
                    }
                }
            } else {
                val
            };

            let cell_off = row_base + col.byte_offset;
            match col.kind {
                ColumnKind::F64 => {
                    let Value::Number(n) = inner_val else {
                        return Err(format!(
                            "row {row_idx} field `{}`: expected number",
                            col.name
                        ));
                    };
                    if !n.is_finite() {
                        return Err(format!(
                            "row {row_idx} field `{}`: non-finite number",
                            col.name
                        ));
                    }
                    out[cell_off..cell_off + 8].copy_from_slice(&n.to_le_bytes());
                }
                ColumnKind::I64 => {
                    let Value::Number(n) = inner_val else {
                        return Err(format!(
                            "row {row_idx} field `{}`: expected integer number",
                            col.name
                        ));
                    };
                    if !n.is_finite() || n.fract() != 0.0 || n.abs() > JS_MAX_SAFE_INT as f64 {
                        return Err(format!(
                            "row {row_idx} field `{}`: number outside JS safe integer range",
                            col.name
                        ));
                    }
                    let v = *n as i64;
                    out[cell_off..cell_off + 8].copy_from_slice(&v.to_le_bytes());
                }
                ColumnKind::U32 => {
                    let Value::Number(n) = inner_val else {
                        return Err(format!(
                            "row {row_idx} field `{}`: expected u32 number",
                            col.name
                        ));
                    };
                    if !n.is_finite() || n.fract() != 0.0 || *n < 0.0 || *n > u32::MAX as f64 {
                        return Err(format!(
                            "row {row_idx} field `{}`: number outside u32 range",
                            col.name
                        ));
                    }
                    let v = *n as u32;
                    out[cell_off..cell_off + 4].copy_from_slice(&v.to_le_bytes());
                }
                ColumnKind::Bool => {
                    let Value::Bool(b) = inner_val else {
                        return Err(format!("row {row_idx} field `{}`: expected bool", col.name));
                    };
                    out[cell_off..cell_off + 4].copy_from_slice(&u32::from(*b).to_le_bytes());
                }
                ColumnKind::String => {
                    let Some(s) = inner_val.as_str() else {
                        return Err(format!(
                            "row {row_idx} field `{}`: expected string",
                            col.name
                        ));
                    };
                    let bytes = s.as_bytes();
                    let dst = pool_offset + pool_byte_cursor as usize;
                    out[dst..dst + bytes.len()].copy_from_slice(bytes);
                    let (off_u32, len_u32) = match unit {
                        StringOffsetUnit::Utf8Bytes => (pool_byte_cursor, bytes.len() as u32),
                        StringOffsetUnit::Utf16CodeUnits => {
                            let cu_len = utf16_len_fast(s);
                            let off = pool_utf16_cursor;
                            pool_utf16_cursor = pool_utf16_cursor
                                .checked_add(cu_len)
                                .ok_or("UTF-16 string pool length exceeds u32")?;
                            (off, cu_len)
                        }
                    };
                    pool_byte_cursor += bytes.len() as u32;
                    out[cell_off..cell_off + 4].copy_from_slice(&off_u32.to_le_bytes());
                    out[cell_off + 4..cell_off + 8].copy_from_slice(&len_u32.to_le_bytes());
                }
                ColumnKind::Unit => {
                    if !matches!(inner_val, Value::Unit) {
                        return Err(format!("row {row_idx} field `{}`: expected unit", col.name));
                    }
                }
            }
        }

        if layout.has_null_mask {
            out[row_base..row_base + 8].copy_from_slice(&null_mask.to_le_bytes());
        }
    }

    let mut flags = 0u32;
    if ascii_only {
        flags |= FLAG_ASCII_ONLY;
    }
    if unit == StringOffsetUnit::Utf16CodeUnits {
        flags |= FLAG_STR_OFFS_UTF16;
    }
    if layout.has_null_mask {
        flags |= FLAG_HAS_NULL_MASK;
    }
    let pool_utf16_len = match unit {
        StringOffsetUnit::Utf8Bytes => 0,
        StringOffsetUnit::Utf16CodeUnits => pool_utf16_cursor,
    };

    out[0..4].copy_from_slice(&SLAB_MAGIC.to_le_bytes());
    out[4..8].copy_from_slice(&SLAB_VERSION.to_le_bytes());
    out[8..16].copy_from_slice(&layout.schema_id.to_le_bytes());
    out[16..24].copy_from_slice(&slab_id.to_le_bytes());
    out[24..28].copy_from_slice(&row_count.to_le_bytes());
    out[28..32].copy_from_slice(&(layout.row_stride as u32).to_le_bytes());
    out[32..36].copy_from_slice(&flags.to_le_bytes());
    out[36..40].copy_from_slice(&(dir_offset as u32).to_le_bytes());
    out[40..44].copy_from_slice(&(rows_offset as u32).to_le_bytes());
    out[44..48].copy_from_slice(&(pool_offset as u32).to_le_bytes());
    out[48..52].copy_from_slice(&pool_len_u32.to_le_bytes());
    out[52..56].copy_from_slice(&pool_utf16_len.to_le_bytes());
    out[56..64].copy_from_slice(&(total_bytes as u64).to_le_bytes());

    Ok(())
}

fn extract_str_opt<'a>(
    val: &'a Value,
    nullable: bool,
    row_idx: usize,
    name: &str,
) -> Result<Option<&'a str>, String> {
    let target = if nullable {
        match val {
            Value::Option(None) => return Ok(None),
            Value::Option(Some(inner)) => inner.as_ref(),
            _ => {
                return Err(format!(
                    "row {row_idx} field `{name}`: expected option string"
                ));
            }
        }
    } else {
        val
    };
    target
        .as_str()
        .map(Some)
        .ok_or_else(|| format!("row {row_idx} field `{name}`: expected string"))
}

/// Validated zero-materialization reader over a canonical `IBSL` v1 byte slice.
pub struct SlabView<'a> {
    bytes: &'a [u8],
    layout: &'a SlabLayout,
    slab_id: u64,
    row_count: usize,
    flags: u32,
    dir_offset: usize,
    rows_offset: usize,
    pool_offset: usize,
    pool_len: usize,
    pool_utf16_len: u32,
    utf16_to_utf8: Option<Vec<usize>>,
}

impl<'a> SlabView<'a> {
    /// Validate header, alignment, schema id, section bounds, and UTF-8 string pool.
    pub fn open(bytes: &'a [u8], layout: &'a SlabLayout) -> Result<Self, String> {
        if bytes.len() < SLAB_HEADER_BYTES {
            return Err("truncated TypedSlab header".into());
        }
        let magic = read_u32(bytes, 0);
        if magic != SLAB_MAGIC {
            return Err(format!("invalid TypedSlab magic 0x{magic:08x}"));
        }
        let version = read_u32(bytes, 4);
        if version != SLAB_VERSION {
            return Err(format!("unsupported TypedSlab version {version}"));
        }
        let schema_id = read_u64(bytes, 8);
        if schema_id != layout.schema_id {
            return Err(format!(
                "TypedSlab schema_id mismatch: got 0x{schema_id:016x}, expected 0x{:016x}",
                layout.schema_id
            ));
        }
        let slab_id = read_u64(bytes, 16);
        let row_count = read_u32(bytes, 24) as usize;
        let row_stride = read_u32(bytes, 28) as usize;
        let flags = read_u32(bytes, 32);
        let dir_offset = read_u32(bytes, 36) as usize;
        let rows_offset = read_u32(bytes, 40) as usize;
        let pool_offset = read_u32(bytes, 44) as usize;
        let pool_len = read_u32(bytes, 48) as usize;
        let pool_utf16_len = read_u32(bytes, 52);
        let total_bytes = read_u64(bytes, 56) as usize;

        let allowed_flags = FLAG_ASCII_ONLY | FLAG_STR_OFFS_UTF16 | FLAG_HAS_NULL_MASK;
        if (flags & !allowed_flags) != 0 {
            return Err(format!("unsupported TypedSlab flags 0x{flags:08x}"));
        }
        if ((flags & FLAG_HAS_NULL_MASK) != 0) != layout.has_null_mask {
            return Err("TypedSlab null-mask flag does not match layout".into());
        }
        if row_stride != layout.row_stride || (row_stride & 7) != 0 {
            return Err(format!(
                "TypedSlab row stride mismatch: got {row_stride}, expected {}",
                layout.row_stride
            ));
        }
        if total_bytes != bytes.len() {
            return Err(format!(
                "TypedSlab length mismatch: header declares {total_bytes}, buffer has {}",
                bytes.len()
            ));
        }
        if (dir_offset & 7) != 0 || (rows_offset & 7) != 0 || (pool_offset & 7) != 0 {
            return Err("TypedSlab section offset not 8-byte aligned".into());
        }
        let dir_end = row_count
            .checked_mul(SLAB_DIR_ENTRY_BYTES)
            .and_then(|n| dir_offset.checked_add(n))
            .ok_or("TypedSlab directory size overflow")?;
        let rows_end = row_count
            .checked_mul(row_stride)
            .and_then(|n| rows_offset.checked_add(n))
            .ok_or("TypedSlab rows size overflow")?;
        let pool_end = pool_offset
            .checked_add(pool_len)
            .ok_or("TypedSlab string pool end overflow")?;
        if dir_offset < SLAB_HEADER_BYTES
            || dir_end > rows_offset
            || rows_end > pool_offset
            || pool_end > total_bytes
        {
            return Err("TypedSlab section bounds invalid or overlapping".into());
        }

        let pool_bytes = &bytes[pool_offset..pool_end];
        if (flags & FLAG_ASCII_ONLY) != 0 && !pool_bytes.is_ascii() {
            return Err("TypedSlab ASCII_ONLY pool contains non-ASCII byte".into());
        }
        let pool_str = std::str::from_utf8(pool_bytes)
            .map_err(|_| "TypedSlab string pool is not valid UTF-8".to_string())?;

        let utf16_to_utf8 = if (flags & FLAG_STR_OFFS_UTF16) != 0 {
            if (flags & FLAG_ASCII_ONLY) != 0 || pool_bytes.is_ascii() {
                if pool_bytes.len() != pool_utf16_len as usize {
                    return Err(
                        "TypedSlab UTF-16 pool length does not match ASCII byte length".into(),
                    );
                }
                None
            } else {
                let mut map = Vec::with_capacity(pool_bytes.len() + 1);
                for (byte_idx, ch) in pool_str.char_indices() {
                    map.push(byte_idx);
                    if ch.len_utf16() == 2 {
                        map.push(usize::MAX);
                    }
                }
                map.push(pool_bytes.len());
                if map.len() - 1 != pool_utf16_len as usize {
                    return Err(
                        "TypedSlab UTF-16 pool length does not match decoded UTF-8 pool".into(),
                    );
                }
                Some(map)
            }
        } else {
            None
        };

        Ok(Self {
            bytes,
            layout,
            slab_id,
            row_count,
            flags,
            dir_offset,
            rows_offset,
            pool_offset,
            pool_len,
            pool_utf16_len,
            utf16_to_utf8,
        })
    }

    pub fn len(&self) -> usize {
        self.row_count
    }

    pub fn is_empty(&self) -> bool {
        self.row_count == 0
    }

    pub fn slab_id(&self) -> u64 {
        self.slab_id
    }

    pub fn flags(&self) -> u32 {
        self.flags
    }

    pub fn pool_utf16_len(&self) -> u32 {
        self.pool_utf16_len
    }

    pub fn string_offset_unit(&self) -> StringOffsetUnit {
        if (self.flags & FLAG_STR_OFFS_UTF16) != 0 {
            StringOffsetUnit::Utf16CodeUnits
        } else {
            StringOffsetUnit::Utf8Bytes
        }
    }

    pub fn row_meta(&self, row: usize) -> Result<RowMeta, String> {
        if row >= self.row_count {
            return Err(format!("row {row} out of bounds (len {})", self.row_count));
        }
        let off = self.dir_offset + row * SLAB_DIR_ENTRY_BYTES;
        Ok(RowMeta {
            key_hash: read_u64(self.bytes, off),
            row_rev: read_u64(self.bytes, off + 8),
            flags: read_u32(self.bytes, off + 16),
        })
    }

    fn row_base(&self, row: usize) -> Result<usize, String> {
        if row >= self.row_count {
            return Err(format!("row {row} out of bounds (len {})", self.row_count));
        }
        Ok(self.rows_offset + row * self.layout.row_stride)
    }

    pub fn is_null(&self, row: usize, col_idx: usize) -> Result<bool, String> {
        let col = self
            .layout
            .columns
            .get(col_idx)
            .ok_or_else(|| format!("column {col_idx} out of bounds"))?;
        if !col.nullable {
            return Ok(false);
        }
        let row_base = self.row_base(row)?;
        let mask = read_u64(self.bytes, row_base);
        Ok(((mask >> col_idx) & 1) != 0)
    }

    pub fn f64_at(&self, row: usize, col_idx: usize) -> Result<Option<f64>, String> {
        let col = self
            .layout
            .columns
            .get(col_idx)
            .ok_or_else(|| format!("column {col_idx} out of bounds"))?;
        if self.is_null(row, col_idx)? {
            return Ok(None);
        }
        let off = self.row_base(row)? + col.byte_offset;
        match col.kind {
            ColumnKind::F64 => {
                let n = f64::from_le_bytes(self.bytes[off..off + 8].try_into().unwrap());
                if !n.is_finite() {
                    return Err(format!("row {row} field `{}`: non-finite number", col.name));
                }
                Ok(Some(n))
            }
            ColumnKind::I64 => {
                let v = i64::from_le_bytes(self.bytes[off..off + 8].try_into().unwrap());
                if !(JS_MIN_SAFE_INT..=JS_MAX_SAFE_INT).contains(&v) {
                    return Err(format!(
                        "row {row} field `{}`: i64 outside JS safe integer range",
                        col.name
                    ));
                }
                Ok(Some(v as f64))
            }
            ColumnKind::U32 => Ok(Some(f64::from(read_u32(self.bytes, off)))),
            _ => Err(format!("column `{}` is not numeric", col.name)),
        }
    }

    pub fn bool_at(&self, row: usize, col_idx: usize) -> Result<Option<bool>, String> {
        let col = self
            .layout
            .columns
            .get(col_idx)
            .ok_or_else(|| format!("column {col_idx} out of bounds"))?;
        if col.kind != ColumnKind::Bool {
            return Err(format!("column `{}` is not bool", col.name));
        }
        if self.is_null(row, col_idx)? {
            return Ok(None);
        }
        let off = self.row_base(row)? + col.byte_offset;
        match read_u32(self.bytes, off) {
            0 => Ok(Some(false)),
            1 => Ok(Some(true)),
            other => Err(format!(
                "row {row} field `{}`: invalid bool tag {other}",
                col.name
            )),
        }
    }

    pub fn str_at(&self, row: usize, col_idx: usize) -> Result<Option<&'a str>, String> {
        let col = self
            .layout
            .columns
            .get(col_idx)
            .ok_or_else(|| format!("column {col_idx} out of bounds"))?;
        if col.kind != ColumnKind::String {
            return Err(format!("column `{}` is not string", col.name));
        }
        if self.is_null(row, col_idx)? {
            return Ok(None);
        }
        let off = self.row_base(row)? + col.byte_offset;
        let s_off = read_u32(self.bytes, off) as usize;
        let s_len = read_u32(self.bytes, off + 4) as usize;
        let pool = &self.bytes[self.pool_offset..self.pool_offset + self.pool_len];

        let (b_start, b_end) = if (self.flags & FLAG_STR_OFFS_UTF16) != 0 {
            let cu_end = s_off
                .checked_add(s_len)
                .ok_or("string UTF-16 offset overflow")?;
            if let Some(map) = &self.utf16_to_utf8 {
                if cu_end >= map.len() {
                    return Err(format!(
                        "row {row} field `{}`: string slice out of bounds",
                        col.name
                    ));
                }
                let bs = map[s_off];
                let be = map[cu_end];
                if bs == usize::MAX || be == usize::MAX {
                    return Err(format!(
                        "row {row} field `{}`: UTF-16 slice splits surrogate pair",
                        col.name
                    ));
                }
                (bs, be)
            } else {
                if cu_end > pool.len() {
                    return Err(format!(
                        "row {row} field `{}`: string slice out of bounds",
                        col.name
                    ));
                }
                (s_off, cu_end)
            }
        } else {
            let b_end = s_off
                .checked_add(s_len)
                .ok_or("string UTF-8 offset overflow")?;
            if b_end > pool.len() {
                return Err(format!(
                    "row {row} field `{}`: string slice out of bounds",
                    col.name
                ));
            }
            (s_off, b_end)
        };

        let slice = &pool[b_start..b_end];
        let text = std::str::from_utf8(slice).map_err(|_| {
            format!(
                "row {row} field `{}`: string slice not on UTF-8 boundary",
                col.name
            )
        })?;
        Ok(Some(text))
    }

    /// Decode a single row into a `Value::Record`.
    pub fn decode_row(&self, row: usize) -> Result<Value, String> {
        let mut fields = Vec::with_capacity(self.layout.columns.len());
        for (col_idx, col) in self.layout.columns.iter().enumerate() {
            let val = match col.kind {
                ColumnKind::F64 | ColumnKind::I64 | ColumnKind::U32 => {
                    match self.f64_at(row, col_idx)? {
                        Some(n) if col.nullable => Value::Option(Some(Rc::new(Value::Number(n)))),
                        Some(n) => Value::Number(n),
                        None => Value::Option(None),
                    }
                }
                ColumnKind::Bool => match self.bool_at(row, col_idx)? {
                    Some(b) if col.nullable => Value::Option(Some(Rc::new(Value::Bool(b)))),
                    Some(b) => Value::Bool(b),
                    None => Value::Option(None),
                },
                ColumnKind::String => match self.str_at(row, col_idx)? {
                    Some(s) if col.nullable => Value::Option(Some(Rc::new(Value::str(s)))),
                    Some(s) => Value::str(s),
                    None => Value::Option(None),
                },
                ColumnKind::Unit => Value::Unit,
            };
            fields.push(val);
        }
        Ok(Value::record(fields))
    }
}

/// Validate and decode all rows from a canonical `IBSL` v1 buffer into `Vec<Value::Record>`.
pub fn decode_rows(bytes: &[u8], layout: &SlabLayout) -> Result<Vec<Value>, String> {
    let view = SlabView::open(bytes, layout)?;
    let mut rows = Vec::with_capacity(view.len());
    for row in 0..view.len() {
        rows.push(view.decode_row(row)?);
    }
    Ok(rows)
}

#[inline]
fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[inline]
fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
