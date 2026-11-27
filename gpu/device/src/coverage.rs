use crate::{wire::Wire, *};
fn command_cases() -> Vec<Command> {
    let cases = Command::examples();
    #[cfg(not(target_arch = "wasm32"))]
    for (name, expected) in [
        ("baked shader tag", 21),
        ("two-sample textures", 1),
        ("two-sample mip textures", 1),
        ("two-sample pipelines", 1),
    ] {
        let count = cases
            .iter()
            .filter(|command| match (name, command) {
                ("baked shader tag", Command::CreateBakedShaderModule(..)) => true,
                ("two-sample textures", Command::CreateTexture(_, d)) => {
                    d.samples == SampleCount::Two
                }
                ("two-sample mip textures", Command::CreateMipTexture(_, d, _)) => {
                    d.samples == SampleCount::Two
                }
                ("two-sample pipelines", Command::CreateRenderPipeline(_, d)) => {
                    d.samples == SampleCount::Two
                }
                _ => false,
            })
            .count();
        assert_eq!(count, expected, "{name}: native examples");
    }
    cases
}

#[test]
fn every_declared_command_and_descriptor_round_trips() {
    let cases = command_cases();
    eprintln!("GENERATED WIRE CASES: {}", cases.len());
    for command in cases {
        let frame = Frame {
            commands: vec![command],
            bytes: vec![0, 1, 255],
        };
        assert_eq!(decode(&encode(&frame)).unwrap(), frame);
        let bytes = encode(&frame);
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end]).is_err());
        }
    }
}
fn round_trip(frame: &Frame, fault: u8) -> bool {
    decode(&crate::wire::encode_inner(frame, fault)).as_ref() == Ok(frame)
}
#[test]
fn seeded_wire_variant_or_field_is_dropped() {
    for command in command_cases() {
        let frame = Frame {
            commands: vec![command],
            bytes: vec![255],
        };
        assert!(round_trip(&frame, 0));
        assert!(!round_trip(&frame, 1));
        assert!(!round_trip(&frame, 2));
    }
}
#[test]
fn malformed_payloads_reach_structural_decoder() {
    fn seal(mut payload: Vec<u8>) -> Vec<u8> {
        crate::wire::checksum(&payload).put(&mut payload);
        payload
    }
    fn refuses(payload: Vec<u8>, expected: &str) {
        assert_eq!(decode(&seal(payload)).unwrap_err().0, expected);
    }
    let f = Frame {
        commands: vec![Command::CreateSampler(
            Handle::new(0, 1),
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: Filter::Nearest,
                min: Filter::Nearest,
                mipmap: Filter::Nearest,
                compare: None,
            },
        )],
        bytes: vec![],
    };
    let mut payload = encode(&f);
    payload.truncate(payload.len() - 8);
    let mut bad = payload.clone();
    bad[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    refuses(bad, "length exceeds input");
    let mut bad = payload.clone();
    bad[16..20].copy_from_slice(&99u32.to_le_bytes());
    refuses(bad, "Command");
    let mut bad = payload.clone();
    bad[44] = 2;
    refuses(bad, "bool");
    let mut bad = payload.clone();
    bad.push(0);
    refuses(bad, "trailing bytes");
    for end in 0..payload.len() {
        let error = decode(&seal(payload[..end].to_vec())).unwrap_err();
        assert_ne!(error.0, "checksum mismatch");
    }
}
#[test]
fn seeded_unknown_format_is_refused_by_decoder() {
    let mut bytes = vec![];
    99u32.put(&mut bytes);
    assert_eq!(
        Format::get(&mut crate::wire::Reader(&bytes)),
        Err(DecodeError("Format"))
    );
}
#[test]
fn seeded_corruption_of_each_wire_byte_is_refused() {
    let frame = Frame {
        commands: vec![Command::EndRenderPass],
        bytes: vec![0, 1, 2, 255],
    };
    let bytes = encode(&frame);
    for i in 0..bytes.len() {
        for bit in 0..8 {
            let mut bad = bytes.clone();
            bad[i] ^= 1 << bit;
            assert!(decode(&bad).is_err());
        }
    }
}
#[test]
fn seeded_length_overflow_and_trailing_data_are_refused() {
    let mut bytes = vec![];
    u64::MAX.put(&mut bytes);
    assert!(Vec::<u8>::get(&mut crate::wire::Reader(&bytes)).is_err());
    let mut bytes = encode(&Frame {
        commands: vec![],
        bytes: vec![],
    });
    bytes.push(0);
    assert!(decode(&bytes).is_err());
}
