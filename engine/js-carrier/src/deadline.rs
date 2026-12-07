use std::io::{self, Read, Seek, SeekFrom};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

pub(super) struct Deadline {
    limit: Duration,
    started: Instant,
}

impl Deadline {
    pub(super) fn new(limit: Duration) -> Self {
        Self {
            limit,
            started: Instant::now(),
        }
    }

    pub(super) fn expired(&self) -> bool {
        self.started.elapsed() >= self.limit
    }

    #[cfg(test)]
    pub(super) fn expire_now(&mut self) {
        self.limit = Duration::ZERO;
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.limit
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::TimedOut, "app.ts bundle deadline expired")
            })
    }

    pub(super) fn output(&self, command: &mut Command) -> io::Result<Output> {
        self.remaining()?;
        // File-backed output avoids a full pipe or an inherited writer delaying the deadline.
        let mut stdout = tempfile::tempfile()?;
        let mut stderr = tempfile::tempfile()?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        let status: io::Result<_> = (|| loop {
            let left = self.remaining()?;
            if let Some(status) = child.try_wait()? {
                break Ok(status);
            }
            std::thread::sleep(left.min(Duration::from_millis(5)));
        })();
        if status.is_err() {
            child.kill()?;
            child.wait()?;
        }
        let status = status?;
        stdout.seek(SeekFrom::Start(0))?;
        stderr.seek(SeekFrom::Start(0))?;
        let mut output = Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        stdout.read_to_end(&mut output.stdout)?;
        stderr.read_to_end(&mut output.stderr)?;
        Ok(output)
    }
}
