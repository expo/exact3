mod hooks;

use hooks::attach;
use std::{env, fs, io, path::Path};

fn visit(
    from: &Path,
    to: &Path,
    relative: &Path,
    transform: &impl Fn(&Path, String) -> String,
) -> io::Result<()> {
    let source = from.join(relative);
    if source.is_dir() {
        fs::create_dir_all(to.join(relative))?;
        for entry in fs::read_dir(source)? {
            visit(from, to, &relative.join(entry?.file_name()), transform)?;
        }
    } else {
        let text = fs::read_to_string(source)?;
        fs::write(to.join(relative), transform(relative, text))?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let vendor = Path::new("../../../vendor/taffy");
    println!("cargo:rerun-if-changed={}/src", vendor.display());
    println!("cargo:rerun-if-changed={}/README.md", vendor.display());
    println!("cargo:rerun-if-changed=hooks.rs");
    println!("cargo:rerun-if-changed=src/grid_bases.rs");
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("source");
    visit(vendor, &out, Path::new("src"), &add_grid_hooks)?;
    fs::copy(vendor.join("README.md"), out.join("README.md"))?;
    Ok(())
}

fn add_grid_hooks(path: &Path, source: String) -> String {
    let hook = |anchor: &str, replacement: &str| {
        attach(&source, anchor, replacement).unwrap_or_else(|error| {
            panic!("{}: {error}", path.display());
        })
    };
    match path {
        p if p == Path::new("src/tree/traits.rs") => hook(
            "    /// Set the node's unrounded layout\n    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout);",
            r#"    /// Trial hook before a baseline's dry child layout.
    fn grid_baseline_probe(&mut self, _node: NodeId) {}

    /// Trial hook before final item sizing probes.
    fn grid_item_sizing(&mut self, _node: NodeId) {}

    /// Trial hook after sizing probes and before copied alignment.
    /// Return the model's final size so it is not clamped a second time.
    fn grid_item_final(
        &mut self,
        _node: NodeId,
        _input: LayoutInput,
        _area: crate::geometry::Rect<f32>,
        _stretch: Size<bool>,
    ) -> Option<LayoutOutput> {
        None
    }

    /// Whether to export independently definite item percent bases to this tree.
    fn reads_grid_item_bases(&self) -> bool { false }

    /// A cell axis is absent while any spanned track on it can still change.
    fn grid_item_bases(&mut self, _node: NodeId, _bases: Size<Option<f32>>) {}

    /// Trial count of track and span records visited for the definite bases.
    fn grid_basis_records(&mut self, _records: usize, _spans: usize) {}

    /// Trial count of explicit and implicit track entries, including gutters.
    fn grid_track_entries(&mut self, _entries: usize) {}

    /// Set the node's unrounded layout
    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout);"#,
        ),
        p if p == Path::new("src/compute/grid/track_sizing.rs") => hook(
            "            let measured_size_and_baselines = tree.perform_child_layout(",
            "            tree.grid_baseline_probe(item.node);\n            let measured_size_and_baselines = tree.perform_child_layout(",
        ),
        p if p == Path::new("src/compute/grid/mod.rs") => hook(
            "    // Determine if the grid has any baseline aligned items",
            r#"    tree.grid_track_entries(columns.len() + rows.len());
    if tree.reads_grid_item_bases() {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/grid_bases.rs"));
    }

    // Determine if the grid has any baseline aligned items"#,
        ),
        p if p == Path::new("src/compute/grid/alignment.rs") => {
            let source = hook(
                "    drop(style);\n\n    let grid_area_minus_item_margins_size",
                "    drop(style);\n    tree.grid_item_sizing(node);\n\n    let grid_area_minus_item_margins_size",
            );
            attach(
                &source,
                r#"    let layout_output = tree.perform_child_layout(
        node,
        size,
        grid_area_size.map(Option::Some),
        grid_area_minus_item_margins_size.map(AvailableSpace::Definite),
        SizingMode::InherentSize,
        Line::FALSE,
    );

    // Resolve final size
    let Size { width, height } = size.unwrap_or(layout_output.size).maybe_clamp(min_size, max_size);"#,
                r#"    let available_space = grid_area_minus_item_margins_size.map(AvailableSpace::Definite);
    let parent_size = grid_area_size.map(Some);
    let model_output = tree.grid_item_final(
        node,
        crate::LayoutInput {
            known_dimensions: size,
            known_dimensions_are_definite: Size { width: true, height: true },
            parent_size,
            available_space,
            sizing_mode: SizingMode::InherentSize,
            axis: crate::RequestedAxis::Both,
            run_mode: crate::RunMode::PerformLayout,
            vertical_margins_are_collapsible: Line::FALSE,
        },
        grid_area,
        Size {
            width: alignment_styles.horizontal == AlignSelf::STRETCH,
            height: alignment_styles.vertical == AlignSelf::STRETCH,
        },
    );
    let layout_output = model_output.unwrap_or_else(|| {
        tree.perform_child_layout(node, size, parent_size, available_space, SizingMode::InherentSize, Line::FALSE)
    });
    let Size { width, height } = if model_output.is_some() {
        layout_output.size
    } else {
        size.unwrap_or(layout_output.size).maybe_clamp(min_size, max_size)
    };"#,
            )
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        }
        _ => source,
    }
}
