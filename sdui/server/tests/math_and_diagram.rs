//! Slice 3b integration & W1 seeded verification tests:
//! Declarative `<math>` (server TeX -> binary MathBox AST, pure-Rust P9 box layout across
//! 17 pt..106 pt AX5 Dynamic Type + Bold Text with zero glyph overlap, VectorScene rules)
//! and declarative `<diagram>` (flowchart, sequence, state deterministic auto-layout).

use exact_sdui_server::{
    compile_tex_to_wire, layout_diagram, lower_math_rules_to_vector, parse_tex_to_math_ast,
    DiagramEdge, DiagramKind, DiagramNode, DiagramSpec, JsonlCompiler, MAX_DIAGRAM_EDGES,
    MAX_DIAGRAM_NODES,
};
use exact_sdui_wire::math_layout::{
    decode_math_ast, layout_math, GlyphMetrics, MathTextMeasurer, PositionedTextRun,
};
use exact_vector::record::validate_runtime_wire;

struct ProportionalMeasurer;

impl MathTextMeasurer for ProportionalMeasurer {
    fn measure(&self, text: &str, font_size_pt: f32, bold: bool) -> GlyphMetrics {
        let weight_scale = if bold { 1.12 } else { 1.0 };
        let char_count = text.chars().count().max(1) as f32;
        GlyphMetrics {
            width: char_count * font_size_pt * 0.62 * weight_scale,
            ascent: font_size_pt * 0.82,
            descent: font_size_pt * 0.22,
        }
    }
}

fn assert_no_glyph_overlap(runs: &[PositionedTextRun], font_pt: f32, bold: bool) {
    let eps = 0.01f32;
    for i in 0..runs.len() {
        for j in (i + 1)..runs.len() {
            let a = &runs[i];
            let b = &runs[j];
            let sep_x = a.x + a.width <= b.x + eps || b.x + b.width <= a.x + eps;
            let sep_y = a.y + a.height <= b.y + eps || b.y + b.height <= a.y + eps;
            assert!(
                sep_x || sep_y,
                "Glyph overlap at {font_pt}pt bold={bold}: `{}` ({:?}) overlaps `{}` ({:?})",
                a.text,
                (a.x, a.y, a.width, a.height),
                b.text,
                (b.x, b.y, b.width, b.height)
            );
        }
    }
}

#[test]
fn math_box_layout_scales_from_17pt_to_106pt_ax5_bold_with_zero_glyph_overlap() {
    let equations = [
        r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
        r"\sum_{i=1}^{n} x_i^2 = \int_0^{\infty} e^{-t} dt",
        r"\sqrt[3]{\frac{x + 1}{y - 1}} + \begin{pmatrix} a & b \\ c & d \end{pmatrix}",
    ];
    let measurer = ProportionalMeasurer;
    for tex in equations {
        let ast = parse_tex_to_math_ast(tex).unwrap();
        let wire = compile_tex_to_wire(tex).unwrap();
        let decoded = decode_math_ast(&wire).unwrap();
        assert_eq!(ast, decoded);
        for &pt in &[17.0f32, 28.0, 53.0, 106.0] {
            for bold in [false, true] {
                let lay = layout_math(&decoded, pt, bold, &measurer);
                assert!(lay.width > 0.0 && lay.height > 0.0);
                assert!(!lay.runs.is_empty());
                assert_no_glyph_overlap(&lay.runs, pt, bold);
                let rule_vec = lower_math_rules_to_vector(&lay).unwrap();
                assert!(validate_runtime_wire(&rule_vec).is_ok());
            }
        }
    }
}

#[test]
fn seeded_math_depth_and_command_bombs_fail_closed() {
    // Seeded nesting depth > 12 must be refused.
    let mut deep = "x".to_string();
    for _ in 0..15 {
        deep = format!(r"\frac{{{deep}}}{{2}}");
    }
    assert!(parse_tex_to_math_ast(&deep).is_err());

    // Seeded > 4 KiB TeX input must be refused.
    let huge = "x+".repeat(2500);
    assert!(parse_tex_to_math_ast(&huge).is_err());

    // Seeded unsupported/raw TeX macro must be refused.
    assert!(parse_tex_to_math_ast(r"\href{javascript:alert(1)}{click}").is_err());
    assert!(parse_tex_to_math_ast(r"\input{/etc/passwd}").is_err());

    // Seeded trailing tokens (unmatched `}` or stray `&` / `\\`) must be refused.
    assert!(parse_tex_to_math_ast("x} + 999").is_err());
    assert!(parse_tex_to_math_ast("a & b").is_err());
    assert!(parse_tex_to_math_ast(r"a \\ b").is_err());
}

