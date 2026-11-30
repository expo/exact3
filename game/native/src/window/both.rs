//! A window on a Mac whose binary holds both screens (LLP 1187 D1). The
//! window is opened first, and its screen is chosen once it is open
//! (`chosen::window`): the Metal screen's where its device is admitted and
//! takes the window's layer, else wgpu's, on the same window. Only the chosen
//! screen's side of the window is made.
use super::{create, event_loop, finished, sized, App};
use crate::metal::{Here, Metal, WindowLayer};
use crate::world::Note;
use crate::{Command, Options, Wgpu};
use exact_game_core::Game;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::window::WindowId;

/// The window's events, given to the app of the screen chosen.
struct Both<G: Game> {
    /// The game, until its window is open.
    options: Option<Options<G>>,
    command: Command,
    proxy: EventLoopProxy<Note>,
    metal: Option<App<Metal, G>>,
    wgpu: Option<App<Wgpu, G>>,
    /// Why no window was opened or no world started.
    refused: Option<String>,
}

/// Gives an event to the app of the screen chosen, if one was.
macro_rules! chosen {
    ($both:ident, $app:ident => $given:expr) => {
        match (&mut $both.metal, &mut $both.wgpu) {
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
        let bundle = options.start.bundle().is_some();
        let layer = || WindowLayer::from_window(&*window);
        let early = crate::chosen::window(&Here, bundle, pixels, layer);
        let (command, proxy) = (self.command.clone(), self.proxy.clone());
        match early {
            Some(early) => {
                let app = App::new(None, command, proxy, Some(early));
                self.metal.insert(app).start(el, options, window)
            }
            None => {
                let app = App::new(None, command, proxy, None);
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
        metal: None,
        wgpu: None,
        refused: None,
    };
    let run = event_loop.run_app(&mut both);
    let metal = both.metal.as_mut().map(App::finish);
    let wgpu = both.wgpu.as_mut().map(App::finish);
    let ended = both.refused.map(Err).or(metal.or(wgpu).flatten());
    finished(run, ended, started)
}
