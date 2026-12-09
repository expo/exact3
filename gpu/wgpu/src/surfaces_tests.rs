use super::{CanvasGot, CanvasStep, canvas_step};
use exact_gpu_device::Presentation;
use std::cell::Cell;
use wgpu::CurrentSurfaceTexture as Got;

type Step = fn(CanvasGot<u32>, &dyn Fn()) -> CanvasStep<u32>;

/// Runs `step` on `got`, answering what it did and whether it configured the canvas again.
fn run(step: Step, got: CanvasGot<u32>) -> (CanvasStep<u32>, bool) {
    let reconfigured = Cell::new(false);
    let done = step(got, &|| reconfigured.set(true));
    (done, reconfigured.get())
}

/// A current or suboptimal texture is drawn into and the canvas is left as it is; an outdated
/// canvas is configured again once and its frame skipped; every other answer is a fault that
/// skips the frame and leaves the canvas.
fn canvas_present_acts(step: Step) -> Result<(), String> {
    for (name, got) in [
        ("Success", CanvasGot::Success(7)),
        ("Suboptimal", CanvasGot::Suboptimal(7)),
    ] {
        match run(step, got) {
            (CanvasStep::Draw(7), false) => {}
            other => return Err(format!("{name} gave {other:?}, not a draw alone")),
        }
    }
    match run(step, CanvasGot::Outdated) {
        (CanvasStep::Skip(Presentation::PresentSkipped, None), true) => {}
        other => {
            return Err(format!(
                "Outdated gave {other:?}, not a skip after reconfiguring"
            ));
        }
    }
    for got in [Got::Timeout, Got::Occluded, Got::Lost, Got::Validation] {
        let name = format!("{got:?}");
        let CanvasGot::Other(other) = CanvasGot::of(got) else {
            return Err(format!("{name} was not read as another answer"));
        };
        match run(step, CanvasGot::Other(other)) {
            (CanvasStep::Skip(Presentation::PresentSkipped, Some(reason)), false)
                if reason.contains(&name) => {}
            other => return Err(format!("{name} gave {other:?}, not its fault alone")),
        }
    }
    if !matches!(CanvasGot::of(Got::Outdated), CanvasGot::Outdated) {
        return Err("Outdated was not read as outdated".into());
    }
    Ok(())
}

#[test]
fn a_canvas_present_reconfigures_only_an_outdated_canvas() {
    canvas_present_acts(|got, reconfigure| canvas_step(got, reconfigure)).unwrap();
}

/// Seed: an outdated canvas skipped without being configured again is refused.
#[test]
fn seed_outdated_skipped_without_reconfiguring_is_refused() {
    let refusal = canvas_present_acts(|got, reconfigure| match got {
        CanvasGot::Outdated => CanvasStep::Skip(Presentation::PresentSkipped, None),
        got => canvas_step(got, reconfigure),
    })
    .unwrap_err();
    assert!(
        refusal.starts_with("Outdated gave (Skip(PresentSkipped, None), false)"),
        "{refusal}"
    );
}

/// Seed: a suboptimal texture handled as an outdated canvas is refused.
#[test]
fn seed_suboptimal_reconfigured_is_refused() {
    let refusal = canvas_present_acts(|got, reconfigure| match got {
        CanvasGot::Suboptimal(_) => canvas_step(CanvasGot::Outdated, reconfigure),
        got => canvas_step(got, reconfigure),
    })
    .unwrap_err();
    assert!(refusal.starts_with("Suboptimal gave"), "{refusal}");
}

/// Seed: the classification that turned `Outdated` into a fault is refused.
#[test]
fn seed_outdated_as_fault_is_refused() {
    let refusal = canvas_present_acts(|got, reconfigure| match got {
        CanvasGot::Outdated => canvas_step(CanvasGot::Other("Outdated".into()), reconfigure),
        got => canvas_step(got, reconfigure),
    })
    .unwrap_err();
    assert!(
        refusal.starts_with("Outdated gave (Skip(PresentSkipped, Some("),
        "{refusal}"
    );
}
