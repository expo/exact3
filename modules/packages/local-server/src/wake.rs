//! Wakes the callback server's idle accept loop without opening a descriptor.
//!
//! A connected pair is made when the server is bound: a `UnixStream::pair` on Unix,
//! and on Windows a loopback TCP connection made through a rendezvous listener that
//! is closed again before `bind` returns. The worker waits in one `poll` (`WSAPoll` on
//! Windows) on the listener and the receiving end; `shutdown()` writes one byte to the
//! sending end, so it wakes the worker and the join returns even when the process has
//! no socket or descriptor left to spare. Nothing here connects, accepts or opens
//! after `bind`. The write is not trusted alone: `wake` then half-closes and closes the
//! sending end, so the end of stream wakes the worker even when the write failed. On a
//! target with neither, `pair` refuses and no server is bound.
//!
//! The module is public, hidden, so the descriptor-exhaustion test can stop a worker
//! woken through the loopback TCP pair on Unix, where the server itself uses the
//! Unix pair.
#![allow(unsafe_code)]

use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};

/// What ended a wait.
#[derive(Debug, PartialEq, Eq)]
pub enum Ready {
    /// The listener has a connection (or an error) for `accept`.
    Listener,
    /// The server is shutting down.
    Woken,
}

/// The connected end the server's wake pair uses on this target.
#[cfg(unix)]
pub type Endpoint = std::os::unix::net::UnixStream;
/// The connected end the server's wake pair uses on this target.
#[cfg(not(unix))]
pub type Endpoint = TcpStream;

/// The end `shutdown()` writes to, then closes.
pub struct WakeSender<S = Endpoint>(S);

/// The end the worker waits on beside the listener.
pub struct WakeReceiver<S = Endpoint>(S);

/// Makes the server's pair and puts `listener` in non-blocking mode, so a readiness
/// that another wait consumed cannot leave `accept` blocked.
#[cfg(unix)]
pub fn pair(listener: &TcpListener) -> io::Result<(WakeSender, WakeReceiver)> {
    let (tx, rx) = std::os::unix::net::UnixStream::pair()?;
    listener.set_nonblocking(true)?;
    Ok((WakeSender(tx), WakeReceiver(rx)))
}

/// Makes the server's pair: a loopback TCP connection (`tcp_pair`).
#[cfg(windows)]
pub fn pair(listener: &TcpListener) -> io::Result<(WakeSender, WakeReceiver)> {
    tcp_pair(listener)
}

/// No pair without `poll` or `WSAPoll`: refused before any worker starts, so `bind`
/// reports no server.
#[cfg(not(any(unix, windows)))]
pub fn pair(_listener: &TcpListener) -> io::Result<(WakeSender, WakeReceiver)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no readiness wait (poll or WSAPoll) on this target",
    ))
}

/// Connects a loopback TCP pair through a rendezvous listener that is dropped before
/// returning, and puts `listener` in non-blocking mode. A connection another local
/// process makes to the rendezvous port first is closed, not kept.
#[cfg(any(unix, windows))]
pub fn tcp_pair(
    listener: &TcpListener,
) -> io::Result<(WakeSender<TcpStream>, WakeReceiver<TcpStream>)> {
    let rendezvous = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let tx = TcpStream::connect(rendezvous.local_addr()?)?;
    let ours = tx.local_addr()?;
    let rx = loop {
        let (rx, peer) = rendezvous.accept()?;
        if peer == ours {
            break rx;
        }
    };
    tx.set_nodelay(true)?;
    listener.set_nonblocking(true)?;
    Ok((WakeSender(tx), WakeReceiver(rx)))
}

/// A connected end whose writing half can be shut.
pub trait HalfClose {
    /// Sends the end of stream; the peer's end becomes readable.
    fn shutdown_write(&self) -> io::Result<()>;
}

impl HalfClose for TcpStream {
    fn shutdown_write(&self) -> io::Result<()> {
        self.shutdown(std::net::Shutdown::Write)
    }
}

#[cfg(unix)]
impl HalfClose for std::os::unix::net::UnixStream {
    fn shutdown_write(&self) -> io::Result<()> {
        self.shutdown(std::net::Shutdown::Write)
    }
}

impl<S: HalfClose> WakeSender<S>
where
    for<'a> &'a S: Write,
{
    /// Makes the receiving end readable and closes this one; opens nothing. One byte is
    /// written, then the end is half-closed and dropped, so a failed write still leaves
    /// the end of stream. The receiver never reads, so every later wait returns `Woken`.
    pub fn wake(self) {
        let _ = (&self.0).write(&[1]);
        self.half_close();
    }

    /// Half-closes the sending end without writing; the receiver reads the end of
    /// stream, so a wait returns `Woken`.
    pub fn half_close(&self) {
        let _ = self.0.shutdown_write();
    }
}

#[cfg(unix)]
impl<S: std::os::fd::AsRawFd> WakeReceiver<S> {
    /// Blocks until `listener` is readable or the server is woken; a wake wins a tie.
    pub fn wait(&self, listener: &TcpListener) -> io::Result<Ready> {
        use std::os::fd::AsRawFd;
        let pollfd = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [pollfd(listener.as_raw_fd()), pollfd(self.0.as_raw_fd())];
        loop {
            // SAFETY: `fds` is a live array of two initialized `pollfd`s whose length
            // is passed with it; both descriptors stay open for the call's duration.
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if let Some(ready) = ready(fds[0].revents != 0, fds[1].revents != 0) {
                return Ok(ready);
            }
        }
    }
}

