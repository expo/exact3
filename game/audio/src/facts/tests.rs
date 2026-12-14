use super::*;
use crate::{
    Audio, AudioCommand, AudioKind, Batch, BusId, Envelope, Gain, Mixer, Oscillator, Pitch, Play,
    Samples, SoundId, Source, Wave, PLAY,
};
use exact_game_core::{CueKey, Tick};

fn render_oneshot(source: Source, gain: f32) -> Rendered {
    let bank = Audio::new().sound("tone", source);
    let mut mixer = Mixer::new(48_000, &bank);
    let batch = Batch {
        history: 1,
        first: 0,
        hz: 60,
        rate: 48_000,
        commands: vec![
            AudioCommand::at(Tick(0), AudioKind::History),
            AudioCommand::at(
                Tick(0),
                AudioKind::Play {
                    key: CueKey {
                        tick: Tick(0),
                        kind: PLAY.id,
                        source: None,
                        n: 0,
                    },
                    play: Play {
                        sound: SoundId::named("tone"),
                        bus: BusId::MASTER,
                        gain: Gain::new(gain),
                        pitch: Pitch::UNITY,
                        place: None,
                    },
                },
            ),
        ],
    };
    mixer.push(&batch).expect("push");
    let mut out = Rendered::default();
    mixer
        .render(Tick(0)..Tick(4), 60, &mut out)
        .expect("render");
    out
}

#[test]
fn clean_sine_passes_audio_facts() {
    let rendered = render_oneshot(
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
            seconds: 0.1,
            envelope: Envelope::default(),
        }),
        0.5,
    );
    let facts = AudioFacts::from_rendered(&rendered);
    assert!(!facts.silent);
    assert_eq!(facts.clipped_samples, 0);
    assert!(facts.peak_linear > 0.3 && facts.peak_linear <= 0.6);
    assert_eq!(facts.first_onset_sample, Some(0));
    facts.check(&AudioExpect::clean_audible()).unwrap();
}

#[test]
fn seeded_overload_detected_via_pre_clamp_level() {
    let rendered = render_oneshot(
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
            seconds: 0.1,
            envelope: Envelope::default(),
        }),
        3.0,
    );
    assert!(rendered.samples.iter().all(|s| s.abs() <= 1.0));
    let facts = AudioFacts::from_rendered(&rendered);
    assert!(facts.clipped_samples > 0, "pre-clamp clip must be reported");
    assert!(facts.peak_linear > 2.0);
    let errs = facts.check(&AudioExpect::clean_audible()).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("clipped")));
}

#[test]
fn seeded_silence_and_loop_seam_detected() {
    let bank = Audio::new();
    let mut mixer = Mixer::new(48_000, &bank);
    mixer
        .push(&Batch {
            history: 1,
            first: 0,
            hz: 60,
            rate: 48_000,
            commands: vec![AudioCommand::at(Tick(0), AudioKind::History)],
        })
        .expect("push history");
    let mut silent_mix = Rendered::default();
    mixer
        .render(Tick(0)..Tick(2), 60, &mut silent_mix)
        .expect("render");
    let silent_facts = AudioFacts::from_rendered(&silent_mix);
    assert!(silent_facts.silent);
    assert!(silent_facts.check(&AudioExpect::clean_audible()).is_err());

    // Ramp longer than the 4-tick (3200-frame) render window so frame 0 is near 0
    // and the final frame is still strongly positive, exposing a loop seam jump.
    let mut ramp = Vec::with_capacity(4000);
    for i in 0..4000 {
        let t = i as f32 / 3999.0;
        ramp.push((-28_000.0 + 56_000.0 * t) as i16);
    }
    let rendered = render_oneshot(Source::Samples(Samples::mono(48_000, ramp)), 1.0);
    let facts = AudioFacts::from_rendered(&rendered);
    assert!(facts.loop_seam_delta > 0.2, "got {}", facts.loop_seam_delta);
    let expect = AudioExpect {
        max_loop_seam: Some(0.1),
        ..AudioExpect::default()
    };
    assert!(facts.check(&expect).is_err());
}
