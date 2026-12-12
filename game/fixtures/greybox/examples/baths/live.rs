//! The file belongs to the host. Only a complete candidate crosses into play.
use super::*;
use exact_game_native as native;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use winit::window::Window;

pub const TOPIC: &str = "baths.shot";
const ERROR: &str = "baths.error";

pub fn check(before: Shot, trip: Trip, after: Shot) -> Result<(), &'static str> {
    if before.slide_x != after.slide_x {
        trip.relocate(after.slide_x)?;
    }
    Ok(())
}

pub fn receive(w: &mut World, input: &Input) {
    for msg in input.messages() {
        let error = match msg.topic.as_str() {
            TOPIC => {
                let result = msg
                    .value::<Shot>()
                    .map_err(|_| "invalid shot payload")
                    .and_then(|after| {
                        check(*w.resource::<Shot>(), *w.resource::<Trip>(), after)?;
                        *w.resource_mut::<Shot>() = after;
                        Ok(())
                    });
                result.err().unwrap_or_default().to_owned()
            }
            ERROR => msg
                .value::<String>()
                .unwrap_or_else(|_| "invalid file".into()),
            _ => continue,
        };
        w.emit(TOPIC, error);
    }
}

pub fn path() -> PathBuf {
    if let Some(path) = std::env::var_os("BATHS_SHOT") {
        return path.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(app) = exe
            .ancestors()
            .nth(3)
            .filter(|p| p.extension().is_some_and(|e| e == "app"))
        {
            return app.with_file_name("shot.json");
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/baths/shot.json")
}

// A second save of the same content can retry an edit after a ride ends.
// Read both the timestamp and the bytes from one open file across renames.
pub type Source = Result<(Option<std::time::SystemTime>, String), String>;

pub fn read(path: &Path) -> Source {
    const LIMIT: u64 = 16384;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let modified = file.metadata().and_then(|m| m.modified()).ok();
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > LIMIT as usize {
        return Err("shot exceeds 16 KiB".into());
    }
    Ok((modified, text))
}

pub fn decode(source: &Source) -> Result<Shot, String> {
    let (_, text) = source.as_ref().map_err(Clone::clone)?;
    parse(text)
}

fn watch(
    path: PathBuf,
    mut last: Source,
    post: impl Fn(String, Vec<u8>) + Send + 'static,
) -> mpsc::Sender<()> {
    let (stop, rx) = mpsc::channel();

    std::thread::spawn(move || {
        use std::time::Duration;
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(40))
        {
            let next = read(&path);
            if last == next {
                continue;
            }
            last = next;
            match decode(&last) {
                Ok(shot) => post(TOPIC.into(), data::encode(&shot)),
                Err(reason) => post(ERROR.into(), data::encode(&reason)),
            }
        }
    });
    stop
}

struct Watch {
    path: PathBuf,
    initial: Source,
    window: Option<Arc<Window>>,
    stop: Option<mpsc::Sender<()>>,
}

impl native::Overlay for Watch {
    fn attach(&mut self, window: Arc<Window>, post: Box<dyn Fn(String, Vec<u8>) + Send + Sync>) {
        if let Err(reason) = decode(&self.initial) {
            window.set_title(&format!(
                "Glass Hall — Using defaults · Check shot.json · {reason}"
            ));
        }
        self.window = Some(window);
        self.stop = Some(watch(self.path.clone(), self.initial.clone(), post));
        eprintln!("Watching {}", self.path.display());
    }
    fn resize(&mut self, _: [f32; 2], _: f64) {}
    fn record(&mut self, json: &str) {
        if let (Some(window), Ok(value)) = (
            &self.window,
            serde_json::from_str::<serde_json::Value>(json),
        ) {
            let title = if let Some(error) = value["error"].as_str() {
                format!("Glass Hall — Kept last shot · {error}")
            } else {
                format!("Glass Hall — Updated at tick {}", value["tick"])
            };
            window.set_title(&title);
            println!("{json}");
        }
    }
    fn detach(&mut self) {
        self.stop = None;
        self.window = None;
    }
}

struct Changes;
impl native::Surface for Changes {
    fn record(&mut self, sim: &Sim, unread: exact_game_session::Unread<'_>) -> Option<String> {
        use exact_game_session::Entry;
        let msg = unread.entries.iter().rev().find_map(|entry| match entry {
            Entry::Out {
                history,
                out: Outbound::Message(m),
            } if *history == unread.history && m.topic == TOPIC => Some(m),
            _ => None,
        })?;
        let error = msg.value::<String>().ok()?;
        let read = sim.world();
        let shot = read.resource::<Shot>();
        let trip = read.resource::<Trip>();
        Some(
            serde_json::json!({
                "tick": msg.tick.0,
                "phase": trip.phase(),
                "error": (!error.is_empty()).then_some(error),
                "settings": edit::settings(*shot),
            })
            .to_string(),
        )
    }
}

pub fn run(
    mut options: native::Options<Baths>,
    path: PathBuf,
    initial: Source,
) -> std::process::ExitCode {
    options.start = options.start.surface(|| Box::new(Changes));
    native::run_with_overlay::<native::Wgpu, _>(
        options,
        Box::new(Watch {
            path,
            initial,
            window: None,
            stop: None,
        }),
    )
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
