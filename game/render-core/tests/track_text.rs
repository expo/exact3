//! The core's track text is valid WGSL in a producer's vertex stage, after the
//! prelude, which holds none of it (LLP 1183.008.004 G2); so is another crate's
//! definition made the same way. Each `seeded_` test is a failure the validator
//! refuses.
use exact_game_core::TRACK_WGSL;
fn validate_shader(name: &str, source: impl AsRef<str>) {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let whole = exact_game_render_core::Shader::assemble("snippet", source.as_ref());
    let module = naga::front::wgsl::parse_str(&whole.text).unwrap_or_else(|error| {
        panic!(
            "effect `{name}`, WGSL diagnostic: {}",
            error.emit_to_string(&whole.text)
        )
    });
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|error| {
            panic!("effect `{name}` has an invalid signature or module: {error}")
        });
}

/// A minimal vertex stage after `text` that calls the track functions with the
/// frame's phase.
fn stage(text: &str) -> String {
    format!(
        "{text}
@vertex
fn track_check(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {{
    let fraction = exact_track_fraction(index, 1u, exact_globals.phase, 7u, 0u, 32768u, 10u,
        index % 5u, index > 3u);
    let colour = exact_track_colour(0xff000000u, 0xffffffffu, fraction, 3u);
    return vec4f(exact_track_f32(0.0, 1.0, fraction, 2u), unpack4x8unorm(colour).xyz);
}}
"
    )
}

#[test]
fn the_track_text_is_valid_after_the_prelude() {
    validate_shader("tracks", stage(TRACK_WGSL));
}

/// Text the prelude also held would be defined twice.
#[test]
#[should_panic(expected = "tracks")]
fn seeded_track_text_in_the_prelude_is_refused() {
    validate_shader("tracks", stage(&format!("{TRACK_WGSL}{TRACK_WGSL}")));
}

mod cast {
    exact_game_core::math::shader_fns! {
        fn exact_track_cast(x: u32) -> f32 {
            return x as f32;
        }
    }
}

/// Rust that is not also WGSL compiles, and the validator refuses its text.
#[test]
#[should_panic(expected = "cast")]
fn seeded_a_definition_outside_the_shared_language_is_refused() {
    assert_eq!(cast::exact_track_cast(3), 3.0);
    let source = format!(
        "{}\n@vertex\nfn v() -> @builtin(position) vec4f {{ return vec4f(exact_track_cast(1u)); }}",
        cast::TEXT
    );
    validate_shader("cast", source);
}

mod particle {
    exact_game_core::math::shader_fns! {
        /// A particle's height `age` ticks after it was thrown.
        fn particle_height(lift: f32, fall: f32, age: u32) -> f32 {
            let t = f32(age);
            return lift * t - fall * t * t;
        }
    }
}

#[test]
fn another_crates_definition_is_valid_text() {
    let source = format!(
        "{}\n@vertex\nfn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{ \
         return vec4f(particle_height(2.0, 0.5, i)); }}",
        particle::TEXT
    );
    validate_shader("particle", source);
    assert_eq!(particle::particle_height(2.0, 0.5, 2), 2.0);
}

mod constant {
    exact_game_core::math::shader_fns! {
        /// 2^24 + 1 - (2^24 - 1) - 1, all constant: 0 in `f32`, 1 in a wider float.
        /// The lint folds it as `f32` and finds the sides equal: that is the case.
        #[allow(clippy::eq_op)]
        fn exact_constant_example() -> f32 {
            return (16777216.0f32 + 1.0f32) - 16777215.0f32 - 1.0f32;
        }
    }
}

/// What the shader's constant evaluator gives a function of the text that
/// returns one constant expression.
fn evaluated(text: &str, name: &str) -> f32 {
    let module =
        naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
    let function = module.functions.iter().map(|(_, f)| f);
    let function = function
        .into_iter()
        .find(|f| f.name.as_deref() == Some(name))
        .expect("the function is in the text");
    let returned = function.body.iter().find_map(|s| match s {
        naga::Statement::Return { value } => *value,
        _ => None,
    });
    match function.expressions[returned.expect("it returns a value")] {
        naga::Expression::Literal(naga::Literal::F32(x)) => x,
        ref other => panic!("the evaluator left {other:?}"),
    }
}

/// Where the Rust and the shader's evaluator give a constant expression
/// different values.
fn one_value(rust: f32, text: &str) -> Result<(), String> {
    let shader = evaluated(text, "exact_constant_example");
    match rust.to_bits() == shader.to_bits() {
        true => Ok(()),
        false => Err(format!("Rust {rust}, the shader {shader}")),
    }
}

/// A definition's constant expression has one value in the Rust and in the
/// text as generated, evaluated by the validator's own evaluator.
#[test]
fn a_constant_expression_has_one_value_in_both_halves() {
    one_value(constant::exact_constant_example(), constant::TEXT).unwrap();
}

/// The text the definition would read as with its literals untyped (the
/// generator refuses to compile one): Rust types the expression `f32`, the
/// shader evaluates it wider, and the check refuses the difference.
#[test]
fn seeded_an_untyped_constant_expression_is_refused() {
    let rust: f32 = (16777216.0 + 1.0) - 16777215.0 - 1.0;
    let untyped = stringify!(
        fn exact_constant_example() -> f32 {
            return (16777216.0 + 1.0) - 16777215.0 - 1.0;
        }
    );
    let error = one_value(rust, untyped).expect_err("an untyped expression was not refused");
    assert!(error.contains("Rust 0, the shader 1"), "{error}");
}

/// Every number in the core's text carries its type.
#[test]
fn every_literal_in_the_track_text_is_typed() {
    let text = TRACK_WGSL.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'.';
    for (at, &b) in text.iter().enumerate() {
        if b.is_ascii_digit() && (at == 0 || !word(text[at - 1])) {
            let end = (at..text.len())
                .find(|&i| !word(text[i]))
                .unwrap_or(text.len());
            let literal = &TRACK_WGSL[at..end];
            assert!(literal.ends_with(['u', 'i', 'f']), "{literal} at {at}");
        }
    }
}
