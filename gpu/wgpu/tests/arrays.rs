#![cfg(not(target_arch = "wasm32"))]
//! Array textures on the device: a write lands in its layer, a view of an array is an
//! array view whatever its layer count, and the adapter's limit on layers is refused.
use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;
#[path = "fixtures/arrays.rs"]
mod fixtures;
use fixtures::*;

fn drawn(device: &mut WgpuDevice, layers: u32, sampled: u32) -> Result<Vec<u8>, String> {
    let pixels = submit(device, frame(layers, sampled, SHADER))?;
    let colours = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    let wanted = colours[sampled as usize].repeat(16);
    match pixels == wanted {
        true => Ok(pixels),
        false => Err(format!("layer {sampled} drew {:?}", &pixels[..4])),
    }
}

/// Submits a frame and waits for its readback, or its refusal or fault.
fn submit(device: &mut WgpuDevice, frame: Frame) -> Result<Vec<u8>, String> {
    device.submit(SubmissionId(1), &frame);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return Ok(bytes),
                ReplyBody::Refused(r) => return Err(format!("{}: {}", r.command_index, r.reason)),
                ReplyBody::Fault { reason, .. } => return Err(reason),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline, "readback deadline");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn device() -> Option<WgpuDevice> {
    match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        Ok(device) => Some(device),
        Err(error) => {
            eprintln!("NOT RUN: no adapter: {error}");
            None
        }
    }
}

/// Each layer of a three-layer array draws its own colour, and a one-layer array
/// binds where a shader declares an array.
fn layers_draw(seed: u8) -> Result<(), String> {
    for (layers, sampled) in [(3, 0), (3, 1), (3, 2), (1, 0)] {
        let Some(mut device) = device() else {
            return Ok(());
        };
        #[cfg(debug_assertions)]
        device.seed_layers(seed);
        let _ = seed;
        drawn(&mut device, layers, sampled)?;
    }
    Ok(())
}

#[test]
fn a_mip_is_sampled_from_its_layer_with_repeating_addressing() {
    let mut device = device().expect("a device for the mip check");
    assert_eq!(
        submit(&mut device, mip_frame(0)).unwrap(),
        [255, 0, 0, 255].repeat(16)
    );
}

#[test]
#[cfg(debug_assertions)]
fn writing_the_wrong_mip_or_clamping_the_sampler_is_refused_by_pixels() {
    for seed in [1, 2] {
        let mut device = device().expect("a device for the mip check");
        assert_ne!(
            submit(&mut device, mip_frame(seed)).unwrap(),
            [255, 0, 0, 255].repeat(16)
        );
    }
}

#[test]
fn each_layer_draws_what_was_written_into_it() {
    layers_draw(0).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_write_into_layer_zero_is_refused() {
    assert!(layers_draw(1).unwrap_err().contains(" drew "));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_plain_view_of_one_layer_is_refused() {
    let Some(mut device) = device() else {
        return;
    };
    drawn(&mut device, 1, 0).unwrap();
    let mut device = self::device().unwrap();
    device.seed_layers(2);
    assert!(drawn(&mut device, 1, 0).is_err());
}

#[test]
fn layers_past_the_adapter_limit_and_hostile_writes_are_refused_with_their_codes() {
    let Some(mut device) = device() else {
        return;
    };
    let usage = TextureUsage::COPY_DST | TextureUsage::TEXTURE_BINDING;
    let over = desc(u32::MAX, usage);
    let frame = Frame {
        commands: vec![Command::CreateTexture(h(0), over)],
        bytes: vec![],
    };
    let refused = submit(&mut device, frame).unwrap_err();
    assert!(
        refused.starts_with("0: texture array layers exceed the device's "),
        "{refused}"
    );
    let region = Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 1,
    };
    let range = ByteRange {
        offset: 0,
        length: 16,
    };
    for (layer, x, code) in [
        (2, 0, "1: texture write layer"),
        (0, 1, "1: texture write bounds"),
    ] {
        let region = Rect {
            x,
            ..region.clone()
        };
        let frame = Frame {
            commands: vec![
                Command::CreateTexture(h(1), desc(2, usage)),
                Command::WriteTexture(h(1), region, range, 16, layer),
            ],
            bytes: vec![0; 16],
        };
        let refused = submit(&mut device, frame).unwrap_err();
        assert!(refused.starts_with(code), "{refused}");
    }
}
