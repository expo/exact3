// The NDK stores the source class in the low byte. Match the source bits even
// when a device reports a combination that is not a named Source variant.
pub(crate) const CONTROLLER_SOURCE_BITS: i32 = 0x0100_0600;
#[cfg(target_os = "android")]
const _: () = {
    use ndk_sys::{
        AINPUT_SOURCE_CLASS_MASK, AINPUT_SOURCE_DPAD, AINPUT_SOURCE_GAMEPAD, AINPUT_SOURCE_JOYSTICK,
    };
    assert!(
        CONTROLLER_SOURCE_BITS as u32
            == (AINPUT_SOURCE_DPAD | AINPUT_SOURCE_GAMEPAD | AINPUT_SOURCE_JOYSTICK)
                & !AINPUT_SOURCE_CLASS_MASK
    );
};

// Expand the same field reads for NDK events and host-side event doubles.
macro_rules! decode_motion {
    ($event:expr, $input:expr) => {{
        use $crate::boundary::handlers;
        let event = $event;
        let action = handlers::MotionAction::new(
            event.action().into(),
            event.pointer_index(),
            event.flags().0,
        );
        let mut input = $input;
        let mut accepted = false;
        for moment in event.history() {
            accepted |= handlers::motion(
                handlers::MotionAction::MOVE,
                moment.event_time() as u64,
                moment.pointers().map(|p| (p.pointer_id(), p.x(), p.y())),
                &mut input,
            );
        }
        accepted
            | handlers::motion(
                action,
                event.event_time() as u64,
                event.pointers().map(|p| (p.pointer_id(), p.x(), p.y())),
                input,
            )
    }};
}

macro_rules! decode_key {
    ($event:expr, $claims_key:expr, $input:expr) => {{
        use $crate::{Input, KeySample, Phase};
        let event = $event;
        let source: i32 = event.source().into();
        let action: i32 = event.action().into();
        let phase = match action {
            0 => Some(Phase::Down),
            1 if event.flags().cancelled() => Some(Phase::Cancel),
            1 => Some(Phase::Up),
            _ => None,
        };
        source & $crate::events::CONTROLLER_SOURCE_BITS == 0
            && phase.is_some_and(|phase| {
                let code = event.key_code().into();
                let repeat_count = event.repeat_count();
                (phase != Phase::Down || repeat_count > 0 || $claims_key(code))
                    && $input(Input::Key(KeySample {
                        device: event.device_id(),
                        code,
                        scan_code: event.scan_code(),
                        phase,
                        at_ns: event.event_time() as u64,
                        repeat_count,
                    }))
            })
    }};
}

pub(crate) const JOYSTICK_SOURCE_BITS: i32 = 0x0100_0000;
#[cfg(target_os = "android")]
const _: () = {
    use ndk_sys::{AINPUT_SOURCE_CLASS_MASK, AINPUT_SOURCE_JOYSTICK};
    assert!(JOYSTICK_SOURCE_BITS as u32 == AINPUT_SOURCE_JOYSTICK & !AINPUT_SOURCE_CLASS_MASK);
};

/// Maps Android controller keycodes (`AKEYCODE_BUTTON_*`, `AKEYCODE_DPAD_*`) to
/// canonical `GamepadButton` indices (`0..=16`, matching `exact_game_input::GamepadButton`).
pub(crate) fn android_gamepad_button(code: i32) -> Option<u8> {
    Some(match code {
        96 => 0,   // AKEYCODE_BUTTON_A -> South
        97 => 1,   // AKEYCODE_BUTTON_B -> East
        99 => 2,   // AKEYCODE_BUTTON_X -> West
        100 => 3,  // AKEYCODE_BUTTON_Y -> North
        102 => 4,  // AKEYCODE_BUTTON_L1 -> L1
        103 => 5,  // AKEYCODE_BUTTON_R1 -> R1
        104 => 6,  // AKEYCODE_BUTTON_L2 -> L2
        105 => 7,  // AKEYCODE_BUTTON_R2 -> R2
        109 => 8,  // AKEYCODE_BUTTON_SELECT -> Select
        108 => 9,  // AKEYCODE_BUTTON_START -> Start
        106 => 10, // AKEYCODE_BUTTON_THUMBL -> L3
        107 => 11, // AKEYCODE_BUTTON_THUMBR -> R3
        19 => 12,  // AKEYCODE_DPAD_UP -> Up
        20 => 13,  // AKEYCODE_DPAD_DOWN -> Down
        21 => 14,  // AKEYCODE_DPAD_LEFT -> Left
        22 => 15,  // AKEYCODE_DPAD_RIGHT -> Right
        110 => 16, // AKEYCODE_BUTTON_MODE -> Home
        _ => return None,
    })
}

