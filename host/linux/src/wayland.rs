//! A session on a Wayland surface (LLP 1231 D6): frames go to the compositor as shared
//! memory, keys come from the seat's keyboard, and the loop sleeps until the display,
//! a key or a timer needs it.
//!
//! The host draws when the compositor asks for a frame and not before, so an app whose
//! output is slowed or hidden draws at that pace.

use crate::host::{After, Calls, Host, Http};
use crate::keys::Key;
use crate::panel;
use exact_core_engine::{CoreEngine, DataPath};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

/// Two buffers in one pool: one the compositor may still read, one to draw the next into.
struct Buffers {
    file: std::fs::File,
    size: (u32, u32),
    each: [(wl_buffer::WlBuffer, bool); 2],
}

struct Surface {
    surface: wl_surface::WlSurface,
    shm: wl_shm::WlShm,
    buffers: Option<Buffers>,
    /// The size the compositor last asked for, until the session is laid out at it.
    asked: Option<(u32, u32)>,
    configured: bool,
    /// A frame is with the compositor, which has not yet asked for the next.
    waiting: bool,
    keys: Vec<Key>,
    /// The key held down, by its code, and when it next repeats.
    held: Option<(u32, Key, Instant)>,
    /// The compositor's repeat: how long a key is held before its first, and between each.
    repeat: Option<(Duration, Duration)>,
    closed: bool,
}

/// Show `host` in a window named `name` until the app closes, and say how it ended.
pub fn run<
    C: Calls,
    H: Http,
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u32,
>(
    host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
    name: &str,
) -> Result<After, String>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let refused = |what: &str, why: &dyn std::fmt::Display| {
        format!("{what}: {why}; start the app under a Wayland compositor, with WAYLAND_DISPLAY set")
    };
    let connection = Connection::connect_to_env().map_err(|e| refused("no Wayland display", &e))?;
    let (globals, mut queue) = registry_queue_init::<Surface>(&connection)
        .map_err(|e| refused("the display gave no globals", &e))?;
    let handle = queue.handle();
    let missing = |e| refused("the compositor lacks a global this host needs", &e);
    let compositor: wl_compositor::WlCompositor =
        globals.bind(&handle, 4..=4, ()).map_err(missing)?;
    let shm: wl_shm::WlShm = globals.bind(&handle, 1..=1, ()).map_err(missing)?;
    let base: xdg_wm_base::XdgWmBase = globals.bind(&handle, 1..=1, ()).map_err(missing)?;
    // A display with no seat shows the app and sends it no keys.
    let _seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=5, ()).ok();
    let surface = compositor.create_surface(&handle, ());
    let shell = base.get_xdg_surface(&surface, &handle, ());
    let window = shell.get_toplevel(&handle, ());
    window.set_title(name.into());
    window.set_app_id(name.into());
    surface.commit();
    let started = Instant::now();
    host.lend_clock(Box::new(move || started.elapsed().as_secs_f64() * 1000.0))?;
    // What another thread gives the session writes a byte here, which ends the loop's wait.
    let (wake, woken) = UnixStream::pair().map_err(|e| format!("no pipe to wake the loop: {e}"))?;
    for end in [&wake, &woken] {
        end.set_nonblocking(true)
            .map_err(|e| format!("no pipe to wake the loop: {e}"))?;
    }
    host.wake_with(Box::new(move || {
        // A full pipe already holds a wake.
        let _ = (&wake).write(&[0]);
    }));
    host.keyboard_with(Box::new(|title, text, typed| {
        let (title, text) = (title.to_string(), text.to_string());
        std::thread::spawn(move || {
            let typed_text =
                panel::socket().and_then(|socket| panel::type_text(&socket, &title, &text));
            typed.give(typed_text.unwrap_or_else(|why| {
                eprintln!("exact: {why}");
                None
            }));
        });
    }));
    let mut state = Surface {
        surface,
        shm,
        buffers: None,
        asked: None,
        configured: false,
        waiting: false,
        keys: Vec::new(),
        held: None,
        repeat: None,
        closed: false,
    };
    let lost = |e: &dyn std::fmt::Display| format!("the Wayland display was lost: {e}");
    loop {
        if state.configured && !state.waiting {
            if let Some(size) = state
                .asked
                .take()
                .filter(|&size| Some(size) != state.size())
            {
                host.resize(size)?;
                state.buffers = None;
            }
            if host.stale() {
                state.show(host, &handle)?;
            }
        }
        queue.flush().map_err(|e| lost(&e))?;
        // The wait ends at the timer's deadline or the held key's next repeat, whichever is first.
        let now = started.elapsed().as_secs_f64() * 1000.0;
        let timer = host.deadline().map(|at| (at - now).max(0.0));
        let repeat = state
            .held
            .map(|(_, _, at)| at.saturating_duration_since(Instant::now()).as_secs_f64() * 1000.0);
        let left = match (timer, repeat) {
            (Some(timer), Some(repeat)) => Some(timer.min(repeat)),
            (timer, repeat) => timer.or(repeat),
        };
        let wait = left.map(|left| rustix::time::Timespec {
            tv_sec: (left / 1000.0) as i64,
            tv_nsec: ((left % 1000.0) * 1e6) as _,
        });
        if let Some(reading) = queue.prepare_read() {
            let (display, mail) = {
                let fd = reading.connection_fd();
                let readable = rustix::event::PollFlags::IN;
                let mut ready = [
                    rustix::event::PollFd::new(&fd, readable),
                    rustix::event::PollFd::new(&woken, readable),
                ];
                match rustix::event::poll(&mut ready, wait.as_ref()) {
                    Ok(_) => (
                        !ready[0].revents().is_empty(),
                        !ready[1].revents().is_empty(),
                    ),
                    Err(rustix::io::Errno::INTR) => (false, false),
                    Err(e) => return Err(lost(&e)),
                }
            };
            match display {
                true => drop(reading.read().map_err(|e| lost(&e))?),
                false => drop(reading),
            }
            let mut wakes = [0; 64];
            while mail
                && (&woken)
                    .read(&mut wakes)
                    .is_ok_and(|read| read == wakes.len())
            {}
        }
        queue.dispatch_pending(&mut state).map_err(|e| lost(&e))?;
        if state.closed {
            return Ok(After::Close);
        }
        let mut struck: Vec<(Key, bool)> = Vec::new();
        struck.extend(
            std::mem::take(&mut state.keys)
                .into_iter()
                .map(|key| (key, false)),
        );
        if let (Some((_, key, at)), Some((_, every))) = (state.held.as_mut(), state.repeat) {
            if *at <= Instant::now() {
                struck.push((*key, true));
                *at = Instant::now() + every;
            }
        }
        for (key, repeated) in struck {
            let after = match repeated {
                true => host.repeat(key)?,
                false => host.key(key)?,
            };
            match after {
                After::Stay => {}
                // In the background the app keeps running; with no interface to ask, it ends.
                After::Leave
                    if panel::socket()
                        .and_then(|socket| panel::leave(&socket))
                        .is_ok() => {}
                after => return Ok(after),
            }
        }
        // What arrived from other threads is delivered, then a timer that is due runs.
        host.settle()?;
        host.wake(started.elapsed().as_secs_f64() * 1000.0)?;
    }
}