#[cfg(windows)]
impl<S: std::os::windows::io::AsRawSocket> WakeReceiver<S> {
    /// Blocks until `listener` is readable or the server is woken; a wake wins a tie.
    pub fn wait(&self, listener: &TcpListener) -> io::Result<Ready> {
        use std::os::windows::io::{AsRawSocket, RawSocket};
        use windows_sys::Win32::Networking::WinSock::{
            WSAGetLastError, WSAPoll, POLLRDNORM, SOCKET, SOCKET_ERROR, WSAPOLLFD,
        };
        // `RawSocket` is 64 bits on every Windows target; WinSock's `SOCKET` is
        // pointer-sized, so the handle narrows on 32-bit targets, where it fits.
        let pollfd = |fd: RawSocket| WSAPOLLFD {
            fd: fd as SOCKET,
            events: POLLRDNORM,
            revents: 0,
        };
        let mut fds = [
            pollfd(listener.as_raw_socket()),
            pollfd(self.0.as_raw_socket()),
        ];
        loop {
            // SAFETY: `fds` is a live array of two initialized `WSAPOLLFD`s whose length
            // is passed with it; both sockets stay open for the call's duration.
            let n = unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, -1) };
            if n == SOCKET_ERROR {
                // SAFETY: reads this thread's last socket error; no arguments.
                return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
            }
            if let Some(ready) = ready(fds[0].revents != 0, fds[1].revents != 0) {
                return Ok(ready);
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
impl<S> WakeReceiver<S> {
    /// No wait without `poll`; `pair` already refused, so no worker waits.
    pub fn wait(&self, _listener: &TcpListener) -> io::Result<Ready> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// What a wait reports for the listener's and the receiver's readiness.
#[cfg(any(unix, windows))]
fn ready(listener: bool, woken: bool) -> Option<Ready> {
    if woken {
        Some(Ready::Woken)
    } else if listener {
        Some(Ready::Listener)
    } else {
        None
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// An end a wait can poll on this target.
    #[cfg(unix)]
    trait Pollable: std::os::fd::AsRawFd {}
    #[cfg(unix)]
    impl<T: std::os::fd::AsRawFd> Pollable for T {}
    #[cfg(windows)]
    trait Pollable: std::os::windows::io::AsRawSocket {}
    #[cfg(windows)]
    impl<T: std::os::windows::io::AsRawSocket> Pollable for T {}

    /// Observe this client's connection before waking the worker. Other clients
    /// can reach a loopback listener in the same process or from another one.
    fn woken_by<S: Pollable + Send + 'static>(
        listener: TcpListener,
        receiver: WakeReceiver<S>,
        wake: impl FnOnce(),
    ) {
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = client.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || loop {
            let ready = receiver.wait(&listener).unwrap();
            if ready == Ready::Listener {
                match listener.accept() {
                    Ok((_, addr)) if addr == peer => {}
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(e) => panic!("accept: {e}"),
                }
            }
            let woken = ready == Ready::Woken;
            if tx.send(ready).is_err() || woken {
                break;
            }
        });
        let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Ready::Listener);
        wake();
        assert_eq!(next(), Ready::Woken);
        worker.join().unwrap();
    }

    #[test]
    fn the_tcp_pair_wakes_after_accepting_the_tests_client() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (sender, receiver) = tcp_pair(&listener).unwrap();
        let _other_client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        woken_by(listener, receiver, || sender.wake());
    }

    #[test]
    fn a_pending_wake_wins_over_a_ready_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (sender, receiver) = tcp_pair(&listener).unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        sender.wake();
        receiver
            .0
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(receiver.0.peek(&mut [0]).unwrap(), 1);
        assert_eq!(receiver.wait(&listener).unwrap(), Ready::Woken);
    }

    /// A sending end whose every write fails, as one might with no buffer to spare.
    struct Unwritable(TcpStream);

    impl Write for &Unwritable {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::OutOfMemory.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl HalfClose for Unwritable {
        fn shutdown_write(&self) -> io::Result<()> {
            self.0.shutdown_write()
        }
    }

    /// Half-closing the sending end, with no byte written, wakes the worker: the end of
    /// stream alone, on the server's own pair and on the loopback TCP pair.
    #[test]
    fn a_half_closed_sender_wakes_the_worker_without_a_byte() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (sender, receiver) = pair(&listener).unwrap();
        woken_by(listener, receiver, || sender.half_close());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (sender, receiver) = tcp_pair(&listener).unwrap();
        woken_by(listener, receiver, || sender.half_close());
    }

    /// A wake whose one-byte write fails still wakes the worker, by the end of stream.
    #[test]
    fn a_wake_whose_write_fails_still_wakes_the_worker() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (WakeSender(tx), receiver) = tcp_pair(&listener).unwrap();
        woken_by(listener, receiver, || WakeSender(Unwritable(tx)).wake());
    }
}