/// World-surface key decoder (`LLP 1226.002 D3`): decodes controller source bits
/// (`GAMEPAD | DPAD | JOYSTICK`) into `Input::PadButton` while delegating all
/// non-controller keyboard keys to `decode_key!`.
macro_rules! decode_world_key {
    ($event:expr, $connected:expr, $claims_key:expr, $input:expr) => {{
        let event = $event;
        let source: i32 = event.source().into();
        if source & $crate::events::CONTROLLER_SOURCE_BITS == 0 {
            decode_key!(event, $claims_key, $input)
        } else if !$connected {
            false
        } else {
            let action: i32 = event.action().into();
            let down = match action {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            };
            let code: i32 = event.key_code().into();
            let repeat_count = event.repeat_count();
            match (down, $crate::events::android_gamepad_button(code)) {
                (Some(true), Some(_)) if repeat_count > 0 => true,
                (Some(down), Some(button)) => {
                    $input($crate::Input::PadButton($crate::PadButtonSample {
                        device: event.device_id(),
                        button,
                        down,
                        at_ns: event.event_time() as u64,
                    }))
                }
                _ => false,
            }
        }
    }};
}

/// Android `AMOTION_EVENT_AXIS_*` -> canonical `GamepadAxis` (`0..=5`) pairs.
pub(crate) const ANDROID_PAD_AXES: [(i32, u8); 6] = [
    (0, 0),  // AXIS_X -> LeftX
    (1, 1),  // AXIS_Y -> LeftY
    (11, 2), // AXIS_Z -> RightX
    (14, 3), // AXIS_RZ -> RightY
    (17, 4), // AXIS_LTRIGGER -> LeftTrigger
    (18, 5), // AXIS_RTRIGGER -> RightTrigger
];

/// Decodes joystick generic motion axes into `Input::PadAxis` samples (`LLP 1226.002 D3`).
pub(crate) fn decode_pad_axes(
    source: i32,
    connected: bool,
    device: i32,
    at_ns: u64,
    mut axis_value: impl FnMut(i32) -> f32,
    mut input: impl FnMut(crate::Input) -> bool,
) -> bool {
    if !connected || source & JOYSTICK_SOURCE_BITS == 0 {
        return false;
    }
    let mut accepted = false;
    for (android_axis, canonical_axis) in ANDROID_PAD_AXES {
        let mut value = axis_value(android_axis);
        // Fallback to BRAKE (23) / GAS (22) when LTRIGGER/RTRIGGER report 0.
        if canonical_axis == 4 && value == 0.0 {
            value = axis_value(23);
        } else if canonical_axis == 5 && value == 0.0 {
            value = axis_value(22);
        }
        if value.is_finite() {
            accepted |= input(crate::Input::PadAxis(crate::PadAxisSample {
                device,
                axis: canonical_axis,
                value,
                at_ns,
            }));
        }
    }
    accepted
}

#[cfg(test)]
pub(crate) use {decode_key, decode_motion, decode_world_key};

