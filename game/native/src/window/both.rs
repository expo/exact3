//! On macOS and Linux the default entry opens one window, then chooses its screen
//! on that window (LLP 1187 D1). Only the chosen screen runs the window's world.
use super::{create, event_loop, finished, sized, App};
#[cfg(target_os = "macos")]
use crate::metal::{Here, Metal as Native, WindowLayer};
#[cfg(target_os = "linux")]
use crate::vulkan::{Here, Vulkan as Native};
use crate::world::Note;
use crate::{Command, Options, Wgpu};
use exact_game_core::Game;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::window::WindowId;

/// The window's events, given to the app of the screen chosen.
struct Both<G: Game> {
    /// The game, until its window is open.
    options: Option<Options<G>>,
    command: Command,
    proxy: EventLoopProxy<Note>,
    native: Option<App<Native, G>>,
    wgpu: Option<App<Wgpu, G>>,
    /// Why no window was opened or no world started.
    refused: Option<String>,
}

/// Gives an event to the app of the screen chosen, if one was.
macro_rules! chosen {
    ($both:ident, $app:ident => $given:expr) => {
        match (&mut $both.native, &mut $both.wgpu) {
            (Some($app), _) => $given,
            (_, Some($app)) => $given,
            _ => {}
        }
    };
}

impl<G: Game<Args: Send>> Both<G> {
    fn open(&mut self, el: &ActiveEventLoop, options: Options<G>) -> Result<(), String> {
        let window = create(el, &self.command, &options)?;
        let (_, pixels) = sized(&window, &self.command, &options)?;
        let bundle = options.start.shared_bundle();
        #[cfg(target_os = "macos")]
        let (here, layer) = (Here, || WindowLayer::from_window(&*window));
        #[cfg(target_os = "linux")]
        let (here, layer) = (Here::window(&window), || Ok(window.clone()));
        let early = crate::chosen::window(&here, bundle, pixels, layer);
        let (command, proxy) = (self.command.clone(), self.proxy.clone());
        match early {
            Some(early) => {
                let app = App::with_overlay(None, command, proxy, Some(early), None);
                self.native.insert(app).start(el, options, window)
            }
            None => {
                let app = App::with_overlay(None, command, proxy, None, None);
                self.wgpu.insert(app).start(el, options, window)
            }
        }
    }
}

impl<G: Game<Args: Send>> ApplicationHandler<Note> for Both<G> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let Some(options) = self.options.take() else {
            return chosen!(self, app => app.resumed(el));
        };
        if let Err(error) = self.open(el, options) {
            self.refused = Some(error);
            el.exit();
        }
    }

    fn suspended(&mut self, el: &ActiveEventLoop) {
        chosen!(self, app => app.suspended(el))
    }

    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        chosen!(self, app => app.new_events(el, cause))
    }

    fn device_event(&mut self, el: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        chosen!(self, app => app.device_event(el, id, event))
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        chosen!(self, app => app.window_event(el, id, event))
    }

    fn user_event(&mut self, el: &ActiveEventLoop, note: Note) {
        chosen!(self, app => app.user_event(el, note))
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        chosen!(self, app => app.about_to_wait(el))
    }
}

/// Opens the window, chooses its screen, runs until the window is closed (or
/// `--seconds` pass), and reports.
pub(crate) fn main<G: Game<Args: Send>>(
    options: Options<G>,
    command: Command,
    started: Instant,
) -> Result<(), String> {
    let event_loop = event_loop()?;
    let mut both = Both {
        options: Some(options),
        command,
        proxy: event_loop.create_proxy(),
        native: None,
        wgpu: None,
        refused: None,
    };
    let run = event_loop.run_app(&mut both);
    let native = both.native.as_mut().map(App::finish);
    let wgpu = both.wgpu.as_mut().map(App::finish);
    let ended = both.refused.map(Err).or(native.or(wgpu).flatten());
    finished(run, ended, started)
}

#[cfg(test)]
mod tests {
    /// `Both<G>` wraps `App<E, G>` on macOS/Linux and must forward every `ApplicationHandler`
    /// hook that `App` overrides, including `device_event` for pointer-locked `PointerMotion`.
    #[test]
    fn both_forwards_every_application_handler_method_implemented_by_app() {
        let app = include_str!("../window.rs");
        let both = include_str!("both.rs");
        let app_impl = app
            .split_once(
                "impl<E: Executor, G: Game<Args: Send>> ApplicationHandler<Note> for App<E, G> {",
            )
            .expect("App ApplicationHandler impl")
            .1
            .split_once("\n}\n")
            .expect("end of App impl")
            .0;
        let both_impl = both
            .split_once("impl<G: Game<Args: Send>> ApplicationHandler<Note> for Both<G> {")
            .expect("Both ApplicationHandler impl")
            .1
            .split_once("\n}\n")
            .expect("end of Both impl")
            .0;
        let app_methods: Vec<&str> = app_impl
            .lines()
            .filter_map(|line| line.trim().strip_prefix("fn "))
            .filter_map(|rest| rest.split('(').next())
            .collect();
        assert!(
            app_methods.contains(&"device_event"),
            "expected App to implement device_event"
        );
        for method in app_methods {
            assert!(
                both_impl.contains(&format!("fn {method}(")),
                "Both<G> ApplicationHandler omits `{method}` implemented by App<E, G>"
            );
            if method != "resumed" {
                assert!(
                    both_impl.contains(&format!("app.{method}(")),
                    "Both<G>::{method} must forward to chosen app"
                );
            }
        }
    }
}