#[test]
fn diagrams_flowchart_sequence_and_state_layout_deterministically_and_enforce_bounds() {
    let specs = [
        DiagramSpec {
            kind: DiagramKind::Flowchart,
            nodes: vec![
                DiagramNode {
                    id: "a".into(),
                    label: "Request".into(),
                },
                DiagramNode {
                    id: "b".into(),
                    label: "Validate".into(),
                },
                DiagramNode {
                    id: "c".into(),
                    label: "Render".into(),
                },
            ],
            edges: vec![
                DiagramEdge {
                    from: "a".into(),
                    to: "b".into(),
                    label: Some("HTTPS".into()),
                },
                DiagramEdge {
                    from: "b".into(),
                    to: "c".into(),
                    label: Some("X3WD".into()),
                },
                // Back-edge must terminate deterministically without cycling forever.
                DiagramEdge {
                    from: "c".into(),
                    to: "a".into(),
                    label: Some("Retry".into()),
                },
            ],
        },
        DiagramSpec {
            kind: DiagramKind::Sequence,
            nodes: vec![
                DiagramNode {
                    id: "u".into(),
                    label: "Client".into(),
                },
                DiagramNode {
                    id: "s".into(),
                    label: "Server".into(),
                },
            ],
            edges: vec![
                DiagramEdge {
                    from: "u".into(),
                    to: "s".into(),
                    label: Some("GET".into()),
                },
                DiagramEdge {
                    from: "s".into(),
                    to: "s".into(),
                    label: Some("Lower".into()),
                },
                DiagramEdge {
                    from: "s".into(),
                    to: "u".into(),
                    label: Some("X3RS".into()),
                },
            ],
        },
        DiagramSpec {
            kind: DiagramKind::State,
            nodes: vec![
                DiagramNode {
                    id: "s0".into(),
                    label: "Streaming".into(),
                },
                DiagramNode {
                    id: "s1".into(),
                    label: "Mounted".into(),
                },
                DiagramNode {
                    id: "s2".into(),
                    label: "Quarantined".into(),
                },
            ],
            edges: vec![
                DiagramEdge {
                    from: "s0".into(),
                    to: "s1".into(),
                    label: Some("done".into()),
                },
                DiagramEdge {
                    from: "s0".into(),
                    to: "s2".into(),
                    label: Some("fault".into()),
                },
            ],
        },
    ];
    for spec in &specs {
        let first = layout_diagram(spec).unwrap();
        let second = layout_diagram(spec).unwrap();
        assert_eq!(first, second, "diagram layout must be deterministic");
        assert!(validate_runtime_wire(&first.wire).is_ok());
        assert!(!first.labels.is_empty());
    }

    // Seeded > 64 nodes must fail closed.
    let too_many_nodes = DiagramSpec {
        kind: DiagramKind::Flowchart,
        nodes: (0..=MAX_DIAGRAM_NODES)
            .map(|i| DiagramNode {
                id: format!("n{i}"),
                label: format!("N{i}"),
            })
            .collect(),
        edges: Vec::new(),
    };
    assert!(layout_diagram(&too_many_nodes).is_err());

    // Seeded > 128 edges must fail closed.
    let too_many_edges = DiagramSpec {
        kind: DiagramKind::Flowchart,
        nodes: vec![
            DiagramNode {
                id: "a".into(),
                label: "A".into(),
            },
            DiagramNode {
                id: "b".into(),
                label: "B".into(),
            },
        ],
        edges: (0..=MAX_DIAGRAM_EDGES)
            .map(|_| DiagramEdge {
                from: "a".into(),
                to: "b".into(),
                label: None,
            })
            .collect(),
    };
    assert!(layout_diagram(&too_many_edges).is_err());
}

