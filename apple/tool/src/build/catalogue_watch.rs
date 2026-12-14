use std::{
    fs,
    path::{Path, PathBuf},
};

/// Watches `.cargo` directories for rename, delete, or replacement of the directory itself
/// without triggering when unrelated sibling cache files (such as `.package-cache` or
/// `.global-cache-journal`) are created or removed inside the directory.
pub(super) struct DirWatch {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fd: std::os::unix::io::RawFd,
    entries: Vec<WatchedDir>,
    symlinks: Vec<WatchedSymlink>,
}

struct WatchedSymlink {
    path: PathBuf,
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
    target: PathBuf,
}

struct WatchedDir {
    path: PathBuf,
    #[cfg(target_os = "macos")]
    fd: std::os::unix::io::RawFd,
    #[cfg(target_os = "linux")]
    wd: libc::c_int,
    dev: u64,
    ino: u64,
    changed: bool,
}

impl Default for DirWatch {
    fn default() -> Self {
        Self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            fd: -1,
            entries: Vec::new(),
            symlinks: Vec::new(),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Drop for DirWatch {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        for entry in &self.entries {
            unsafe {
                libc::close(entry.fd);
            }
        }
        if self.fd >= 0 {
            unsafe {
                libc::close(self.fd);
            }
        }
    }
}

impl DirWatch {
    /// Watches only a symlink's own identity and link target (never `fs::metadata` of its
    /// target directory), so sibling file churn in the target directory causes no false
    /// positives while replacing the symlink is caught.
    pub(super) fn watch_symlink(&mut self, path: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        if self.symlinks.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        let link = fs::symlink_metadata(path)?;
        let target = fs::read_link(path)?;
        self.symlinks.push(WatchedSymlink {
            path: path.to_path_buf(),
            dev: link.dev(),
            ino: link.ino(),
            ctime: link.ctime(),
            ctime_nsec: link.ctime_nsec(),
            target,
        });
        Ok(())
    }

    pub(super) fn watch(&mut self, path: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        if self.entries.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        let meta = fs::metadata(path)?;
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            if self.fd < 0 {
                let kq = unsafe { libc::kqueue() };
                if kq < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let _ = unsafe { libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC) };
                self.fd = kq;
            }
            let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in directory path")
            })?;
            let dir_fd = unsafe {
                libc::open(
                    c_path.as_ptr(),
                    libc::O_EVTONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            };
            if dir_fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let change = libc::kevent {
                ident: dir_fd as usize,
                filter: libc::EVFILT_VNODE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let rc = unsafe {
                libc::kevent(
                    self.fd,
                    &change,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                unsafe {
                    libc::close(dir_fd);
                }
                return Err(err);
            }
            self.entries.push(WatchedDir {
                path: path.to_path_buf(),
                fd: dir_fd,
                dev: meta.dev(),
                ino: meta.ino(),
                changed: false,
            });
            Ok(())
        }
        #[cfg(target_os = "linux")]
        {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            if self.fd < 0 {
                let inotify = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
                if inotify < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                self.fd = inotify;
            }
            let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in directory path")
            })?;
            let wd = unsafe {
                libc::inotify_add_watch(
                    self.fd,
                    c_path.as_ptr(),
                    libc::IN_MOVE_SELF | libc::IN_DELETE_SELF,
                )
            };
            if wd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            self.entries.push(WatchedDir {
                path: path.to_path_buf(),
                wd,
                dev: meta.dev(),
                ino: meta.ino(),
                changed: false,
            });
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.entries.push(WatchedDir {
                path: path.to_path_buf(),
                dev: meta.dev(),
                ino: meta.ino(),
                changed: false,
            });
            Ok(())
        }
    }

    pub(super) fn first_changed(&mut self) -> std::io::Result<Option<PathBuf>> {
        use std::os::unix::fs::MetadataExt;

        #[cfg(target_os = "macos")]
        if self.fd >= 0 {
            let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; 8];
            let timeout = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            loop {
                let count = unsafe {
                    libc::kevent(
                        self.fd,
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as libc::c_int,
                        &timeout,
                    )
                };
                if count < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                if count == 0 {
                    break;
                }
                for event in &events[..count as usize] {
                    let fd = event.ident as std::os::unix::io::RawFd;
                    if let Some(entry) = self.entries.iter_mut().find(|entry| entry.fd == fd) {
                        entry.changed = true;
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        if self.fd >= 0 {
            let mut buf = [0u8; 4096];
            loop {
                let n = unsafe {
                    libc::read(self.fd, buf.as_mut_ptr().cast::<libc::c_void>(), buf.len())
                };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::WouldBlock {
                        break;
                    }
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                if n == 0 {
                    break;
                }
                let mut offset = 0usize;
                let header = std::mem::size_of::<libc::inotify_event>();
                while offset + header <= n as usize {
                    let event = unsafe {
                        std::ptr::read_unaligned(
                            buf.as_ptr().add(offset).cast::<libc::inotify_event>(),
                        )
                    };
                    if (event.mask & (libc::IN_MOVE_SELF | libc::IN_DELETE_SELF | libc::IN_IGNORED))
                        != 0
                    {
                        if let Some(entry) =
                            self.entries.iter_mut().find(|entry| entry.wd == event.wd)
                        {
                            entry.changed = true;
                        }
                    }
                    offset += header + event.len as usize;
                }
            }
        }
        for entry in &self.entries {
            if entry.changed {
                return Ok(Some(entry.path.clone()));
            }
            match fs::metadata(&entry.path) {
                Ok(meta) if meta.dev() == entry.dev && meta.ino() == entry.ino => {}
                _ => return Ok(Some(entry.path.clone())),
            }
        }
        for entry in &self.symlinks {
            match (
                fs::symlink_metadata(&entry.path),
                fs::read_link(&entry.path),
            ) {
                (Ok(link), Ok(target))
                    if link.file_type().is_symlink()
                        && link.dev() == entry.dev
                        && link.ino() == entry.ino
                        && link.ctime() == entry.ctime
                        && link.ctime_nsec() == entry.ctime_nsec
                        && target == entry.target => {}
                _ => return Ok(Some(entry.path.clone())),
            }
        }
        Ok(None)
    }
}
