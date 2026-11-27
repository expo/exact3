use exact_game_fx::*;

effects! {
    pub SPARKS = Effect::burst(24).life(36).speed(2.0, 5.0).size(0.08, 0.0).additive();
    pub RAIN = Effect::rate(4800.0).life(36).world();
    pub SWISH = TrailEffect::points(24).life(18).width(0.3, 0.0);
}

#[test]
fn law13_refusals_name_code_effect_field_and_fix() {
    let valid = Effect::burst(1).life(1);
    for (effect, code, field) in [
        (Effect::rate(40000.0), "FX01", "rate"),
        (valid.life(0), "FX02", "life"),
        (valid.life_ticks(0.5), "FX02", "life"),
        (valid.jitter(-1.0), "FX03", "jitter"),
        (valid.life(3600).jitter(1.0), "FX04", "life"),
        (Effect::burst(16385), "FX05", "slots"),
        (Effect::rate(15360.0 / 16777216.0), "FX06", "period"),
        (valid.drag(f32::NAN), "FX07", "drag"),
        (valid.picture(4, 1), "FX08", "picture"),
    ] {
        let error = Table::build(&[Named::new("rain", effect.definition())], 60, 4).unwrap_err();
        assert_eq!(
            (error.code, error.effect, error.field),
            (code, "rain", field)
        );
        assert!(!error.fix.is_empty());
    }
    for effect in [
        valid,
        valid.life(3600),
        Effect::burst(16384),
        valid.picture(3, 1),
        Effect::rate(30720.0).life(1),
        Effect::rate(15360.0 / 16777215.0),
    ] {
        Table::build(&[Named::new("edge", effect.definition())], 60, 4).unwrap();
    }
}

#[test]
fn the_macro_builds_one_typed_indexed_table() {
    let table = Table::build(EFFECTS, 60, 1).unwrap();
    assert_eq!((SPARKS.0, RAIN.0, SWISH.0), (0, 1, 2));
    assert_eq!(table.effect(SPARKS).unwrap().slots, 24);
    assert!(table.effect(SWISH).is_err());
    assert_eq!(table.trail(SWISH).unwrap().points, 24);
}

#[test]
fn all_five_rates_are_within_one_percent() {
    for rate in [40.0, 200.0, 520.0, 3200.0, 4800.0] {
        let table = Table::build(
            &[Named::new(
                "stream",
                Effect::rate(rate).life(36).definition(),
            )],
            60,
            1,
        )
        .unwrap();
        let row = table.effect(Id(0)).unwrap();
        assert!((row.drawn_rate / rate - 1.0).abs() <= 0.01);
    }
}

#[test]
fn shader_text_is_hostlessly_validated() {
    exact_game_render_core::validate_shader("particles", format!("{WGSL}\n@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{ return vec4f(fx_motion(0.0, 1.0, -1.0, 0.001, f32(fx_div(1u, i, 0u, 256u, false)))); }}"));
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "particles")]
fn seeded_invalid_text_is_refused() {
    exact_game_render_core::validate_shader(
        "particles",
        WGSL.replace("return age;", "return missing;"),
    );
}

fn fractional_slots_check(slots: u32) {
    assert_eq!(slots, 384, "a one-and-a-half tick life occupies 384 steps");
}
#[test]
fn fractional_life_rounds_in_steps_before_allocating_slots() {
    let table = Table::build(
        &[Named::new(
            "fractional",
            Effect::rate(15360.0).life(1).jitter(0.5).definition(),
        )],
        60,
        1,
    )
    .unwrap();
    let row = table.effect(Id(0)).unwrap();
    fractional_slots_check(row.slots);
    assert_eq!(row.period, 384);
    assert_eq!(row.longest, 2);
}
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a one-and-a-half tick life")]
fn seeded_whole_tick_slot_rounding_is_refused() {
    fractional_slots_check(512);
}

#[test]
fn constant_tables_keep_their_declared_tick_rate_and_packed_payload() {
    effects! { hz: 120;
        pub STREAM = Effect::rate(200.0).life(36);
        pub BURST = Effect::burst(24).life(1).jitter(0.5).picture(0, 1);
        pub TRAIL = TrailEffect::points(3).life(6);
    }
    let (constant, payloads) = EFFECTS.compile(120, 1).unwrap().into_parts();
    let dynamic = Table::build(EFFECTS, 120, 1).unwrap();
    assert_eq!((STREAM.0, BURST.0, TRAIL.0), (0, 1, 2));
    assert_eq!(constant.rows(), dynamic.rows());
    assert_eq!(
        payloads,
        dynamic
            .rows()
            .iter()
            .map(|(_, c)| c.payload())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        EFFECTS.compile(60, 1).unwrap_err().fix,
        "declare effects at this tick rate"
    );
}
