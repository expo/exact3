use crate::device;
use crate::sampling_scene as sampling;

#[test]
fn repeating_and_clamped_mip_edges_draw_together() {
    let mut gpu = device::device().expect("sampling requires an adapter");
    let frame = sampling::frame_at(0);
    let pixels = device::draw(&mut gpu, std::slice::from_ref(&frame));
    assert_eq!(pixels[0], sampling::expected());
    if let Ok(path) = std::env::var("MODEL_SAMPLING_RECORD") {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        std::fs::write(
            path,
            format!(
                "[{{\"frame\":\"{}\",\"picture\":\"{}\"}}]",
                hex(&exact_gpu_device::encode(&frame)),
                hex(&pixels[0])
            ),
        )
        .unwrap();
    }
}

#[test]
#[cfg(debug_assertions)]
fn wrong_mip_and_clamped_repeat_are_refused_by_the_same_pixels() {
    for seed in [1, 2] {
        let mut gpu = device::device().expect("sampling requires an adapter");
        let pixels = device::draw(&mut gpu, &[sampling::frame_at(seed)]);
        assert_ne!(pixels[0], sampling::expected(), "seed {seed}");
    }
}

#[test]
fn model_shader_addresses_each_axis_at_each_mip() {
    let mut gpu = device::device().expect("sampling requires an adapter");
    let frame = sampling::model::model_frame(0);
    let pixels = device::draw(&mut gpu, std::slice::from_ref(&frame));
    for cell in 0..sampling::model::CASES {
        let at = ((cell * 4 + 2) * 4 + 2) * 4;
        println!("case {cell}: {:?}", &pixels[0][at..at + 4]);
    }
    assert!(sampling::model::accepted(&pixels[0]));
    if let Ok(path) = std::env::var("MODEL_MIP_RECORD") {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        std::fs::write(
            path,
            format!(
                "[{{\"frame\":\"{}\",\"picture\":\"{}\"}}]",
                hex(&exact_gpu_device::encode(&frame)),
                hex(&pixels[0])
            ),
        )
        .unwrap();
    }
}

#[test]
#[cfg(debug_assertions)]
fn base_level_addressing_and_wrong_mips_fail_model_pixels() {
    for seed in [1, 2, 3] {
        let mut gpu = device::device().expect("sampling requires an adapter");
        let pixels = device::draw(&mut gpu, &[sampling::model::model_frame(seed)]);
        assert!(!sampling::model::accepted(&pixels[0]), "seed {seed}");
    }
}
