//! Committed clipboard commands from one Android owner session (LLP 1172.008 E2).
use exact_pkg_clipboard::{
    writer::{ClipboardWriter, Target},
    MAX_CLIPBOARD_BYTES,
};
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mount {
    pub session: u64,
    pub generation: u32,
    pub lifecycle: i64,
    pub account: i64,
}

#[derive(Default)]
pub(super) struct Writes {
    mount: Option<Mount>,
    pending: VecDeque<String>,
    writer: Option<ClipboardWriter>,
    ticket: u64,
    request: Option<u64>,
}

impl Writes {
    pub fn observe(&mut self, mount: Mount) {
        if self.mount != Some(mount) {
            self.mount = Some(mount);
            self.pending.clear();
            self.writer = None;
            self.request = None;
        }
    }

    pub fn push(&mut self, text: &str) {
        if self
            .mount
            .is_some_and(|m| m.lifecycle & 1 == 1 && m.account >= 0)
            && text.len() <= MAX_CLIPBOARD_BYTES
        {
            self.pending.push_back(text.to_owned());
        }
    }

    pub fn next(&mut self) -> Option<(u64, String)> {
        if self.request.is_some() {
            return None;
        }
        let text = self.pending.pop_front()?;
        let mount = self.mount?;
        if self.writer.is_none() {
            self.writer = ClipboardWriter::open(
                mount.session,
                u64::from(mount.generation),
                Target::Android,
                true,
            );
        }
        let ticket = self.ticket.checked_add(1)?;
        self.request = Some(self.writer.as_mut()?.begin(&text, true)?);
        self.ticket = ticket;
        Some((ticket, text))
    }

    pub fn active_ticket(&self) -> u64 {
        self.request.map_or(0, |_| self.ticket)
    }

    pub fn finish(&mut self, ticket: u64, success: bool) {
        if ticket == self.ticket {
            if let (Some(writer), Some(request)) = (&mut self.writer, self.request.take()) {
                writer.finish(request, success);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_acknowledgement_releases_only_its_own_mounted_write() {
        let mut writes = Writes::default();
        let mount = Mount {
            session: 1,
            generation: 2,
            lifecycle: 1,
            account: 0,
        };
        writes.observe(mount);
        writes.push("a");
        writes.push("b");
        let (first, text) = writes.next().unwrap();
        assert_eq!(text, "a");
        assert!(writes.next().is_none());
        writes.finish(first, true);
        let (second, text) = writes.next().unwrap();
        assert_eq!(text, "b");
        writes.push("old");
        writes.observe(Mount {
            lifecycle: 2,
            ..mount
        });
        writes.push("paused");
        assert!(writes.next().is_none());
        writes.observe(Mount {
            lifecycle: 3,
            ..mount
        });
        writes.push("new");
        let (third, text) = writes.next().unwrap();
        assert_eq!(text, "new");
        writes.finish(second, true);
        assert_eq!(writes.active_ticket(), third);
        writes.push("last");
        assert!(writes.next().is_none());
        writes.finish(third, false);
        assert_eq!(writes.next().unwrap().1, "last");
    }
}
