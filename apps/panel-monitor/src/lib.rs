//! The System Monitor's readings: what `panel.contract` asks as `stats`, read from the
//! kernel's own files under a root, which a test points at a machine written down. What
//! the Flipper One gives the app beyond its display is in `flipper`.

pub mod flipper;

use exact_linux::{Answer, Calls, Picture};
use exact_plan::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

/// The compiled `panel.contract`.
pub const PLAN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/panel.plan"));

/// The machine whose readings the app shows: `/` on a device.
pub struct Machine {
    pub root: PathBuf,
    /// What the History page draws from, which each reading adds to.
    pub history: Rc<RefCell<History>>,
}

/// The History page's graphs are this many pixels: a column of two for each reading.
const GRAPH: (u32, u32) = (240, 26);

/// The last two minutes of readings, one a second: how busy the machine was and how full
/// its memory, each from 0 to 1.
#[derive(Default)]
pub struct History {
    readings: VecDeque<(f64, f64)>,
    /// Readings taken in all, and how many of them each graph has drawn.
    taken: usize,
    drawn: [usize; 2],
}

impl History {
    fn add(&mut self, busy: f64, full: f64) {
        self.readings.push_back((busy, full));
        if self.readings.len() > (GRAPH.0 / 2) as usize {
            self.readings.pop_front();
        }
        self.taken += 1;
    }

    /// The graph for an image's source, if a reading has been added since it was drawn:
    /// bars on a clear ground, the newest at the right, over a line along the foot.
    pub fn picture(&mut self, source: &str) -> Option<Picture> {
        let graph = ["load-history", "memory-history"]
            .iter()
            .position(|name| *name == source)?;
        if std::mem::replace(&mut self.drawn[graph], self.taken) == self.taken {
            return None;
        }
        let (width, height) = GRAPH;
        let mut pixels = vec![0; (width * height) as usize];
        let first = width - 2 * self.readings.len() as u32;
        for (at, reading) in self.readings.iter().enumerate() {
            let level = [reading.0, reading.1][graph].clamp(0.0, 1.0);
            let bar = 1 + (level * f64::from(height - 1)).round() as u32;
            for y in height - bar..height {
                let left = (y * width + first + 2 * at as u32) as usize;
                pixels[left..left + 2].fill(0x0000_00ff);
            }
        }
        pixels[((height - 1) * width) as usize..].fill(0x0000_00ff);
        Some(Picture {
            width,
            height,
            pixels,
        })
    }
}

impl Machine {
    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join(file)).unwrap_or_default()
    }

    /// The first number on the line of `/proc/meminfo` that starts with `key`, in kB.
    fn memory(&self, key: &str) -> f64 {
        let text = self.read("proc/meminfo");
        let line = text.lines().find(|line| line.starts_with(key));
        let number = line.and_then(|line| line.split_ascii_whitespace().nth(1));
        number.and_then(|kb| kb.parse().ok()).unwrap_or(0.0)
    }

    fn stats(&self) -> Value {
        let cores = self
            .read("proc/cpuinfo")
            .lines()
            .filter(|l| l.starts_with("processor"))
            .count();
        let cores = cores.max(1) as f64;
        let load = self.read("proc/loadavg");
        let load = load
            .split_ascii_whitespace()
            .next()
            .unwrap_or("0.00")
            .to_string();
        let busy = (load.parse::<f64>().unwrap_or(0.0) / cores).clamp(0.0, 1.0);
        let (total, available) = (self.memory("MemTotal:"), self.memory("MemAvailable:"));
        let megabytes = |kb: f64| format!("{:.0} MB", kb / 1024.0);
        let full = if total > 0.0 {
            (total - available) / total
        } else {
            0.0
        };
        let seconds = self.read("proc/uptime");
        let seconds = seconds
            .split_ascii_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok());
        let seconds = seconds.unwrap_or(0.0) as u64;
        let uptime = match seconds / 86400 {
            0 => format!("{}:{:02}", seconds / 3600, seconds / 60 % 60),
            days => format!("{days} d {}:{:02}", seconds / 3600 % 24, seconds / 60 % 60),
        };
        let heat = self.read("sys/class/thermal/thermal_zone0/temp");
        let heat = match heat.trim().parse::<f64>() {
            Ok(millidegrees) => format!("{:.0} C", millidegrees / 1000.0),
            Err(_) => "none".to_string(),
        };
        self.history.borrow_mut().add(busy, full);
        Value::record(vec![
            Value::str(self.read("proc/sys/kernel/hostname").trim()),
            Value::Number(cores),
            Value::str(&load),
            Value::Number(busy),
            Value::str(&megabytes(total - available)),
            Value::str(&megabytes(total)),
            Value::Number(full),
            Value::str(&uptime),
            Value::str(&heat),
        ])
    }
}

impl Calls for Machine {
    fn call(&mut self, source: &str, _: &[Value], answer: Answer) {
        answer.give(match source {
            "stats" => Ok(self.stats()),
            other => Err(format!(
                "the monitor has no function `{other}`; it answers `stats`"
            )),
        });
    }
}
