pub use exact_style_api::css::wire_codec::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{GridLine, GridTrack, GridTrackMax, GridTrackMin};
    use crate::SCHEMA_DIGEST;

    #[test]
    fn wire_codec_bytes_and_schema_digest_move_as_one_snapshot() {
        let tracks = GridTracks::parse("minmax(80px, 1fr)").unwrap();
        let placement = GridPlacement::parse("auto / span 2").unwrap();
        let mut writer = Writer::new();
        writer.tracks(&tracks);
        writer.placement(&placement);
        assert_eq!(
            writer.into_vec(),
            b"\x11\0\0\0minmax(80px, 1fr)\x0d\0\0\0auto / span 2"
        );
        // build.rs hashes the production codec sources beside the canonical
        // schema. The literal makes an accidental removal of that coupling a
        // test failure whenever the byte snapshot above is intentionally moved.
        // Recomputed when the schema changes; the digest test prints the value.
        assert_eq!(SCHEMA_DIGEST, 0x2517b877a5f52534);
    }

    #[test]
    fn scalars_round_trip() {
        let mut w = Writer::new();
        w.u8(7);
        w.u16(0x1234);
        w.u32(0xdead_beef);
        w.u64(0x0102_0304_0506_0708);
        w.i32(-5);
        w.f32(1.5);
        w.f64(-2.25);
        w.string("héllo");
        let bytes = w.into_vec();
        let mut r = Reader::new(&bytes);
        assert_eq!(r.u8().unwrap(), 7);
        assert_eq!(r.u16().unwrap(), 0x1234);
        assert_eq!(r.u32().unwrap(), 0xdead_beef);
        assert_eq!(r.u64().unwrap(), 0x0102_0304_0506_0708);
        assert_eq!(r.i32().unwrap(), -5);
        assert_eq!(r.f32().unwrap(), 1.5);
        assert_eq!(r.f64().unwrap(), -2.25);
        assert_eq!(r.string().unwrap(), "héllo");
        assert!(r.is_empty());
    }

    #[test]
    fn truncation_reports_shortfall() {
        let bytes = [1u8, 2, 3];
        let mut r = Reader::new(&bytes);
        assert_eq!(
            r.u32(),
            Err(DecodeError::Truncated {
                needed: 4,
                available: 3
            })
        );
    }

    #[test]
    fn env_lengths_round_trip_by_edge() {
        let mut w = Writer::new();
        for (i, edge) in Edge::ALL.iter().enumerate() {
            w.dimension(Dimension::Env(*edge, i as f32 * 1.5));
        }
        let bytes = w.into_vec();
        assert_eq!(bytes[0], 3, "top is kind 3");
        assert_eq!(bytes[15], 6, "left is kind 6");
        let mut r = Reader::new(&bytes);
        for (i, edge) in Edge::ALL.iter().enumerate() {
            assert_eq!(
                r.dimension(StyleId::PaddingTop, false),
                Ok(Dimension::Env(*edge, i as f32 * 1.5))
            );
        }
        let mut r = Reader::new(&[26u8, 0, 0, 0, 0]);
        assert_eq!(
            r.dimension(StyleId::Width, true),
            Err(DecodeError::UnknownDimensionKind(26))
        );
    }

    #[test]
    fn comparisons_round_trip_and_a_malformed_tree_is_refused() {
        let text = "calc(clamp(15px, env(safe-area-inset-bottom), max(60px, 10vh, 5% - env(safe-area-inset-left))) + 59px)";
        let Some(d) = Dimension::parse_calc(text) else {
            panic!("{text}");
        };
        let mut w = Writer::new();
        w.dimension(d.clone());
        let bytes = w.into_vec();
        assert_eq!(bytes[0], 24, "a comparison is kind 24");
        let mut r = Reader::new(&bytes);
        assert_eq!(r.dimension(StyleId::PaddingBottom, false), Ok(d));
        assert!(r.is_empty());
        // Truncated anywhere in the tree: refused, never a partial length.
        for end in 5..bytes.len() {
            assert!(
                Reader::new(&bytes[..end])
                    .dimension(StyleId::PaddingBottom, false)
                    .is_err(),
                "{end}"
            );
        }
        // The leading `f32` is zero.
        let mut prefixed = bytes.clone();
        prefixed[1..5].copy_from_slice(&1.0f32.to_le_bytes());
        assert_eq!(
            Reader::new(&prefixed).dimension(StyleId::Width, true),
            Err(DecodeError::InvalidComparison)
        );
        // Nodes (`style::calc::wire`): a value, `env(safe-area-inset-top)`,
        // and a list node of its children
        let value = |v: f64, unit: u8| {
            let mut b = vec![0];
            b.extend_from_slice(&v.to_le_bytes());
            b.push(unit);
            b
        };
        let px = |v: f64| value(v, 2);
        let top = || vec![1, 0];
        let list = |tag: u8, children: Vec<Vec<u8>>| {
            let mut b = vec![tag, children.len() as u8];
            children.into_iter().for_each(|c| b.extend(c));
            b
        };
        let min = |children: Vec<Vec<u8>>| list(6, children);
        let tree = |tree: Vec<u8>| {
            let mut bytes = vec![24, 0, 0, 0, 0];
            bytes.extend(tree);
            Reader::new(&bytes).dimension(StyleId::Width, true)
        };
        assert!(
            tree(min(vec![px(1.0), top()])).is_ok(),
            "min(1px, env(safe-area-inset-top))"
        );
        // A NaN is a value inside a tree (CSS Values 4 §10.9.2)
        assert!(tree(min(vec![px(f64::NAN), top()])).is_ok());
        let refused = Err(DecodeError::InvalidComparison);
        for (bytes, why) in [
            (min(vec![top()]), "a min() of one is its argument"),
            (min(vec![]), "an empty min()"),
            (
                min(vec![px(1.0), px(2.0)]),
                "a tree that reads nothing is points",
            ),
            (list(2, vec![top(), px(1.0)]), "a sum out of order"),
            (
                list(2, vec![px(1.0), top()]),
                "a compact form's tree travels as that form",
            ),
            (
                [vec![8, 1], px(1.0), vec![0, 1], top()].concat(),
                "clamp()'s value is not none",
            ),
            (list(10, vec![top()]), "an unknown node"),
            (vec![1, 24], "an unknown env() tag"),
        ] {
            assert_eq!(tree(bytes), refused, "{why}");
        }
        // Levels and values as the parser counts them: 32 nested min() are
        // 32 levels and 33 are past them; 32 values in one min(), not 33
        let nested = |levels: usize| {
            let mut deep = top();
            for _ in 1..levels {
                deep = min(vec![top(), deep]);
            }
            tree(deep)
        };
        assert!(nested(32).is_ok());
        assert_eq!(nested(33), refused);
        assert!(tree(min((0..32).map(|_| top()).collect())).is_ok());
        assert_eq!(tree(min((0..33).map(|_| top()).collect())), refused);
    }

    #[test]
    fn calc_lengths_round_trip_with_both_terms() {
        let mut w = Writer::new();
        w.dimension(Dimension::Calc(100.0, -89.0));
        w.dimension(Dimension::Calc(-12.5, 0.25));
        let bytes = w.into_vec();
        assert_eq!(bytes.len(), 18, "kind, percent, points");
        assert_eq!(bytes[0], 7, "calc is kind 7");
        let mut r = Reader::new(&bytes);
        assert_eq!(
            r.dimension(StyleId::Width, true),
            Ok(Dimension::Calc(100.0, -89.0))
        );
        assert_eq!(
            r.dimension(StyleId::PaddingTop, false),
            Ok(Dimension::Calc(-12.5, 0.25))
        );
        assert!(r.is_empty());
        let mut w = Writer::new();
        w.dimension(Dimension::Calc(50.0, f32::NAN));
        let bytes = w.into_vec();
        assert_eq!(
            Reader::new(&bytes).dimension(StyleId::Width, true),
            Err(DecodeError::NonFinite(StyleId::Width))
        );
        let mut r = Reader::new(&bytes[..5]);
        assert!(matches!(
            r.dimension(StyleId::Width, true),
            Err(DecodeError::Truncated { .. })
        ));
    }

    #[test]
    fn auto_is_rejected_where_not_admitted() {
        let mut w = Writer::new();
        w.dimension(Dimension::Auto);
        let bytes = w.into_vec();
        let mut r = Reader::new(&bytes);
        assert_eq!(
            r.dimension(StyleId::PaddingTop, false),
            Err(DecodeError::AutoNotAdmitted {
                style: StyleId::PaddingTop
            })
        );
        let mut r = Reader::new(&bytes);
        assert_eq!(r.dimension(StyleId::Width, true), Ok(Dimension::Auto));
    }

    #[test]
    fn tracks_and_placement_round_trip() {
        let tracks = GridTracks::from_tracks(vec![
            GridTrack::Fr(1.0),
            GridTrack::Points(20.0),
            GridTrack::Percent(50.0),
            GridTrack::Auto,
            GridTrack::MinContent,
            GridTrack::MaxContent,
            GridTrack::MinMax(GridTrackMin::Points(80.0), GridTrackMax::Fr(1.0)),
        ]);
        let placement = GridPlacement {
            start: GridLine::Line(2),
            end: GridLine::Span(10_000),
        };
        let mut w = Writer::new();
        w.tracks(&tracks);
        w.placement(&placement);
        let bytes = w.into_vec();
        let mut r = Reader::new(&bytes);
        assert_eq!(r.tracks().unwrap(), tracks);
        assert_eq!(r.placement().unwrap(), placement);

        for css in ["rail / auto", "\\31 foo / 2"] {
            let placement = GridPlacement::parse(css).unwrap();
            let mut w = Writer::new();
            w.placement(&placement);
            assert_eq!(Reader::new(&w.into_vec()).placement().unwrap(), placement);
        }

        let mut w = Writer::new();
        w.tracks(&GridTracks::from_tracks(vec![GridTrack::Points(-1.0)]));
        assert_eq!(
            Reader::new(&w.into_vec()).tracks(),
            Err(DecodeError::InvalidGridTrack)
        );
    }

    #[test]
    fn reserved_mask_bits_are_rejected() {
        // With the rows exactly filling the mask's words there is no
        // reserved bit to set.
        if StyleMask::RESERVED == StyleMask::EMPTY {
            return;
        }
        let mut w = Writer::new();
        w.style_mask(StyleMask::RESERVED);
        let bytes = w.into_vec();
        assert_eq!(
            Reader::new(&bytes).style_mask(),
            Err(DecodeError::ReservedMaskBits)
        );
        let mut w = Writer::new();
        w.style_mask(StyleMask::ALL);
        let bytes = w.into_vec();
        assert_eq!(Reader::new(&bytes).style_mask(), Ok(StyleMask::ALL));
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let mut w = Writer::new();
        w.u32(2);
        w.bytes(&[0xff, 0xfe]);
        let bytes = w.into_vec();
        assert_eq!(Reader::new(&bytes).string(), Err(DecodeError::InvalidUtf8));
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::*;
    #[test]
    fn viewport_dimensions_round_trip() {
        for unit in crate::ViewportUnit::ALL {
            let value = Dimension::Viewport(unit, 10.0);
            let mut writer = Writer::new();
            writer.dimension(value.clone());
            let bytes = writer.into_vec();
            assert_eq!(
                Reader::new(&bytes).dimension(StyleId::Width, true).unwrap(),
                value
            );
        }
    }
}