#[test]
fn jsonl_streams_math_and_diagram_leaves_into_sealed_x3wd_skeleton() {
    use exact_sdui_host::ffi::{
        exact_sdui_copy_arena_leaf_scene, exact_sdui_host_create, exact_sdui_host_destroy,
        exact_sdui_mount_x3wd_widget, SDUI_ERR_BUFFER_TOO_SMALL, SDUI_ERR_INVALID_DATA, SDUI_OK,
    };
    use exact_sdui_host::{decode_sdv1, SDV1_FLAG_CENTERED};

    let jsonl = r#"
{"op":"init","id":"stem","title":"Quadratic & Flow"}
{"op":"node","id":"root","kind":"column"}
{"op":"node","id":"m1","parent":"root","kind":"math","tex":"\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}"}
{"op":"node","id":"d1","parent":"root","kind":"diagram","diagramKind":"flowchart","nodes":[{"id":"a","label":"Start"},{"id":"b","label":"End"}],"edges":[{"from":"a","to":"b","label":"next"}]}
{"op":"done"}
"#;
    let (frames, degraded) = JsonlCompiler::compile_document(jsonl).unwrap();
    assert_eq!(degraded, 0);
    assert!(frames.len() >= 3);

    let skel_frame = frames
        .iter()
        .find(|f| f.bytes.get(5) == Some(&2))
        .expect("sealed Skeleton frame");

    unsafe {
        let host = exact_sdui_host_create(777, 0x1234, 844.0);
        assert!(!host.is_null());
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                5,
                1,
                0x5555,
                skel_frame.bytes.as_ptr(),
                skel_frame.bytes.len(),
                b"fb".as_ptr(),
                2,
            ),
            SDUI_OK
        );

        // Node 1 is `<math>` (`m1`), Node 2 is `<diagram>` (`d1`), Node 0 is root `<column>`.
        let mut len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(host, 5, 1, 17.0, std::ptr::null_mut(), 0, &mut len),
            SDUI_ERR_BUFFER_TOO_SMALL
        );
        assert!(len > 18);
        let mut buf = vec![0u8; len];
        let mut written = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(
                host,
                5,
                1,
                17.0,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written
            ),
            SDUI_OK
        );
        let math_scene = decode_sdv1(&buf[..written]).expect("valid math SDV1");
        assert!(validate_runtime_wire(&math_scene.vector_wire).is_ok());
        let math_texts: Vec<&str> = math_scene.runs.iter().map(|r| r.text.as_str()).collect();
        assert!(
            math_texts.iter().any(|t| t.contains('b')),
            "expected math runs with 'b', got: {math_texts:?}"
        );
        assert!(
            math_texts.iter().any(|t| t.contains('4')),
            "expected math runs with '4', got: {math_texts:?}"
        );
        assert!(math_scene.width > 24.0 && math_scene.height > 24.0);

        // Node 2 is `<diagram>` (`d1`): verify embedded VectorRecord + centered DGL1 labels!
        len = 0;
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(host, 5, 2, 17.0, std::ptr::null_mut(), 0, &mut len),
            SDUI_ERR_BUFFER_TOO_SMALL
        );
        let mut dbuf = vec![0u8; len];
        let mut dw = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(
                host,
                5,
                2,
                17.0,
                dbuf.as_mut_ptr(),
                dbuf.len(),
                &mut dw
            ),
            SDUI_OK
        );
        let diag_scene = decode_sdv1(&dbuf[..dw]).expect("valid diagram SDV1");
        assert!(validate_runtime_wire(&diag_scene.vector_wire).is_ok());
        let diag_texts: Vec<&str> = diag_scene.runs.iter().map(|r| r.text.as_str()).collect();
        assert!(
            diag_texts.contains(&"Start"),
            "missing Start: {diag_texts:?}"
        );
        assert!(diag_texts.contains(&"End"), "missing End: {diag_texts:?}");
        assert!(diag_texts.contains(&"next"), "missing next: {diag_texts:?}");
        assert!(diag_scene
            .runs
            .iter()
            .all(|r| (r.flags & SDV1_FLAG_CENTERED) != 0));

        // Seeded refusals: non-leaf container node 0 and NaN font_size_pt must fail closed!
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(
                host,
                5,
                0,
                17.0,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written
            ),
            SDUI_ERR_INVALID_DATA
        );
        assert_eq!(
            exact_sdui_copy_arena_leaf_scene(
                host,
                5,
                1,
                f32::NAN,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written
            ),
            SDUI_ERR_INVALID_DATA
        );

        exact_sdui_host_destroy(host);
    }
}
