use exact_android_shell::{Input, Lifecycle, PadAxisSample, PadButtonSample, ShellCrossing};
use exact_game_android::{AndroidEvent, AndroidInputAdapter, AndroidKeyAction};
use exact_game_host::{HostTime, WallTime, MAX_INPUTS};

fn focused_adapter() -> AndroidInputAdapter {
    let mut input = AndroidInputAdapter::new(1.0);
    input.set_resumed(true, HostTime(1), WallTime(1));
    input.set_window_focused(true, HostTime(2), WallTime(2));
    input
}

#[test]
fn controller_removal_survives_a_full_adapter_and_does_not_spend_a_key_release() {
    let mut input = focused_adapter();
    input.on_key_event(33, AndroidKeyAction::Down, 3);
    for _ in 0..MAX_INPUTS {
        input.on_shell_input(Input::PadAxis(PadAxisSample {
            device: 7,
            axis: 0,
            value: 0.0,
            at_ns: 4,
        }));
    }
    for device in [9, 7, 7] {
        input.on_shell_input(Input::PadRemoved { device, at_ns: 5 });
    }
    input.on_key_event(33, AndroidKeyAction::Up, 6);
    let events = input.drain();
    assert_eq!(events.len(), MAX_INPUTS);
    assert_eq!(
        events[MAX_INPUTS - 2],
        AndroidEvent::PadRemoved {
            device: 7,
            at: HostTime(5)
        }
    );
    assert_eq!(
        events[MAX_INPUTS - 1],
        AndroidEvent::Key {
            at: HostTime(6),
            code: "KeyE",
            down: false
        }
    );
    assert_eq!(input.active_holds(), 0);
}

#[test]
fn releasing_another_pads_button_and_centering_its_stick_survive_controller_traffic() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    assert!(main.lifecycle(Lifecycle::Resume, 1, 1));
    assert!(main.lifecycle(Lifecycle::WindowFocus(true), 2, 2));
    frame.drain();
    let button = |device, button, down| {
        Input::PadButton(PadButtonSample {
            device,
            button,
            down,
            at_ns: 3,
        })
    };
    let axis = |value| {
        Input::PadAxis(PadAxisSample {
            device: 8,
            axis: 0,
            value,
            at_ns: 4,
        })
    };
    let up = button(8, 0, false);
    let leave = Input::PadRemoved {
        device: 7,
        at_ns: 6,
    };
    for initial in [button(7, 1, true), button(8, 0, true), axis(1.0)] {
        assert!(main.input(initial));
    }
    for _ in 0..MAX_INPUTS {
        main.input(axis(1.0));
    }
    assert!(main.input(up));
    assert!(main.input(axis(0.0)));
    assert!(main.input(leave));
    let mut input = focused_adapter();
    for event in frame.drain().inputs {
        input.on_shell_input(event);
    }
    let events = input.drain();
    assert!(matches!(
        events.as_slice(),
        [
            ..,
            AndroidEvent::PadButton {
                device: 8,
                down: false,
                ..
            },
            AndroidEvent::PadAxis {
                device: 8,
                value: 0.0,
                ..
            },
            AndroidEvent::PadRemoved { device: 7, .. },
        ]
    ));
}

#[test]
fn losing_focus_retires_pads_even_when_android_unplugs_them_during_the_pause() {
    let mut input = focused_adapter();
    let press = Input::PadButton(PadButtonSample {
        device: 7,
        button: 0,
        down: true,
        at_ns: 3,
    });
    input.on_shell_input(press);
    input.drain();
    input.set_resumed(false, HostTime(4), WallTime(4));
    input.on_shell_input(Input::PadRemoved {
        device: 7,
        at_ns: 5,
    });
    input.set_resumed(true, HostTime(6), WallTime(6));
    assert!(matches!(
        input.drain().as_slice(),
        [
            AndroidEvent::PadRemoved {
                device: 7,
                at: HostTime(4)
            },
            AndroidEvent::Focus { focused: false, .. },
            AndroidEvent::Focus { focused: true, .. },
        ]
    ));
}
