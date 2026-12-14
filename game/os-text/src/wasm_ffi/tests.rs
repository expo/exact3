use super::*;

#[test]
fn overlapping_packets_own_distinct_scratch_through_retry() {
    let bridge = WebOsTextBridge::new();
    let mut calls = 0;
    let outer = bridge.call_into_scratch(|outer| {
        calls += 1;
        if calls == 1 {
            return outer.len() as u32 + 1;
        }
        outer[..3].copy_from_slice(b"one");
        let nested = bridge.call_into_scratch(|inner| {
            inner[..2].copy_from_slice(b"in");
            2
        });
        assert_eq!(nested.as_deref(), Some(b"in".as_slice()));
        3
    });
    assert_eq!(calls, 2);
    assert_eq!(outer.as_deref(), Some(b"one".as_slice()));
    assert!(bridge
        .call_into_scratch(|_| MAX_SCRATCH_CAP as u32 + 1)
        .is_none());
}