impl Surface {
    fn size(&self) -> Option<(u32, u32)> {
        self.buffers.as_ref().map(|buffers| buffers.size)
    }

    /// Paint the session into a buffer the compositor is not reading and commit it. With
    /// both buffers held, the frame waits for one to come back.
    fn show<
        C: Calls,
        H: Http,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        handle: &QueueHandle<Self>,
    ) -> Result<(), String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let painted = host.stage();
        let size = (painted.frame.width, painted.frame.height);
        let bytes = (size.0 * size.1 * 4) as usize;
        if self.size() != Some(size) {
            let fd: OwnedFd =
                rustix::fs::memfd_create("exact-frame", rustix::fs::MemfdFlags::CLOEXEC)
                    .map_err(|e| format!("no memory for the frame: {e}"))?;
            let file = std::fs::File::from(fd);
            file.set_len(2 * bytes as u64)
                .map_err(|e| format!("no memory for the frame: {e}"))?;
            let pool = self
                .shm
                .create_pool(file.as_fd(), 2 * bytes as i32, handle, ());
            let (width, height) = (size.0 as i32, size.1 as i32);
            let buffer = |index: usize| {
                let offset = (index * bytes) as i32;
                let format = wl_shm::Format::Xrgb8888;
                pool.create_buffer(offset, width, height, width * 4, format, handle, index)
            };
            let each = [(buffer(0), false), (buffer(1), false)];
            pool.destroy();
            for (old, _) in self
                .buffers
                .take()
                .map(|old| old.each)
                .into_iter()
                .flatten()
            {
                old.destroy();
            }
            self.buffers = Some(Buffers { file, size, each });
        }
        let buffers = self.buffers.as_mut().expect("the buffers were just made");
        let Some(free) = buffers.each.iter().position(|(_, held)| !held) else {
            return Ok(());
        };
        let pixels: Vec<u8> = painted
            .frame
            .pixels
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect();
        let written = buffers.file.write_all_at(&pixels, (free * bytes) as u64);
        written.map_err(|e| format!("the frame could not be written: {e}"))?;
        buffers.each[free].1 = true;
        self.surface.attach(Some(&buffers.each[free].0), 0, 0);
        self.surface
            .damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        self.surface.frame(handle, ());
        self.surface.commit();
        self.waiting = true;
        host.present(painted)
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Surface {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Surface: ignore wl_compositor::WlCompositor);
delegate_noop!(Surface: ignore wl_surface::WlSurface);
delegate_noop!(Surface: ignore wl_shm::WlShm);
delegate_noop!(Surface: ignore wl_shm_pool::WlShmPool);

impl Dispatch<wl_buffer::WlBuffer, usize> for Surface {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The compositor has finished with this buffer: it may be drawn into again.
        if let (wl_buffer::Event::Release, Some(buffers)) = (event, state.buffers.as_mut()) {
            for (held, busy) in &mut buffers.each {
                *busy &= held != buffer;
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Surface {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.waiting = false;
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Surface {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Surface {
    fn event(
        state: &mut Self,
        shell: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            shell.ack_configure(serial);
            state.configured = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Surface {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // No size asked: the app keeps the size it booted at.
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                state.asked = Some((width as u32, height as u32));
            }
            xdg_toplevel::Event::Close => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Surface {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        {
            if has.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(handle, ());
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Surface {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A key is its Linux code, whatever the keymap prints on it: the panel's buttons
        // are those codes.
        match event {
            wl_keyboard::Event::Key {
                key: code,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                let Some(key) = Key::of_code(code) else {
                    return;
                };
                state.keys.push(key);
                state.held = state
                    .repeat
                    .map(|(first, _)| (code, key, Instant::now() + first));
            }
            wl_keyboard::Event::Key { key: code, .. } => {
                if state.held.is_some_and(|(held, _, _)| held == code) {
                    state.held = None;
                }
            }
            // A rate of none turns repeat off.
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat = (rate > 0).then(|| {
                    let first = Duration::from_millis(delay.max(0) as u64);
                    (first, Duration::from_secs_f64(1.0 / f64::from(rate)))
                });
            }
            wl_keyboard::Event::Leave { .. } => state.held = None,
            _ => {}
        }
    }
}
