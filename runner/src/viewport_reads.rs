//! Viewport media-query read analysis, re-exported from [`exact_plan_analysis::viewport_reads`].
pub use exact_plan_analysis::viewport_reads::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Posture;
    use exact_kernel::{NodeType, PropId};
    use exact_plan::{asm::Asm, builder::PlanBuilder, BindingKind, BindingsRow, Stdlib};

    fn displayed_fact(
        fact: &str,
        kind: TypeKind,
        expression: impl FnOnce(&mut PlanBuilder, &mut Asm),
    ) -> Reads {
        let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
        let ty = b.primitive(kind);
        let viewport = b.record("Viewport", &[(fact, ty)]);
        let resource = b.resource("viewport", SOURCE, &[], viewport, None);
        let mut a = Asm::default();
        a.load_resource(resource).field(0);
        expression(&mut b, &mut a);
        a.call(Stdlib::ToString);
        let expr = b.code(a);
        b.node(
            NodeType::Text as u8,
            None,
            None,
            0,
            &[BindingsRow {
                kind: BindingKind::Prop,
                id: PropId::Text as u16,
                expr,
                written: true,
            }],
            &[],
            None,
        );
        Reads::of(&b.finish().unwrap())
    }

    #[test]
    fn posture_comparison_holds_without_media() {
        let fact = "devicePosture";
        let reads = displayed_fact(fact, TypeKind::String, |b, a| {
            a.str(b.str("folded")).op(Opcode::Eq, &[]);
        });
        assert!(reads.media_for(fact).is_none());
        let comparisons = reads.comparisons_for(fact).unwrap();
        assert_eq!(comparisons.len(), 1);
        let comparison = &comparisons[0];
        assert_eq!(comparison.fact, fact);
        assert_eq!(comparison.op, Opcode::Eq);
        assert_eq!(comparison.constant, Constant::Str("folded".into()));

        let flat = Viewport::sized(800.0, 600.0);
        let mut folded = flat;
        folded.fold.posture = Posture::Folded;
        assert!(comparison.holds(&folded));
        assert!(!comparison.holds(&flat));
    }

    #[test]
    fn segment_comparison_changes_at_its_boundary() {
        let fact = "horizontalViewportSegments";
        let reads = displayed_fact(fact, TypeKind::Number, |_, a| {
            a.number(3.0).op(Opcode::Lt, &[]);
        });
        assert!(reads.media_for(fact).is_none());
        let comparisons = reads.comparisons_for(fact).unwrap();
        assert_eq!(comparisons.len(), 1);
        let comparison = &comparisons[0];
        assert_eq!(comparison.fact, fact);
        assert_eq!(comparison.op, Opcode::Lt);
        assert_eq!(comparison.constant, Constant::Number(3.0));

        for (cols, expected) in [(1, true), (2, true), (3, false)] {
            let mut viewport = Viewport::sized(800.0, 600.0);
            viewport.fold.cols = cols;
            assert_eq!(comparison.holds(&viewport), expected, "{cols} columns");
        }
    }

    #[test]
    fn displayed_segment_count_reads_the_whole_fact() {
        let fact = "horizontalViewportSegments";
        let reads = displayed_fact(fact, TypeKind::Number, |_, _| {});
        assert!(reads.reads(fact));
        assert!(reads.comparisons_for(fact).is_none());
    }

    #[test]
    fn unread_fact_has_an_empty_comparison_list() {
        let reads = displayed_fact("width", TypeKind::Number, |_, _| {});
        assert_eq!(reads.comparisons_for("height"), Some(vec![]));
        assert_eq!(Reads::default().comparisons_for("height"), Some(vec![]));
    }

    #[test]
    fn width_comparison_agrees_with_media() {
        let reads = displayed_fact("width", TypeKind::Number, |_, a| {
            a.number(640.0).op(Opcode::Ge, &[]);
        });
        let media = reads.media_for("width").unwrap();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0].query, "(width >= 640px)");
        let comparisons = reads.comparisons_for("width").unwrap();
        assert_eq!(comparisons.len(), 1);
        assert_eq!(comparisons[0].fact, media[0].fact);
        assert_eq!(comparisons[0].op, media[0].op);
        assert_eq!(comparisons[0].constant, media[0].constant);
    }

    #[test]
    fn selected_handler_ids_preserve_shared_action_argument_ownership() {
        let mut b = PlanBuilder::new(0, 1);
        let number = b.primitive(TypeKind::Number);
        let viewport = b.record("Viewport", &[("width", number), ("height", number)]);
        let resource = b.resource("viewport", SOURCE, &[], viewport, None);
        let mut a = Asm::default();
        a.op(Opcode::LoadParam, &[exact_plan::asm::Arg::U16(0)])
            .number(640.0)
            .op(Opcode::Ge, &[]);
        let body = b.code(a);
        let action = b.action("compare", &[("size", number)], &[], body);
        let mut args = Vec::new();
        for field in [0, 1] {
            let mut a = Asm::default();
            a.load_resource(resource).field(field);
            let arg = b.code(a);
            args.push(arg);
            b.node(
                exact_kernel::NodeType::Pressable as u8,
                None,
                None,
                field as u32,
                &[],
                &[(exact_plan::EventKind::Press, action, &[arg])],
                None,
            );
        }
        let plan = b.finish().unwrap();
        let accepts = |handlers: &[HandlersId]| {
            let reads = Reads::of_codes(&plan, &[body, args[0]], handlers);
            reads.reads("width")
                && !reads.reads("height")
                && reads.media_for("width").is_some_and(|m| m.len() == 1)
        };
        assert!(accepts(&[HandlersId(0)]));
        assert!(
            !accepts(&[HandlersId(0), HandlersId(1)]),
            "unselected argument must not affect the painted document"
        );
    }
    #[test]
    fn seeded_fact_summaries_preserve_comparisons_through_locals_and_settled_derives() {
        for local in [false, true] {
            let mut b = PlanBuilder::new(0, 1);
            let number = b.primitive(TypeKind::Number);
            let viewport = b.record("Viewport", &[("width", number), ("height", number)]);
            let resource = b.resource("viewport", SOURCE, &[], viewport, None);
            let mut a = Asm::default();
            a.load_resource(resource).field(0);
            let body = b.code(a);
            let width = b.derive("width", number, body);
            let mut a = Asm::default();
            a.load_derive(width);
            if local {
                a.op(Opcode::BindLocal, &[])
                    .op(Opcode::LoadLocal, &[exact_plan::asm::Arg::U16(0)]);
            }
            a.number(640.0).op(Opcode::Ge, &[]);
            if local {
                a.op(Opcode::DropLocal, &[]);
            }
            let compare = b.code(a);
            let mut a = Asm::default();
            a.load_resource(resource).field(1);
            let shown = b.code(a);
            let plan = b.finish().unwrap();
            let reads = Reads::of_codes(&plan, &[compare, shown], &[]);
            let accepts = |reads: &Reads| {
                reads
                    .media_for("width")
                    .is_some_and(|media| media.len() == 1 && media[0].query == "(width >= 640px)")
                    && reads.media_for("height").is_none()
            };
            assert!(accepts(&reads));
            let mut seed = reads;
            seed.facts[0] = Some(Read::Whole);
            assert!(!accepts(&seed), "whole fact refuses equal-comparison class");
        }
    }
    #[test]
    fn a_straight_line_body_returns_its_first_return_operand() {
        for executable in [false, true] {
            let mut b = PlanBuilder::new(0, 1);
            let number = b.primitive(TypeKind::Number);

            let viewport = b.record("Viewport", &[("width", number)]);
            let resource = b.resource("viewport", SOURCE, &[], viewport, None);
            let mut a = Asm::default();
            a.load_resource(resource)
                .field(0)
                .op(Opcode::Return, &[])
                .number(640.0);
            let body = b.code(a);
            let row = b.derive("width", number, body);
            if executable {
                b.set_derive_unsettled(row, None);
            }
            let mut a = Asm::default();
            a.load_derive(row);
            if executable {
                a.number(640.0).op(Opcode::Ge, &[]);
            }
            let root = b.code(a);
            let reads = Reads::of_codes(&b.finish().unwrap(), &[root], &[]);
            assert!(reads.reads("width"));
            if executable {
                assert_eq!(reads.media().unwrap()[0].query, "(width >= 640px)");
            } else {
                assert!(reads.media().is_none());
                assert_ne!(
                    reads.key(&Viewport::sized(800.0, 900.0)),
                    reads.key(&Viewport::sized(900.0, 900.0))
                );
            }
        }
    }
}
