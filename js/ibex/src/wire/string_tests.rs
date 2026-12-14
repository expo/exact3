use super::*;

fn check(vm: &mut Vm, value: JsValue, expected: &str, units: usize) {
    let frame = PlanValue::str(expected).to_bytes();
    let fuel = 3 + units as u64;
    for shape in [None, Some(&Shape::String)] {
        for limit in [frame.len(), frame.len() * 3] {
            vm.set_fuel_budget(fuel + 1);
            let start = vm.fuel_spent();
            let bytes = encode_js_reply_to_plan_bytes(
                vm,
                value,
                shape,
                limit,
                #[cfg(debug_assertions)]
                None,
            )
            .unwrap();
            assert_eq!(bytes, frame);
            assert_eq!(vm.fuel_spent() - start, fuel);
        }

        vm.set_fuel_budget(fuel + 1);
        let mut writer = ReplyWriter::new(frame.len());
        writer.push(3).unwrap();
        let err = write_reply_string(vm, value, &mut writer).unwrap_err();
        assert!(
            matches!(err, ReplyDecodeErr::Fault(RuntimeFault::MemoryLimitExceeded { limit_bytes }) if limit_bytes == frame.len())
        );
        assert_eq!(writer.out, [3]);
    }
}

#[test]
fn reply_text_matches_plan_bytes_and_charges_code_units() {
    let mut vm = Vm::new(ibex_vm::VmConfig::default()).unwrap();
    for text in [
        "",
        "Inbox",
        "A\0ÿé",
        "日程 🏔️",
        "A\u{301}\u{7ff}\u{800}\u{ffff}",
    ] {
        let value = JsValue::from_string(vm.alloc_str(text).unwrap());
        check(&mut vm, value, text, text.encode_utf16().count());
    }
    let latin = JsValue::from_string(vm.alloc_ascii(b"\x00\x80\xe9\xff").unwrap());
    check(&mut vm, latin, "\0\u{80}éÿ", 4);
    let long = "Memo 🏔️ and 日程. ".repeat(1024);
    let external = JsValue::from_string(vm.alloc_str(&long).unwrap());
    check(&mut vm, external, &long, long.encode_utf16().count());
    for n in 0..=32 {
        let mut units = vec![b'a' as u16; 64 + n];
        units.extend([0xd83e, 0xdd89, 0xd800, 0xd800, 0xdc00, 0xdfff, 0x80, 0x20ac]);
        units.extend("leading and trailing ASCII".encode_utf16());
        units.push(0xdfff);
        let value = JsValue::from_string(vm.alloc_utf16(&units).unwrap());
        check(
            &mut vm,
            value,
            &String::from_utf16_lossy(&units),
            units.len(),
        );
    }
}

#[test]
fn mixed_utf16_is_written_into_the_reply_when_there_is_room() {
    let text = "Order 18 is ready for pickup. 🗻 现在就去. After 5 works too.";
    check_direct(&text.encode_utf16().collect::<Vec<_>>());
}

#[test]
fn dense_utf16_writes_directly_without_crossing_frame_limits() {
    let mut vm = Vm::new(ibex_vm::VmConfig::default()).unwrap();
    for text in [
        "来週の会議では今後の予定について話し合います。",
        "有新的邮件，打开收件箱查看。",
        "오늘도좋은하루보내세요.",
        "رسالة جديدة في البريد الوارد",
        "\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}",
    ] {
        let text = text.repeat(32);
        let units: Vec<_> = text.encode_utf16().collect();
        let value = JsValue::from_string(vm.alloc_utf16(&units).unwrap());
        check(&mut vm, value, &text, units.len());
        check_direct(&units);
    }
}

#[test]
fn utf16_blocks_preserve_scalar_and_surrogate_boundaries() {
    check_direct(&(0..=u16::MAX).collect::<Vec<_>>());
    for offset in 0..32 {
        let mut units = vec![0x800; 32 + offset];
        units.extend([0xd83e, 0xdd89, 0xd800, 0xd800, 0xdc00, 0xdfff]);
        units.extend([0xe000; 64]);
        units.push(0xd800);
        check_direct(&units);
    }
}

#[test]
fn latin1_expands_each_high_byte_and_refuses_a_short_reply() {
    let mut vm = Vm::new(ibex_vm::VmConfig::default()).unwrap();
    let bytes: Vec<u8> = (0..=255).collect();
    let text: String = bytes.iter().copied().map(char::from).collect();
    let value = JsValue::from_string(vm.alloc_ascii(&bytes).unwrap());
    check(&mut vm, value, &text, bytes.len());
}

fn check_direct(units: &[u16]) {
    let expected = PlanValue::str(&String::from_utf16_lossy(units)).to_bytes();
    let raw: Vec<_> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    for limit in [expected.len() + 1, 3 * expected.len()] {
        let mut writer = ReplyWriter::new(limit);
        writer.push(3).unwrap();
        writer.write_utf16(&raw).unwrap();
        assert_eq!(writer.out[0], 3);
        assert_eq!(&writer.out[1..], expected);
    }

    let mut tight = ReplyWriter::new(expected.len());
    tight.push(3).unwrap();
    assert!(tight.write_utf16(&raw).is_err());
    assert_eq!(tight.out, [3]);
}
