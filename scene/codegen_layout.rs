use super::{list, s, stored};
use serde_json::Value;
use std::fmt::Write;

pub(super) struct Field<'a> {
    pub name: String,
    pub ty: &'a str,
    pub offset: usize,
    pub width: usize,
    pub count: usize,
}

pub(super) struct Layout<'a> {
    pub name: &'a str,
    pub size: usize,
    pub align: usize,
    pub extent: usize,
    pub fields: Vec<Field<'a>>,
    pub padding: Vec<(String, usize, usize)>,
}

impl<'a> Layout<'a> {
    fn new(row: &'a Value, native: bool, prior: &[Self]) -> Self {
        let name = s(row);
        let extra = row["native_fields"].as_array().filter(|_| native);
        let fields =
            list(&row["fields"]).iter().chain(extra.into_iter().flatten()).flat_map(stored);
        let (mut end, mut align) = (0_usize, 1);
        let mut padding = Vec::new();
        let mut placed = Vec::new();
        for (field, ty, count) in fields {
            let (size, alignment) = match ty {
                "u32" | "f32" | "ColourRole" => (4, 4),
                "u64" | "i64" => (8, 8),
                _ => {
                    let child = prior.iter().find(|r| r.name == ty).unwrap_or_else(|| {
                        panic!("{name}.{field}: {ty} has no published scene layout; use a fixed-width scalar or an earlier record")
                    });
                    (child.size, child.align)
                }
            };
            let size = size * count;
            let offset = end.next_multiple_of(alignment);
            if offset != end {
                padding.push((format!("before_{field}"), end, offset - end));
            }
            end = offset + size;
            align = align.max(alignment);
            placed.push(Field { name: field, ty, offset, width: size, count });
        }
        let size = end.next_multiple_of(align);
        if size != end {
            padding.push(("tail".into(), end, size - end));
        }
        Self { name, size, align, extent: end, fields: placed, padding }
    }

    pub fn rust(&self, rust: &mut String) {
        let Self { name, size, align, fields, padding, extent } = self;
        w!(rust, "impl {name} {{\n/// The size and alignment of a published row.\npub const LAYOUT_SIZE: usize = {size};\npub const LAYOUT_ALIGN: usize = {align};\n");
        if *name == "Header" {
            w!(rust, "/// One header loan, through the last declared field.\npub const LENT_EXTENT: usize = {extent};\n");
        }
        for field in fields {
            let offset = field.name.to_ascii_uppercase();
            w!(rust, "pub const OFFSET_{offset}: usize = {};\n", field.offset);
        }
        w!(rust, "/// Padding spans as (name, offset, length); readers skip these bytes.\npub const LAYOUT_PADDING: &[(&str, usize, usize)] = &{padding:?};\n}}\n");
        w!(rust, "const _: () = {{\nassert!(core::mem::size_of::<{name}>() == {name}::LAYOUT_SIZE);\nassert!(core::mem::align_of::<{name}>() == {name}::LAYOUT_ALIGN);\n");
        for field in fields {
            let offset = field.name.to_ascii_uppercase();
            w!(
                rust,
                "assert!(core::mem::offset_of!({name}, {}) == {name}::OFFSET_{offset});\n",
                field.name
            );
        }
        if *name == "Header" {
            let last = fields.last().expect("Header has declared fields");
            let (field, ty) = (&last.name, super::rust_type(last.ty, last.count));
            w!(rust, "assert!(core::mem::offset_of!({name}, {field}) + core::mem::size_of::<{ty}>() == {name}::LENT_EXTENT);\n");
        }
        let widths = fields
            .iter()
            .map(|field| {
                format!(" + core::mem::size_of::<{}>()", super::rust_type(field.ty, field.count))
            })
            .collect::<String>();
        w!(rust, "let mut covered = 0 {widths};\nlet mut index = 0;\nwhile index < {name}::LAYOUT_PADDING.len() {{\ncovered += {name}::LAYOUT_PADDING[index].2;\nindex += 1;\n}}\nassert!(covered == {name}::LAYOUT_SIZE);\n}};\n");
    }
}

pub(super) fn records<'a>(
    rows: impl IntoIterator<Item = &'a Value>,
    native: bool,
) -> Vec<Layout<'a>> {
    let mut layouts = Vec::new();
    for row in rows {
        layouts.push(Layout::new(row, native, &layouts));
    }
    layouts
}

// Read the declaration and the compiler's layout directly, independently of the
// Kotlin projection and its traversal of nested fields.
pub(super) fn rust_catalogue<'a>(
    rust: &mut String,
    constant: &str,
    module: &str,
    rows: impl IntoIterator<Item = &'a Value>,
    native: bool,
) {
    w!(rust, "#[doc(hidden)]\npub const {constant}: &[{module}::RecordLayout] = &[\n");
    for row in rows {
        let name = s(row);
        w!(rust, "{module}::RecordLayout {{ name: {name:?}, stride: core::mem::size_of::<{name}>(), align: core::mem::align_of::<{name}>(), padding: {name}::LAYOUT_PADDING, fields: &[\n");
        let extra = row["native_fields"].as_array().filter(|_| native);
        let fields = list(&row["fields"]).iter().chain(extra.into_iter().flatten());
        for (field, ty, count) in fields.flat_map(stored) {
            let ty = super::rust_type(ty, count);
            w!(rust, "{module}::FieldLayout {{ name: {field:?}, offset: core::mem::offset_of!({name}, {field}), width: core::mem::size_of::<{ty}>() }},\n");
        }
        w!(rust, "] }},\n");
    }
    w!(rust, "];\n");
}
