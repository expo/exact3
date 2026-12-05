use exact_engine_api::{Observation, Verdict, Viewport};
use exact_engine_host::{observation_text, valid};

#[test]
fn valid_viewport_rejects_zero_negative_and_non_finite() {
    assert!(valid(Viewport {
        width: 390.,
        height: 844.,
        font: 16.,
    }));
    for bad in [0., -1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(!valid(Viewport {
            width: bad,
            height: 844.,
            font: 16.,
        }));
        assert!(!valid(Viewport {
            width: 390.,
            height: bad,
            font: 16.,
        }));
        assert!(!valid(Viewport {
            width: 390.,
            height: 844.,
            font: bad,
        }));
    }
}

#[test]
fn observation_text_validates_bounds_and_utf8() {
    let bytes = b"hello world";
    let ok = Observation {
        value_offset: 6,
        value_count: 5,
        ..Observation::default()
    };
    assert_eq!(observation_text(ok, bytes), Ok("world"));
    let oob = Observation {
        value_offset: 8,
        value_count: 10,
        ..Observation::default()
    };
    assert_eq!(observation_text(oob, bytes), Err(Verdict::Dropped));
    let invalid = Observation {
        value_offset: 0,
        value_count: 2,
        ..Observation::default()
    };
    assert_eq!(
        observation_text(invalid, &[0xff, 0xfe]),
        Err(Verdict::Dropped)
    );
}
