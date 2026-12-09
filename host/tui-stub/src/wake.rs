//! Non-blocking Unix wake self-pipe for waking the terminal `poll()` loop from background
//! worker or kernel threads without TOCTOU races (`LLP 1211`, `LLP 1211.004`).

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

pub(crate) struct WakePipe {
    read_fd: OwnedFd,
    write_fd: OwnedFd,
}

impl WakePipe {
    pub(crate) fn new() -> std::io::Result<Self> {
        let (r, w) = rustix::pipe::pipe().map_err(std::io::Error::from)?;
        set_nonblocking(&r)?;
        set_nonblocking(&w)?;
        Ok(Self {
            read_fd: r,
            write_fd: w,
        })
    }

    pub(crate) fn signal(&self) {
        // Non-blocking 1-byte write into the self-pipe. If the kernel pipe buffer is
        // already full (EAGAIN/EWOULDBLOCK), unread wake bytes are already queued.
        // No userspace `AtomicBool` gate: avoids the classic clear-before-read TOCTOU
        // race that could leave a flag stuck `true` while the pipe is empty.
        let _ = rustix::io::write(&self.write_fd, &[1u8]);
    }

    pub(crate) fn drain(&self) {
        let mut buf = [0u8; 256];
        loop {
            match rustix::io::read(&self.read_fd, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    }

    pub(crate) fn read_raw_fd(&self) -> RawFd {
        self.read_fd.as_raw_fd()
    }
}

fn set_nonblocking(fd: &OwnedFd) -> std::io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(fd).map_err(std::io::Error::from)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(std::io::Error::from)?;
    Ok(())
}