#[cfg(target_os = "android")]
mod java {
    use jni::errors::{Error, Result};
    use jni::objects::JObject;
    use jni::sys::jboolean;
    use jni::{jni_sig, jni_str, Env};
    use ndk::event::{KeyEvent, MotionEvent};
    use ndk_sys::*;
    use std::ptr::NonNull;

    struct Event(NonNull<AInputEvent>);

    impl Event {
        fn new(raw: *const AInputEvent, source: &'static str) -> Result<Self> {
            NonNull::new(raw.cast_mut())
                .map(Self)
                .ok_or(Error::NullPtr(source))
        }
    }

    impl Drop for Event {
        fn drop(&mut self) {
            unsafe { AInputEvent_release(self.0.as_ptr()) };
        }
    }

    pub(crate) fn motion(
        env: &mut Env<'_>,
        java: &JObject<'_>,
        input: impl FnMut(crate::input::MotionInput) -> bool,
    ) -> Result<jboolean> {
        let raw = unsafe { AMotionEvent_fromJava(env.get_raw().cast(), java.as_raw().cast()) };
        let event = Event::new(raw, "AMotionEvent_fromJava")?;
        let motion = unsafe { MotionEvent::from_ptr(event.0) };
        Ok(decode_motion!(motion, input) as jboolean)
    }

    pub(crate) fn key(
        env: &mut Env<'_>,
        java: &JObject<'_>,
        claims_key: impl FnOnce(i32) -> bool,
        input: impl FnOnce(crate::Input) -> bool,
    ) -> Result<jboolean> {
        let raw = unsafe { AKeyEvent_fromJava(env.get_raw().cast(), java.as_raw().cast()) };
        let event = Event::new(raw, "AKeyEvent_fromJava")?;
        let key = unsafe { KeyEvent::from_ptr(event.0) };
        Ok(decode_key!(key, claims_key, input) as jboolean)
    }

    // InputEvent.getDevice() consults Android's current device list. A
    // buffered event can outlive the device that produced it.
    fn connected(env: &mut Env<'_>, java: &JObject<'_>) -> Result<bool> {
        let device = env.call_method(
            java,
            jni_str!("getDevice"),
            jni_sig!("()Landroid/view/InputDevice;"),
            &[],
        )?;
        Ok(!device.l()?.is_null())
    }

    pub(crate) fn world_key(
        env: &mut Env<'_>,
        java: &JObject<'_>,
        claims_key: impl FnOnce(i32) -> bool,
        input: impl FnOnce(crate::Input) -> bool,
    ) -> Result<jboolean> {
        let raw = unsafe { AKeyEvent_fromJava(env.get_raw().cast(), java.as_raw().cast()) };
        let event = Event::new(raw, "AKeyEvent_fromJava")?;
        let key = unsafe { KeyEvent::from_ptr(event.0) };
        Ok(decode_world_key!(key, connected(env, java)?, claims_key, input) as jboolean)
    }

    pub(crate) fn world_generic_motion(
        env: &mut Env<'_>,
        java: &JObject<'_>,
        input: impl FnMut(crate::Input) -> bool,
    ) -> Result<jboolean> {
        let raw = unsafe { AMotionEvent_fromJava(env.get_raw().cast(), java.as_raw().cast()) };
        let event = Event::new(raw, "AMotionEvent_fromJava")?;
        let source = unsafe { AInputEvent_getSource(event.0.as_ptr()) };
        let device = unsafe { AInputEvent_getDeviceId(event.0.as_ptr()) };
        let at_ns = unsafe { AMotionEvent_getEventTime(event.0.as_ptr()) } as u64;
        let accepted = super::decode_pad_axes(
            source,
            connected(env, java)?,
            device,
            at_ns,
            |axis| unsafe { AMotionEvent_getAxisValue(event.0.as_ptr(), axis, 0) },
            input,
        );
        Ok(accepted as jboolean)
    }
}

#[cfg(target_os = "android")]
pub(crate) use java::{key, motion, world_generic_motion, world_key};
