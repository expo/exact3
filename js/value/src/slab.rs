//! IBSL v1, the little-endian TypedSlab wire shared by native and Web (LLP 1208 D6).

use crate::Shape;
use exact_plan::Value;
use std::collections::HashSet;
use std::rc::Rc;

pub const SLAB_MAGIC: u32 = u32::from_le_bytes(*b"IBSL");
pub const SLAB_VERSION: u32 = 1;
pub const SLAB_HEADER_BYTES: usize = 64;
pub const SLAB_DIR_ENTRY_BYTES: usize = 24;
pub use SLAB_DIR_ENTRY_BYTES as DIR_ENTRY_BYTES;
pub const FLAG_ASCII_ONLY: u32 = 1;
pub const FLAG_STR_OFFS_UTF16: u32 = 2;
pub const FLAG_HAS_NULL_MASK: u32 = 4;
pub const JS_MAX_SAFE_INT: i64 = (1 << 53) - 1;
pub const JS_MIN_SAFE_INT: i64 = -JS_MAX_SAFE_INT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringOffsetUnit {
    Utf8Bytes,
    Utf16CodeUnits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    F64 = 1,
    I64 = 2,
    U32 = 3,
    Bool = 4,
    String = 5,
    Unit = 6,
}

impl ColumnKind {
    #[allow(non_upper_case_globals)]
    pub const Number: Self = Self::F64;

    fn dimensions(self) -> (usize, usize) {
        match self {
            Self::F64 | Self::I64 => (8, 8),
            Self::U32 | Self::Bool => (4, 4),
            Self::String => (4, 8),
            Self::Unit => (1, 0),
        }
    }

