use super::preview::Preview;
use exact_game_core::Size;
use exact_game_native::metal::WindowLayer;
use exact_game_native::{shared, Clock, Display, Gpu, Note, Presented, Renewal, Shared, Shown};
use exact_game_render_core::ShaderKeys;
use exact_gpu_device::Device;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

#[derive(Clone, Copy)]
struct Extent {
    pixels: [u32; 2],
    scale: f32,
}
impl Extent {
    fn of(window: &Window) -> Self {
        let size = window.inner_size();
        Self {
            pixels: [size.width, size.height],
            scale: window.scale_factor() as f32,
        }
    }
    fn points(self) -> Size {
        Size {
            width: self.pixels[0] as f32 / self.scale,
            height: self.pixels[1] as f32 / self.scale,
        }
    }
}

enum Input {
    Edit,
    Resize(Extent),
    Visible(bool),
}
enum Event {
    Host(Note),
    Next,
    Finished(Result<(), String>),
}

fn draw(
    layer: WindowLayer,
    mut size: Extent,
    shaders: &[u8],
    inputs: Receiver<Input>,
    renewal: Renewal<WindowLayer>,
    check: Option<EventLoopProxy<Event>>,
) -> Result<(), String> {
    let mut gpu = Gpu::window(Gpu::metal_window(layer, size.pixels), renewal)?;
    let (keys, manifest) = ShaderKeys::decode(shaders)?;
    gpu.register_shaders(manifest)?;
    let mut preview = Preview::new(size.points(), size.scale, gpu.device().generation(), keys)?;
    let mut clock = Clock::live(8, 2);
    let start = Instant::now();
    let mut visible = true;
    let mut edits = 0;
    let mut checked = 0;
    let initial = size.pixels;
    loop {
        let timeout = if visible && !size.pixels.contains(&0) {
            clock.until_next()
        } else {
            if check.is_some() {
                Duration::from_secs(1)
            } else {
                Duration::MAX
            }
        };
        let first = match inputs.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        for event in first.into_iter().chain(inputs.try_iter()) {
            match event {
                Input::Edit => {
                    preview.edit();
                    edits += 1;
                }
                Input::Resize(next) => {
                    size = next;
                    if !size.pixels.contains(&0) {
                        gpu.resize(size.pixels)?;
                        preview.resize(size.points(), size.scale);
                    }
                }
                Input::Visible(show) => {
                    visible = show;
                    gpu.set_visible(show)?;
                    clock.stop();
                }
            }
        }
        if check.is_some() && start.elapsed() > Duration::from_secs(15) {
            return Err(format!(
                "window check stopped after {checked} presented stages"
            ));
        }
        if !visible || size.pixels.contains(&0) {
            continue;
        }
        if gpu.acquire()? != Presented::Shown {
            continue;
        }
        let (ticks, _) = clock.due(start.elapsed().as_nanos() as u64);
        let verify = check.is_some()
            && (checked == 0
                || checked == 1 && edits == 1
                || checked == 2 && size.pixels != initial && edits == 2);
        match gpu.show(preview.frame(ticks)?, verify)? {
            Shown::Done(Some(pixels)) if verify => {
                let ink = if edits % 2 == 0 {
                    [240, 64, 48, 255]
                } else {
                    [160, 64, 232, 255]
                };
                if !pixels.chunks_exact(4).any(|p| p == ink) {
                    return Err("presented frame is missing its sprite sheet".into());
                }
                checked += 1;
                println!(
                    "Presented edit {edits} at {}x{}",
                    size.pixels[0], size.pixels[1]
                );
                if checked == 3 {
                    return Ok(());
                }
                check
                    .as_ref()
                    .unwrap()
                    .send_event(Event::Next)
                    .map_err(|e| e.to_string())?;
            }
            Shown::Lost(_) => return Err("Metal device lost; reopen the editor".into()),
            _ => {}
        }
    }
}

struct Editor {
    proxy: EventLoopProxy<Event>,
    surfaces: Shared<WindowLayer>,
    window: Option<Window>,
    inputs: Option<Sender<Input>>,
    shaders: Option<Vec<u8>>,
    check: bool,
    stage: u8,
    result: Result<(), String>,
}

impl Editor {
    fn open(&mut self, el: &ActiveEventLoop, shaders: Vec<u8>) -> Result<(), String> {
        let attributes = Window::default_attributes()
            .with_title("Sprite editor — click or press Space to change the sheet")
            .with_inner_size(LogicalSize::new(512., 300.));
        let window = el.create_window(attributes).map_err(|e| e.to_string())?;
        let layer = WindowLayer::from_window(&window)?;
        let size = Extent::of(&window);
        let (tx, rx) = mpsc::channel();
        self.window = Some(window);
        self.inputs = Some(tx);
        let (host, done) = (self.proxy.clone(), self.proxy.clone());
        let renewal = Renewal {
            surfaces: self.surfaces.clone(),
            seed: None,
            ask: Box::new(move |note| {
                let _ = host.send_event(Event::Host(note));
            }),
        };
        let check = self.check.then(|| self.proxy.clone());
        std::thread::spawn(move || {
            let result = draw(layer, size, &shaders, rx, renewal, check);
            let _ = done.send_event(Event::Finished(result));
        });
        Ok(())
    }
    fn send(&self, input: Input) {
        if let Some(sender) = &self.inputs {
            let _ = sender.send(input);
        }
    }
}

impl ApplicationHandler<Event> for Editor {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Some(shaders) = self.shaders.take() {
            if let Err(e) = self.open(el, shaders) {
                self.result = Err(e);
                el.exit();
            }
        }
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.inputs.take();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.send(Input::Resize(Extent::of(self.window.as_ref().unwrap())))
            }
            WindowEvent::Occluded(covered) => self.send(Input::Visible(!covered)),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.send(Input::Edit),
            WindowEvent::KeyboardInput { event, .. }
                if !event.repeat
                    && event.state.is_pressed()
                    && event.physical_key == PhysicalKey::Code(KeyCode::Space) =>
            {
                self.send(Input::Edit)
            }
            _ => {}
        }
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: Event) {
        match event {
            Event::Host(Note::Renew) => {
                self.surfaces.lock().unwrap().made =
                    Some(WindowLayer::from_window(self.window.as_ref().unwrap()))
            }
            Event::Host(Note::Retired) => self.surfaces.lock().unwrap().retired.clear(),
            Event::Host(_) => {}
            Event::Next => {
                self.stage += 1;
                if self.stage == 2 {
                    let _ = self
                        .window
                        .as_ref()
                        .unwrap()
                        .request_inner_size(LogicalSize::new(420., 260.));
                }
                self.send(Input::Edit);
            }
            Event::Finished(result) => {
                self.result = result;
                el.exit();
            }
        }
    }
}

pub fn run(shaders: Vec<u8>, check: bool) -> Result<(), String> {
    let el = EventLoop::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let mut editor = Editor {
        proxy: el.create_proxy(),
        surfaces: shared(),
        window: None,
        inputs: None,
        shaders: Some(shaders),
        check,
        stage: 0,
        result: Ok(()),
    };
    el.run_app(&mut editor).map_err(|e| e.to_string())?;
    editor.result
}