    fn from_shape(shape: &Shape) -> Option<Self> {
        match shape {
            Shape::Number => Some(Self::F64),
            Shape::Bool => Some(Self::Bool),
            Shape::String => Some(Self::String),
            Shape::Unit => Some(Self::Unit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlabColumn {
    pub name: String,
    pub kind: ColumnKind,
    pub byte_offset: usize,
    pub nullable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlabLayout {
    columns: Vec<SlabColumn>,
    row_stride: usize,
    null_mask: u64,
    schema_hash: u64,
}

impl SlabLayout {
    /// Compile scalar Contract fields, including nullable scalars, in declared order.
    pub fn compile(shape: &Shape) -> Result<Self, String> {
        let Shape::Record(fields) = shape else {
            return Err("TypedSlab requires a flat record shape".into());
        };
        let fields = fields
            .iter()
            .map(|(name, shape)| {
                let (scalar, nullable) = match shape {
                    Shape::Option(inner) => (inner.as_ref(), true),
                    _ => (shape, false),
                };
                let kind = ColumnKind::from_shape(scalar)
                    .ok_or_else(|| format!("field `{name}` is not a TypedSlab scalar"))?;
                Ok((name.clone(), kind, nullable))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Self::from_fields(None, fields)
    }

    /// Use a schema ID agreed with the caller, including schemas declared by the native seam.
    pub fn with_schema(
        schema_hash: u64,
        fields: Vec<(String, ColumnKind, bool)>,
    ) -> Result<Self, String> {
        Self::from_fields(Some(schema_hash), fields)
    }

    pub fn from_fields(
        schema_id: Option<u64>,
        fields: Vec<(String, ColumnKind, bool)>,
    ) -> Result<Self, String> {
        if fields.len() > 64 {
            return Err("TypedSlab schemas support up to 64 fields".into());
        }
        let mut names = HashSet::with_capacity(fields.len());
        let mut null_mask = 0;
        for (index, (name, _, nullable)) in fields.iter().enumerate() {
            if !names.insert(name) {
                return Err(format!("duplicate TypedSlab column `{name}`"));
            }
            null_mask |= u64::from(*nullable) << index;
        }
        let mut cursor = if null_mask == 0 { 0 } else { 8 };
        let columns: Vec<_> = fields
            .into_iter()
            .map(|(name, kind, nullable)| {
                let (alignment, bytes) = kind.dimensions();
                cursor = align(cursor, alignment);
                let byte_offset = if bytes == 0 { 0 } else { cursor };
                cursor += bytes;
                SlabColumn {
                    name,
                    kind,
                    byte_offset,
                    nullable,
                }
            })
            .collect();
        Ok(Self {
            schema_hash: schema_id.unwrap_or_else(|| compute_schema_id(&columns)),
            columns,
            row_stride: align(cursor, 8).max(8),
            null_mask,
        })
    }

    pub fn columns(&self) -> &[SlabColumn] {
        &self.columns
    }

    pub fn row_stride(&self) -> usize {
        self.row_stride
    }

    pub fn opt_count(&self) -> usize {
        self.null_mask.count_ones() as usize
    }

    pub fn schema_hash(&self) -> u64 {
        self.schema_id()
    }

    pub fn schema_id(&self) -> u64 {
        self.schema_hash
    }

    pub fn has_null_mask(&self) -> bool {
        self.null_mask != 0
    }

    fn flags(&self) -> u32 {
        if self.has_null_mask() {
            FLAG_HAS_NULL_MASK
        } else {
            0
        }
    }
}

fn compute_schema_id(columns: &[SlabColumn]) -> u64 {
    let bytes = (columns.len() as u32)
        .to_le_bytes()
        .into_iter()
        .chain(columns.iter().flat_map(|column| {
            [column.kind as u8, u8::from(column.nullable)]
                .into_iter()
                .chain((column.name.len() as u32).to_le_bytes())
                .chain(column.name.bytes())
        }));
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowMeta {
    pub key_hash: u64,
    pub row_rev: u64,
    pub flags: u32,
}

pub fn encode_rows(
    rows: &[Value],
    layout: &SlabLayout,
    unit: StringOffsetUnit,
) -> Result<Vec<u8>, String> {
    encode_rows_with_meta(rows, None, 0, layout, unit)
}

/// Encode into reusable storage after validating all rows.
pub fn encode_rows_into(
    rows: &[Value],
    layout: &SlabLayout,
    unit: StringOffsetUnit,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    encode_rows_into_with_meta(rows, None, 0, layout, unit, out)
}

/// Write a row directory with the supplied metadata or zero entries.
pub fn encode_rows_with_meta(
    rows: &[Value],
    directory: Option<&[RowMeta]>,
    slab_id: u64,
    layout: &SlabLayout,
    unit: StringOffsetUnit,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_rows_into_with_meta(rows, directory, slab_id, layout, unit, &mut out)?;
    Ok(out)
}

fn row_fields<'a>(row: &'a Value, layout: &SlabLayout) -> Option<&'a [Value]> {
    match row {
        Value::Record(fields) if fields.len() == layout.columns.len() => Some(fields.as_slice()),
        _ => None,
    }
}

fn input_cell<'a>(column: &SlabColumn, value: &'a Value) -> Option<Cell<'a>> {
    let value = match (column.nullable, value) {
        (true, Value::Option(None)) => return Some(Cell::Null),
        (true, Value::Option(Some(value))) => value.as_ref(),
        (false, value) => value,
        _ => return None,
    };
    match (column.kind, value) {
        (ColumnKind::F64, Value::Number(n)) if n.is_finite() => Some(Cell::Number(*n)),
        (ColumnKind::I64, Value::Number(n))
            if n.fract() == 0.0 && n.abs() <= JS_MAX_SAFE_INT as f64 =>
        {
            Some(Cell::Number(*n))
        }
        (ColumnKind::U32, Value::Number(n))
            if n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(n) =>
        {
            Some(Cell::Number(*n))
        }
        (ColumnKind::Bool, Value::Bool(b)) => Some(Cell::Bool(*b)),
        (ColumnKind::String, value) => value.as_str().map(Cell::String),
        (ColumnKind::Unit, Value::Unit) => Some(Cell::Unit),
        _ => None,
    }
}

pub fn encode_rows_into_with_meta(
    rows: &[Value],
    directory: Option<&[RowMeta]>,
    slab_id: u64,
    layout: &SlabLayout,
    unit: StringOffsetUnit,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if directory.is_some_and(|entries| entries.len() != rows.len()) {
        return Err("TypedSlab directory count differs from row count".into());
    }
    let count = u32::try_from(rows.len()).map_err(|_| "TypedSlab row count exceeds u32")?;
    let rows_offset = end_of(SLAB_HEADER_BYTES, rows.len(), SLAB_DIR_ENTRY_BYTES)?;
    let pool_offset = end_of(rows_offset, rows.len(), layout.row_stride)?;
    as_u32(pool_offset)?;
    let mut pool_len = 0usize;
    for (index, row) in rows.iter().enumerate() {
        let fields = row_fields(row, layout).ok_or_else(|| {
            format!(
                "TypedSlab row {index} must be a record with {} fields",
                layout.columns.len()
            )
        })?;
        for (column, value) in layout.columns.iter().zip(fields) {
            let cell = input_cell(column, value).ok_or_else(|| {
                format!(
                    "TypedSlab row {index} field `{}` expects a valid {:?}",
                    column.name, column.kind
                )
            })?;
            if let Cell::String(text) = cell {
                pool_len = pool_len
                    .checked_add(text.len())
                    .ok_or("TypedSlab string pool overflow")?;
            }
        }
    }
    let pool_len = as_u32(pool_len)?;
    let total = pool_offset
        .checked_add(pool_len as usize)
        .and_then(|len| len.checked_add(7))
        .ok_or("TypedSlab length overflow")?
        & !7;
    out.clear();
    out.resize(total, 0);
    let mut pool_bytes = 0usize;
    let mut pool_utf16_len = 0u32;
    let mut ascii = true;
    for (index, row) in rows.iter().enumerate() {
        let fields = row_fields(row, layout).unwrap();
        if let Some(directory) = directory {
            let at = SLAB_HEADER_BYTES + index * DIR_ENTRY_BYTES;
            let info = directory[index];
            put64(out, at, info.key_hash);
            put64(out, at + 8, info.row_rev);
            put32(out, at + 16, info.flags);
        }
        let row_at = rows_offset + index * layout.row_stride;
        let mut nulls = 0u64;
        for (field, (column, value)) in layout.columns.iter().zip(fields).enumerate() {
            let at = row_at + column.byte_offset;
            match input_cell(column, value).unwrap() {
                Cell::Null => nulls |= 1u64 << field,
                Cell::Unit => {}
                Cell::Number(n) => match column.kind {
                    ColumnKind::I64 => put64(out, at, n as i64 as u64),
                    ColumnKind::U32 => put32(out, at, n as u32),
                    _ => put64(out, at, n.to_bits()),
                },
                Cell::Bool(b) => put32(out, at, u32::from(b)),
                Cell::String(s) => {
                    let is_ascii = s.is_ascii();
                    ascii &= is_ascii;
                    let (off, len) = match unit {
                        StringOffsetUnit::Utf8Bytes => (pool_bytes as u32, s.len() as u32),
                        StringOffsetUnit::Utf16CodeUnits => {
                            let off = pool_utf16_len;
                            let len = if is_ascii {
                                s.len()
                            } else {
                                s.encode_utf16().count()
                            } as u32;
                            pool_utf16_len += len;
                            (off, len)
                        }
                    };
                    put32(out, at, off);
                    put32(out, at + 4, len);
                    let start = pool_offset + pool_bytes;
                    out[start..start + s.len()].copy_from_slice(s.as_bytes());
                    pool_bytes += s.len();
                }
            }
        }
        if layout.null_mask != 0 {
            put64(out, row_at, nulls);
        }
    }
    let mut flags = layout.flags();
    if ascii {
        flags |= FLAG_ASCII_ONLY;
    }
    if unit == StringOffsetUnit::Utf16CodeUnits {
        flags |= FLAG_STR_OFFS_UTF16;
    }
    put32(out, 0, SLAB_MAGIC);
    put32(out, 4, SLAB_VERSION);
    put64(out, 8, layout.schema_hash);
    put64(out, 16, slab_id);
    put32(out, 24, count);
    put32(out, 28, layout.row_stride as u32);
    put32(out, 32, flags);
    put32(out, 36, SLAB_HEADER_BYTES as u32);
    put32(out, 40, rows_offset as u32);
    put32(out, 44, pool_offset as u32);
    put32(out, 48, pool_len);
    put32(out, 52, pool_utf16_len);
    put64(out, 56, total as u64);
    Ok(())
}

pub struct SlabView<'a> {
    bytes: &'a [u8],
    layout: &'a SlabLayout,
    count: usize,
    directory: usize,
    rows: usize,
    pool: &'a str,
    utf16_index: Option<Vec<usize>>,
}

enum Cell<'a> {
    Null,
    Unit,
    Number(f64),
    Bool(bool),
    String(&'a str),
}

impl<'a> SlabView<'a> {
    /// Validate framing and the entire string pool. Cell reads validate their own values.
    pub fn open(bytes: &'a [u8], layout: &'a SlabLayout) -> Result<Self, String> {
        if bytes.len() < SLAB_HEADER_BYTES {
            return Err("truncated TypedSlab header".into());
        }
        if get32(bytes, 0) != SLAB_MAGIC || get32(bytes, 4) != SLAB_VERSION {
            return Err("invalid TypedSlab magic or version".into());
        }
        if get64(bytes, 8) != layout.schema_hash {
            return Err("TypedSlab schema hash mismatch".into());
        }
        let count = get32(bytes, 24) as usize;
        let stride = get32(bytes, 28) as usize;
        let flags = get32(bytes, 32);
        if flags & !(FLAG_ASCII_ONLY | FLAG_STR_OFFS_UTF16 | FLAG_HAS_NULL_MASK) != 0
            || flags & FLAG_HAS_NULL_MASK != layout.flags()
        {
            return Err("TypedSlab flags do not match the layout".into());
        }
        if stride != layout.row_stride {
            return Err("TypedSlab row stride mismatch".into());
        }
        let directory = get32(bytes, 36) as usize;
        let rows = get32(bytes, 40) as usize;
        let pool_start = get32(bytes, 44) as usize;
        let pool_len = get32(bytes, 48) as usize;
        let pool_units = get32(bytes, 52) as usize;
        let total = get64(bytes, 56);
        if directory < SLAB_HEADER_BYTES || directory % 8 != 0 {
            return Err("TypedSlab directory offset is invalid".into());
        }
        let dir_end = end_of(directory, count, SLAB_DIR_ENTRY_BYTES)?;
        let pool_end = pool_start
            .checked_add(pool_len)
            .ok_or("TypedSlab pool overflow")?;
        if total != bytes.len() as u64
            || (rows | pool_start) % 8 != 0
            || dir_end > rows
            || end_of(rows, count, stride)? > pool_start
            || pool_end > bytes.len()
        {
            return Err("TypedSlab section bounds or alignment are invalid".into());
        }
        let pool = std::str::from_utf8(&bytes[pool_start..pool_end])
            .map_err(|_| "invalid UTF-8 in TypedSlab string pool")?;
        if flags & FLAG_ASCII_ONLY != 0 && !pool.is_ascii() {
            return Err("TypedSlab ASCII flag contradicts string pool".into());
        }
        let utf16_index = if flags & FLAG_STR_OFFS_UTF16 != 0 && !pool.is_ascii() {
            let mut index = Vec::new();
            for (at, ch) in pool.char_indices() {
                index.push(at);
                if ch.len_utf16() == 2 {
                    index.push(usize::MAX);
                }
            }
            index.push(pool.len());
            Some(index)
        } else {
            None
        };
        let expected_units = if flags & FLAG_STR_OFFS_UTF16 != 0 {
            utf16_index
                .as_ref()
                .map_or(pool.len(), |index| index.len() - 1)
        } else {
            0
        };
        if pool_units != expected_units {
            return Err("TypedSlab UTF-16 pool length mismatch".into());
        }
        Ok(Self {
            bytes,
            layout,
            count,
            directory,
            rows,
            pool,
            utf16_index,
        })
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn uses_utf16_offsets(&self) -> bool {
        self.flags() & FLAG_STR_OFFS_UTF16 != 0
    }

    pub fn flags(&self) -> u32 {
        get32(self.bytes, 32)
    }

    pub fn pool_utf16_len(&self) -> u32 {
        get32(self.bytes, 52)
    }

    pub fn string_offset_unit(&self) -> StringOffsetUnit {
        if self.uses_utf16_offsets() {
            StringOffsetUnit::Utf16CodeUnits
        } else {
            StringOffsetUnit::Utf8Bytes
        }
    }

    pub fn slab_id(&self) -> u64 {
        get64(self.bytes, 16)
    }

    pub fn row_meta(&self, row: usize) -> Result<RowMeta, String> {
        self.check_row(row)?;
        let at = self.directory + row * DIR_ENTRY_BYTES;
        Ok(RowMeta {
            key_hash: get64(self.bytes, at),
            row_rev: get64(self.bytes, at + 8),
            flags: get32(self.bytes, at + 16),
        })
    }

    pub fn is_null(&self, row: usize, column: usize) -> Result<bool, String> {
        self.column(column)?;
        self.check_row(row)?;
        Ok(self.nulls(self.rows + row * self.layout.row_stride)? & (1u64 << column) != 0)
    }

    pub fn f64_at(&self, row: usize, column: usize) -> Result<Option<f64>, String> {
        let declared = self.column(column)?;
        if !matches!(
            declared.kind,
            ColumnKind::F64 | ColumnKind::I64 | ColumnKind::U32
        ) {
            return Err("TypedSlab column is not numeric".into());
        }
        match self.cell(row, column, declared)? {
            Cell::Number(n) => Ok(Some(n)),
            Cell::Null => Ok(None),
            _ => unreachable!("checked numeric column"),
        }
    }

    pub fn bool_at(&self, row: usize, column: usize) -> Result<Option<bool>, String> {
        let declared = self.column(column)?;
        if declared.kind != ColumnKind::Bool {
            return Err("TypedSlab column is not boolean".into());
        }
        match self.cell(row, column, declared)? {
            Cell::Bool(b) => Ok(Some(b)),
            Cell::Null => Ok(None),
            _ => unreachable!("checked boolean column"),
        }
    }

    pub fn str_at(&self, row: usize, column: usize) -> Result<Option<&'a str>, String> {
        let declared = self.column(column)?;
        if declared.kind != ColumnKind::String {
            return Err("TypedSlab column is not a string".into());
        }
        match self.cell(row, column, declared)? {
            Cell::String(s) => Ok(Some(s)),
            Cell::Null => Ok(None),
            _ => unreachable!("checked string column"),
        }
    }

    fn column(&self, index: usize) -> Result<&SlabColumn, String> {
        self.layout
            .columns
            .get(index)
            .ok_or_else(|| "TypedSlab column index out of bounds".into())
    }

    fn check_row(&self, row: usize) -> Result<(), String> {
        if row >= self.count {
            return Err("TypedSlab row index out of bounds".into());
        }
        Ok(())
    }

    fn nulls(&self, start: usize) -> Result<u64, String> {
        if !self.layout.has_null_mask() {
            return Ok(0);
        }
        let mask = get64(self.bytes, start);
        if mask & !self.layout.null_mask != 0 {
            return Err("TypedSlab null mask marks a required or unknown field".into());
        }
        Ok(mask)
    }

    fn cell(&self, row: usize, index: usize, column: &SlabColumn) -> Result<Cell<'a>, String> {
        self.check_row(row)?;
        let start = self.rows + row * self.layout.row_stride;
        if self.nulls(start)? & (1u64 << index) != 0 {
            return Ok(Cell::Null);
        }
        let at = start + column.byte_offset;
        match column.kind {
            ColumnKind::Unit => Ok(Cell::Unit),
            ColumnKind::F64 => {
                let n = f64::from_bits(get64(self.bytes, at));
                if !n.is_finite() {
                    return Err("non-finite TypedSlab number".into());
                }
                Ok(Cell::Number(n))
            }
            ColumnKind::I64 => {
                let n = get64(self.bytes, at) as i64;
                if !(JS_MIN_SAFE_INT..=JS_MAX_SAFE_INT).contains(&n) {
                    return Err("TypedSlab integer exceeds the JavaScript safe range".into());
                }
                Ok(Cell::Number(n as f64))
            }
            ColumnKind::U32 => Ok(Cell::Number(get32(self.bytes, at) as f64)),
            ColumnKind::Bool => match get32(self.bytes, at) {
                0 => Ok(Cell::Bool(false)),
                1 => Ok(Cell::Bool(true)),
                _ => Err("invalid TypedSlab boolean".into()),
            },
            ColumnKind::String => {
                let start = get32(self.bytes, at) as usize;
                let end = start
                    .checked_add(get32(self.bytes, at + 4) as usize)
                    .ok_or("TypedSlab string span overflow")?;
                let (start, end) = if let Some(index) = &self.utf16_index {
                    let boundary = |at| {
                        index
                            .get(at)
                            .copied()
                            .ok_or("TypedSlab UTF-16 span outside string pool")
                    };
                    (boundary(start)?, boundary(end)?)
                } else {
                    (start, end)
                };
                let s = self
                    .pool
                    .get(start..end)
                    .ok_or("TypedSlab string span is out of bounds or splits a character")?;
                Ok(Cell::String(s))
            }
        }
    }

    pub fn decode_row(&self, row: usize) -> Result<Value, String> {
        self.check_row(row)?;
        let fields = self
            .layout
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let value = match self.cell(row, index, column)? {
                    Cell::Null => return Ok(Value::Option(None)),
                    Cell::Unit => Value::Unit,
                    Cell::Number(n) => Value::Number(n),
                    Cell::Bool(b) => Value::Bool(b),
                    Cell::String(s) => Value::str(s),
                };
                Ok(if column.nullable {
                    Value::Option(Some(Rc::new(value)))
                } else {
                    value
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Value::record(fields))
    }

    pub fn decode_all(&self) -> Result<Vec<Value>, String> {
        (0..self.count).map(|row| self.decode_row(row)).collect()
    }
}

pub fn decode_rows(bytes: &[u8], layout: &SlabLayout) -> Result<Vec<Value>, String> {
    SlabView::open(bytes, layout)?.decode_all()
}

fn align(value: usize, alignment: usize) -> usize {
    (value + alignment - 1) & !(alignment - 1)
}

fn as_u32(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "TypedSlab section exceeds u32".into())
}

fn end_of(start: usize, count: usize, stride: usize) -> Result<usize, String> {
    count
        .checked_mul(stride)
        .and_then(|bytes| start.checked_add(bytes))
        .ok_or_else(|| "TypedSlab section size overflow".into())
}

fn get32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn get64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
