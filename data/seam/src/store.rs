//! The store: durable client state as the runner holds it.
//!
//! @ref LLP 1018 D1 (snapshot in, writes out) / D3 (the grant is the load list)
//!
//! The host reads the app's kept secrets into a snapshot before boot and
//! persists the writes after each commit; the runner never reaches a
//! platform. A read is a map lookup; a write is a map update and a
//! [`StoreWrite`] for the host. The `secret.keep <name>` lines of the data
//! crate's grants say which names exist: an ungranted name reads as absent
//! and refuses a write, identically on every host. The grants are read by
//! one parse of the whole set ([`crate::grants`]): a set that does not parse
//! names nothing, as a native host holds nothing, and each refusal says why.

use crate::source::DataError;

mod presence;
mod socket;
pub use socket::{Socket, SocketCall};

/// Durable client state as the runner holds it (LLP 1018 D1): the host's
/// snapshot of the app's kept secrets, read before boot, and the writes
/// since, which the host persists after each commit. The runner never
/// reaches a platform — a read is a map lookup; a write is a map update and
/// a [`StoreWrite`] for the host. The grant (`secret.keep <name>` lines in
/// [`DataSource::grants`]) is the load list: an ungranted name reads as
/// absent and refuses a write, identically on every host.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Store {
    granted: Vec<String>,
    scope_reader: ScopeReader,
    /// Why nothing is granted: the grants did not parse.
    unparsed: Option<String>,
    /// A child executor may see only the intersection with its own grants.
    restricted: bool,
    values: std::collections::BTreeMap<String, Vec<u8>>,
    /// The granted names whose line carries a presence policy (LLP 1133.010
    /// D4), in declaration order: each one's occupancy is a runner-owned
    /// entry of `values` (`exact.presence.<name>`), and its bytes are never
    /// there while it is locked or pending (D5).
    presence: Vec<(String, exact_grants::Presence)>,
    /// The snapshot it opened with held a granted secret (LLP 1027 D4,
    /// 2026-10-10): a launch's fact, unchanged by later writes.
    opened_with_secrets: bool,
    /// It opened with a presence name locked or pending: the launch shows no
    /// kept answer (LLP 1133.010 D5).
    opened_locked: bool,
    /// A read of a locked name's value this answer made, which a Rust
    /// source's answer fails for (`InvalidAccessError`, D5).
    locked_read: std::cell::RefCell<Option<String>>,
    writes: Vec<StoreWrite>,
    /// Monotonic within a transaction; restored with a refused transaction.
    revision: u64,
    /// Device-state observations: secrets and external storage both make
    /// resources device-dependent at bake (LLP 1018 D4 / LLP 1027 D4).
    reads: ReadCount,
    /// Of those, draws of secure randomness (LLP 1069.005 D2).
    entropy: std::cell::Cell<usize>,
    /// Device topics the answer being made watches (`native.watch`, LLP
    /// 1016.002): taken by the runner after each answer.
    topics: std::cell::RefCell<Vec<String>>,
    /// Topics the app's durable writes announced (`sqlite:<path>`,
    /// `app:/<path>`, LLP 1030.004 D2): the host takes them and tells the
    /// app's other sessions, never this one.
    announced: std::cell::RefCell<Vec<String>>,
    /// Socket operations the mutation being answered, or the mapper of the
    /// frame being parsed, staged, by the index of the resource that owns
    /// each socket (LLP 1016.000 D7): taken by the runner after each such
    /// turn, which publishes them only if its commit stands.
    sockets: Vec<(usize, crate::SocketOp)>,
    /// Socket operations a turn of an answer sent, by the same index:
    /// taken by the runner after the turn, and
    /// sent once its commit stands, whatever becomes of the answer.
    answer_sockets: Vec<(usize, crate::SocketOp)>,
    /// Each open socket's buffered bytes at the start of the turn, by its
    /// resource's index: what its handle's `bufferedAmount` starts from.
    socket_buffered: Vec<(usize, u64)>,
    /// Each open socket's stream ticket at the start of the turn, by its
    /// resource's index: a Rust handle on another ticket is stale.
    socket_open: Vec<(usize, u64)>,
    /// Which sockets the call being made may send on (LLP 1016.003 D4), and
    /// a mapper call's overload, which fails its frame.
    socket_call: SocketCall,
    socket_overload: Option<String>,
    /// The runner's clock as the call being made started, ms: when a timer
    /// a TypeScript answer arms now is due (LLP 1027.000 D1). The runner
    /// sets it before each call into its data source.
    clock_ms: f64,
    /// Each entry's value before its first write since the open checkpoint:
    /// what a refused transaction puts back. A checkpoint costs what the
    /// transaction writes, not the store's size. Checkpoints do not nest.
    undo: Vec<(String, Option<Vec<u8>>)>,
    /// Bytes copied into `undo` since the store was made.
    copied: usize,
}

// A module mirror must remain importless. Its host already enforced the whole
// grant set; scopes there read only secret names. Ordinary stores retain the
// strict reader, including for nested child scopes.
// The strict reader reads through the archive's grant grammar (LLP
// 1047.001), so a store names none when the archive links no I/O.
#[derive(Debug, Clone, Copy, Default)]
enum ScopeReader {
    #[default]
    Module,
    Strict(crate::grants::GrantsLink),
}
impl ScopeReader {
    fn read(self, grants: &str) -> Vec<String> {
        match self {
            ScopeReader::Module => module_secret_names(grants),
            ScopeReader::Strict(link) => crate::grants::parse_with(grants, link)
                .map(|set| set.secrets().map(str::to_string).collect())
                .unwrap_or_default(),
        }
    }
}
impl PartialEq for ScopeReader {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ScopeReader::Module, ScopeReader::Module) => true,
            (ScopeReader::Strict(a), ScopeReader::Strict(b)) => match (a, b) {
                (Some(a), Some(b)) => std::ptr::fn_addr_eq(*a, *b),
                (None, None) => true,
                _ => false,
            },
            _ => false,
        }
    }
}
fn module_secret_names(grants: &str) -> Vec<String> {
    module_secret_lines(grants)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// [`module_secret_names`] with each name's presence policy.
fn module_secret_lines(grants: &str) -> Vec<(String, Option<exact_grants::Presence>)> {
    grants
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            if words.next()? != "secret.keep" {
                return None;
            }
            let name = words.next()?;
            let policy: Vec<&str> = words.collect();
            if !exact_grants::valid_name(name) || name.starts_with(exact_grants::PRESENCE_PREFIX) {
                return None;
            }
            let presence = exact_grants::presence_words(&policy).ok()?;
            Some((name.to_string(), presence))
        })
        .collect()
}

/// One write for the host to persist, in order: `value` `None` forgets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreWrite {
    /// The secret's name.
    pub name: String,
    /// The value to keep, or `None` to forget: a secret's or a state's text, a kept answer's canonical bytes.
    pub value: Option<Vec<u8>>,
    /// Already persisted through an exclusive lease. Hosts update their
    /// snapshots and discard older retries without writing it again.
    pub durable: bool,
}

/// Why the store refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The name is not in the app's `secret.keep` grants.
    Refused(String),
    /// The app's grants did not parse, so they name nothing: the name, then
    /// why ([`crate::grants::refusal`]).
    Unparsed(String, String),
    /// The name is locked behind the person's presence: its value is read
    /// with `store.unlock` (LLP 1133.010 D5).
    Locked(String),
    /// The name would be kept locked, and this device keeps no locked
    /// secret now (D5, D15).
    NotSupported(String),
}

impl From<StoreError> for DataError {
    fn from(e: StoreError) -> Self {
        DataError::Unavailable(match e {
            StoreError::Refused(name) => format!("secret {name} is not granted"),
            StoreError::Unparsed(name, why) => format!("secret {name} is not granted: {why}"),
            StoreError::Locked(name) => presence::locked_message(&name),
            StoreError::NotSupported(name) => presence::unsupported_message(&name),
        })
    }
}

#[doc(hidden)]
#[allow(missing_docs)]
pub struct StoreCheckpoint {
    revision: u64,
    /// How many writes stood at the checkpoint: the ones after it are new.
    pub writes: usize,
}

/// What a host's store snapshot changed (LLP 1126.001 WP12): anything at all,
/// and whether a name a resource reads did. Only the second re-asks readers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreChange {
    /// Some kept name differed.
    pub any: bool,
    /// A name a resource reads differed: not a kept answer or a persisted slot.
    pub read: bool,
}
impl Store {
    /// The store for `grants` (its `secret.keep <name>` lines, when the whole
    /// set parses), filled from `snapshot`; an entry the grant does not name
    /// is dropped. A value is bytes: a secret's text, or the runner's own.
    pub fn new(grants: &str, snapshot: impl IntoIterator<Item = (String, Vec<u8>)>) -> Store {
        // One body for every caller's snapshot type (LLP 1047 §6).
        Store::from_snapshot(
            grants,
            snapshot.into_iter().collect(),
            Some(crate::grants::validate),
        )
    }

    /// [`Store::new`] reading I/O grants through what the archive links
    /// (LLP 1047.001).
    pub fn new_linked(
        grants: &str,
        snapshot: impl IntoIterator<Item = (String, Vec<u8>)>,
        link: crate::grants::GrantsLink,
    ) -> Store {
        Store::from_snapshot(grants, snapshot.into_iter().collect(), link)
    }

    fn from_snapshot(
        grants: &str,
        snapshot: Vec<(String, Vec<u8>)>,
        link: crate::grants::GrantsLink,
    ) -> Store {
        let (granted, presence, unparsed): (Vec<String>, Vec<_>, _) =
            match crate::grants::parse_with(grants, link) {
                Ok(set) => (
                    set.secrets().map(str::to_string).collect(),
                    set.presence().map(|(n, p)| (n.to_string(), p)).collect(),
                    None,
                ),
                Err(errors) => (
                    Vec::new(),
                    Vec::new(),
                    Some(crate::grants::refusal(&errors)),
                ),
            };
        Self::from_names(
            granted,
            presence,
            unparsed,
            ScopeReader::Strict(link),
            snapshot,
        )
    }

    /// Local mirror inside an importless logic module (LLP 1029): the host
    /// validates the complete declaration before loading the snapshot and
    /// atomically validates every returned write. This grants no host access.
    /// Host runners must use `new`, which validates the declaration itself.
    pub fn module_mirror(grants: &str, snapshot: Vec<(String, Vec<u8>)>) -> Store {
        let lines = module_secret_lines(grants);
        let presence = (lines.iter())
            .filter_map(|(n, p)| Some((n.clone(), p.clone()?)))
            .collect();
        Self::from_names(
            lines.into_iter().map(|(n, _)| n).collect(),
            presence,
            None,
            ScopeReader::default(),
            snapshot,
        )
    }

    fn from_names(
        granted: Vec<String>,
        presence: Vec<(String, exact_grants::Presence)>,
        unparsed: Option<String>,
        scope_reader: ScopeReader,
        snapshot: Vec<(String, Vec<u8>)>,
    ) -> Store {
        let mut values = snapshot
            .into_iter()
            .filter(|(n, _)| {
                granted.iter().any(|g| g == n)
                    || (Store::is_kept(n) && presence::admits_entry(n, &presence))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let opened_locked = presence::settle_entries(&mut values, &presence);
        let opened_with_secrets = opened_locked || values.keys().any(|n| !Store::is_kept(n));
        Store {
            granted,
            scope_reader,
            unparsed,
            restricted: false,
            values,
            presence,
            opened_with_secrets,
            opened_locked,
            locked_read: Default::default(),
            writes: Vec::new(),
            revision: 0,
            reads: ReadCount::new(0),
            entropy: std::cell::Cell::new(0),
            topics: Default::default(),
            announced: Default::default(),
            sockets: Vec::new(),
            answer_sockets: Vec::new(),
            socket_buffered: Vec::new(),
            socket_open: Vec::new(),
            socket_call: SocketCall::None,
            socket_overload: None,
            clock_ms: 0.0,
            undo: Vec::new(),
            copied: 0,
        }
    }

    /// The names the grant allows, in declaration order.
    pub fn granted(&self) -> &[String] {
        &self.granted
    }

    /// Why no name is granted, when the grants did not parse: what a host
    /// journals once and each refusal carries.
    pub fn unparsed(&self) -> Option<&str> {
        self.unparsed.as_deref()
    }

    fn refused(&self, name: &str) -> StoreError {
        match &self.unparsed {
            Some(why) => StoreError::Unparsed(name.to_string(), why.clone()),
            None => StoreError::Refused(name.to_string()),
        }
    }

    /// Run one child executor with only its admitted secret grants. Values,
    /// observations, and writes remain in this transaction; even unwinding
    /// restores the caller's grant scope. Nested scopes can only narrow access.
    pub fn with_grants<T>(&mut self, grants: &str, call: impl FnOnce(&mut Store) -> T) -> T {
        struct Scope<'a> {
            store: &'a mut Store,
            granted: Vec<String>,
            presence: Vec<(String, exact_grants::Presence)>,
            restricted: bool,
        }
        impl Drop for Scope<'_> {
            fn drop(&mut self) {
                self.store.granted = std::mem::take(&mut self.granted);
                self.store.presence = std::mem::take(&mut self.presence);
                self.store.restricted = self.restricted;
            }
        }
        let admitted = self.scope_reader.read(grants);
        let narrowed = self
            .granted
            .iter()
            .filter(|name| admitted.contains(name))
            .cloned()
            .collect();
        let granted = std::mem::replace(&mut self.granted, narrowed);
        let narrowed_presence = (self.presence.iter())
            .filter(|(name, _)| admitted.contains(name))
            .cloned()
            .collect();
        let presence = std::mem::replace(&mut self.presence, narrowed_presence);
        let restricted = std::mem::replace(&mut self.restricted, true);
        let scope = Scope {
            store: self,
            granted,
            presence,
            restricted,
        };
        call(scope.store)
    }

    fn is_granted(&self, name: &str) -> bool {
        !Self::is_kept(name) && self.granted.iter().any(|g| g == name)
    }

    /// The runner's own names (LLP 1027 D4): a kept answer for a
    /// store-reading resource lives beside the app's secrets under this
    /// prefix, persisted by the host like any write, never granted to the
    /// app — `get` sees nothing there, `set` refuses — and never counted as
    /// a read or a revision.
    pub const KEPT: &'static str = "exact.kept.";
    /// The most the kept answers hold together: the runner keeps no more,
    /// and a host's snapshot need read no more (LLP 1027 D4).
    /// Maximum kept entry payload bytes.
    #[doc(hidden)]
    pub const KEPT_DATA_BYTES: usize = 256 * 1024;
    /// Maximum kept entry bytes including the argument list header.
    #[doc(hidden)]
    pub const MAX_KEPT_BYTES: usize = Self::KEPT_DATA_BYTES + 5;
    /// Maximum total kept answer bytes across the store.
    pub const KEPT_TOTAL_BYTES: usize = 2 * Self::MAX_KEPT_BYTES;

    /// The runner's persisted states (LLP 1116 D5): `state … persist`'s
    /// value lives under this prefix and the state's name, as JSON text,
    /// owned by the runner as a kept answer is. A host keeps these in the
    /// platform's preference store, never its secret store.
    pub const STATE: &'static str = "exact.state.";

    fn is_kept(name: &str) -> bool {
        Store::runner_owned(name)
    }

    /// Whether `name` is the runner's own — a kept answer or a persisted
    /// state — which no grant reaches.
    pub fn runner_owned(name: &str) -> bool {
        name.starts_with(Store::KEPT)
            || name.starts_with(Store::STATE)
            || name.starts_with(Store::PRESENCE)
    }

    /// A kept answer, by the runner (uncounted, ungated).
    #[doc(hidden)]
    pub fn kept(&self, name: &str) -> Option<&[u8]> {
        self.values.get(name).map(Vec::as_slice)
    }

    /// Every kept answer's name and length, by the runner.
    #[doc(hidden)]
    pub fn kept_lengths(&self) -> Vec<(String, usize)> {
        self.values
            .iter()
            .filter(|(name, _)| name.starts_with(Store::KEPT))
            .map(|(name, value)| (name.clone(), value.len()))
            .collect()
    }

    /// Keep an answer for the next boot, by the runner: a write for the host
    /// to persist that bumps no revision, so store-reading resources do not
    /// re-answer because one of them was answered.
    #[doc(hidden)]
    pub fn keep(&mut self, name: &str, value: Vec<u8>) {
        debug_assert!(Store::is_kept(name));
        if self.values.get(name) == Some(&value) {
            return;
        }
        self.remember(name);
        self.values.insert(name.to_string(), value.clone());
        self.writes.push(StoreWrite {
            durable: false,
            name: name.to_string(),
            value: Some(value),
        });
    }

    /// Discard an incompatible runner-owned answer without dirtying app secrets.
    #[doc(hidden)]
    pub fn forget_kept(&mut self, name: &str) {
        debug_assert!(Store::is_kept(name));
        self.remember(name);
        if self.values.remove(name).is_some() {
            self.writes.push(StoreWrite {
                durable: false,
                name: name.to_string(),
                value: None,
            });
        }
    }

    /// Forget a kept answer the host has and did not read: nothing in
    /// memory, so only the write for the host to persist.
    #[doc(hidden)]
    pub fn forget_unread_kept(&mut self, name: &str) {
        debug_assert!(Store::is_kept(name) && !self.values.contains_key(name));
        self.writes.push(StoreWrite {
            durable: false,
            name: name.to_string(),
            value: None,
        });
    }

    /// Whether the snapshot this store opened with held a granted secret:
    /// then an empty-store answer the bake computed does not describe this
    /// device (LLP 1027 D4). Uncounted, the runner's question.
    #[doc(hidden)]
    pub fn opened_with_secrets(&self) -> bool {
        self.opened_with_secrets
    }

    /// The kept value under `name` — `None` when nothing is kept, or when
    /// `name` is not granted (the same fact, as `process.env` has it), or
    /// when what is kept is not text.
    ///
    /// A presence name that is locked or pending reads `None` here, and the
    /// answer that read it fails with `InvalidAccessError`, as data code's
    /// `store.get` throws ([`Store::read`]): its value is `store.unlock`'s.
    pub fn get(&self, name: &str) -> Option<&str> {
        match self.read(name) {
            Ok(value) => value,
            Err(_) => {
                *self.locked_read.borrow_mut() = Some(name.to_owned());
                None
            }
        }
    }

    /// [`Store::get`], refusing a locked or pending presence name by name.
    pub fn read(&self, name: &str) -> Result<Option<&str>, StoreError> {
        if Store::is_kept(name) {
            return Ok(None);
        }
        self.reads.set(self.reads.get() + 1);
        if !self.is_granted(name) {
            return Ok(None);
        }
        if self.occupancy(name).is_some_and(|o| o.locked()) {
            return Err(StoreError::Locked(name.to_owned()));
        }
        Ok(self
            .values
            .get(name)
            .and_then(|v| std::str::from_utf8(v).ok()))
    }

    /// Keep `value` under `name`, replacing what was there; refused outside
    /// the grant. Keeping what is already kept changes nothing, as Web
    /// Storage's `setItem` does nothing then: no revision and no write, so a
    /// source that writes as it answers does not make the store's readers
    /// stale with a value they already have.
    ///
    /// A presence name in its locked state (locked, pending, or absent under
    /// a mandatory line) keeps nothing here: the write carries the value to
    /// the host's backend, which keeps it locked (LLP 1133.010 D5).
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), StoreError> {
        if !self.is_granted(name) {
            return Err(self.refused(name));
        }
        if self.writes_locked(name) {
            return self.set_locked(name, value);
        }
        if self.values.get(name).map(Vec::as_slice) == Some(value.as_bytes()) {
            return Ok(());
        }
        self.remember(name);
        self.values.insert(name.to_string(), value.into());
        self.written_plain(name);
        self.revision += 1;
        self.writes.push(StoreWrite {
            durable: false,
            name: name.to_string(),
            value: Some(value.into()),
        });
        Ok(())
    }

    /// Forget `name` (the host forgets it too, whether or not anything was
    /// kept); refused outside the grant. Forgetting an absent name leaves
    /// the revision unchanged, so its readers stay current.
    pub fn forget(&mut self, name: &str) -> Result<(), StoreError> {
        if !self.is_granted(name) {
            return Err(self.refused(name));
        }
        if self.values.contains_key(name)
            || self
                .occupancy(name)
                .is_some_and(|state| state != crate::presence::Occupancy::Absent)
        {
            self.remember(name);
            self.values.remove(name);
            self.absent(name);
            self.revision += 1;
        }
        self.writes.push(StoreWrite {
            durable: false,
            name: name.to_string(),
            value: None,
        });
        Ok(())
    }

    /// Validate a lease for a plain secret. Presence-protected names use the
    /// presence backend, whose unlock and occupancy cannot be bypassed.
    pub fn check_exclusive(&self, name: &str) -> Result<(), StoreError> {
        if !self.is_granted(name) || Store::is_kept(name) {
            return Err(self.refused(name));
        }
        if self.writes_locked(name) {
            return Err(StoreError::Locked(name.to_owned()));
        }
        self.read(name).map(|_| ())
    }

    /// Update a snapshot with a value already persisted under an exclusive lease.
    pub fn set_durable(&mut self, name: &str, value: &str) -> Result<(), StoreError> {
        let first = self.writes.len();
        self.set(name, value)?;
        if self.writes.len() == first {
            self.writes.push(StoreWrite {
                name: name.into(),
                value: Some(value.into()),
                durable: true,
            });
        }
        for write in &mut self.writes[first..] {
            write.durable = true;
        }
        Ok(())
    }

    /// Update a snapshot after an exclusive lease removed its persisted value.
    pub fn forget_durable(&mut self, name: &str) -> Result<(), StoreError> {
        let first = self.writes.len();
        self.forget(name)?;
        for write in &mut self.writes[first..] {
            write.durable = true;
        }
        Ok(())
    }

    /// The names with a kept value, sorted — never the values.
    pub fn names(&self) -> Vec<&str> {
        self.values
            .keys()
            .filter(|name| self.visible(name))
            .map(String::as_str)
            .collect()
    }

    /// Whether this scope sees entry `name`: everything, or in a child's
    /// narrowed scope its granted names and their occupancy.
    fn visible(&self, name: &str) -> bool {
        !self.restricted || self.is_granted(name) || presence::presence_entry(name, &self.presence)
    }

    /// Adopt a host snapshot without publishing its values as new writes.
    /// The open checkpoint can restore it if settlement refuses the change.
    ///
    /// Presence occupancy is the backend's, never a snapshot's: the entries
    /// stay, and a locked or pending name's bytes in the snapshot are dropped
    /// (LLP 1133.010 D4).
    #[doc(hidden)]
    pub fn refresh_snapshot(&mut self, snapshot: Vec<(String, Vec<u8>)>) -> StoreChange {
        let mut next: std::collections::BTreeMap<_, _> = snapshot
            .into_iter()
            .filter(|(name, _)| {
                self.is_granted(name)
                    || (Self::runner_owned(name) && !name.starts_with(Store::PRESENCE))
            })
            .collect();
        for (name, value) in self.values.iter() {
            if name.starts_with(Store::PRESENCE) {
                next.insert(name.clone(), value.clone());
            }
        }
        presence::settle_entries(&mut next, &self.presence);
        let mut names: Vec<String> = self.values.keys().chain(next.keys()).cloned().collect();
        names.sort();
        names.dedup();
        let mut change = StoreChange::default();
        for name in names {
            if self.values.get(&name) == next.get(&name) {
                continue;
            }
            change.any = true;
            change.read |= !Self::runner_owned(&name);
            self.remember(&name);
            match next.get(&name) {
                Some(value) => {
                    self.values.insert(name, value.clone());
                }
                None => {
                    self.values.remove(&name);
                }
            }
        }
        // A kept answer or a persisted slot is the runner's own record, never
        // a reader's input: two sessions keeping different answers to one
        // reader would otherwise re-ask each other without end.
        if change.read {
            self.revision += 1;
        }
        change
    }

    /// Everything kept: what a reload carries (`Carried::store`).
    pub fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        self.values
            .iter()
            .filter(|(name, _)| self.visible(name))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// The writes since the last take, in order.
    pub fn take_writes(&mut self) -> Vec<StoreWrite> {
        if !self.restricted {
            return std::mem::take(&mut self.writes);
        }
        // A child cannot inspect another child's pending secret values.
        let (visible, hidden) = std::mem::take(&mut self.writes)
            .into_iter()
            .partition(|write: &StoreWrite| self.is_granted(&write.name));
        self.writes = hidden;
        visible
    }

    /// Observe app filesystem or database access without reading a secret.
    /// The existing resource dependency marker also governs external storage:
    /// bake emits a placeholder, then the host refreshes after first pixel.
    /// This changes neither the store revision nor its persisted values.
    pub fn observe_external_read(&self) {
        self.reads.set(self.reads.get() + 1);
    }

    /// The answer being made drew secure randomness (LLP 1069.005 D2): a
    /// device read like any other, and one bake compiles no value for, since
    /// that value would be one draw shared by every install.
    pub fn observe_entropy(&self) {
        self.observe_external_read();
        self.entropy.set(self.entropy.get() + 1);
    }

    /// How many draws of secure randomness so far.
    pub fn entropy_draws(&self) -> usize {
        self.entropy.get()
    }

    /// The answer being made watches `topic`: the device announces when it
    /// changes, and the resource is asked again (LLP 1016.002). A watched
    /// answer is the device's, so it counts as a read too.
    pub fn observe_topic(&self, topic: &str) {
        self.observe_external_read();
        let mut topics = self.topics.borrow_mut();
        if !topics.iter().any(|t| t == topic) {
            topics.push(topic.to_owned());
        }
    }

    /// Stage `op` on the socket of resource `resource` for the mutation
    /// being answered or the frame being parsed (LLP 1016.000 D7).
    pub fn stage_socket(&mut self, resource: usize, op: crate::SocketOp) {
        self.sockets.push((resource, op));
    }

    /// Stage `op` on the socket of resource `resource` for the turn of an
    /// answer being run (LLP 1016.000 D7).
    pub fn stage_answer_socket(&mut self, resource: usize, op: crate::SocketOp) {
        self.answer_sockets.push((resource, op));
    }

    /// The operations turns of answers sent since the last take.
    pub fn take_answer_sockets(&mut self) -> Vec<(usize, crate::SocketOp)> {
        std::mem::take(&mut self.answer_sockets)
    }

    /// Set the turn's socket snapshot (see `socket_buffered`).
    pub fn set_socket_buffered(&mut self, snapshot: Vec<(usize, u64)>) {
        self.socket_buffered = snapshot;
    }

    /// Each open socket's buffered bytes at the start of this turn, by the
    /// index of the resource that owns it.
    pub fn socket_buffered(&self) -> &[(usize, u64)] {
        &self.socket_buffered
    }

    /// Set the runner's clock for the call about to be made ([`Store::clock_ms`]).
    pub fn set_clock_ms(&mut self, ms: f64) {
        self.clock_ms = ms;
    }

    /// The runner's clock as the call being made started, ms; zero where no
    /// runner set it (a bake's store).
    pub fn clock_ms(&self) -> f64 {
        self.clock_ms
    }

    /// The socket operations staged since the last take, left staged.
    pub fn staged_sockets(&self) -> &[(usize, crate::SocketOp)] {
        &self.sockets
    }

    /// The socket operations staged since the last take.
    pub fn take_sockets(&mut self) -> Vec<(usize, crate::SocketOp)> {
        std::mem::take(&mut self.sockets)
    }

    /// The topics watched since the last take.
    pub fn take_topics(&self) -> Vec<String> {
        std::mem::take(&mut self.topics.borrow_mut())
    }

    /// A durable write changed what `topic` names (LLP 1030.004 D2).
    pub fn announce_topic(&self, topic: &str) {
        let mut announced = self.announced.borrow_mut();
        if !announced.iter().any(|t| t == topic) {
            announced.push(topic.to_owned());
        }
    }

    /// The topics announced since the last take.
    pub fn take_announced(&self) -> Vec<String> {
        std::mem::take(&mut self.announced.borrow_mut())
    }

    /// How many device-state observations so far, including secret reads.
    pub fn reads(&self) -> usize {
        self.reads.get()
    }

    #[doc(hidden)]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Open a checkpoint (the last one's undo entries are no longer needed).
    #[doc(hidden)]
    pub fn checkpoint(&mut self) -> StoreCheckpoint {
        self.undo.clear();
        StoreCheckpoint {
            revision: self.revision,
            writes: self.writes.len(),
        }
    }

    /// Put back every entry written since `c`, newest first.
    #[doc(hidden)]
    pub fn restore(&mut self, c: StoreCheckpoint) {
        while let Some((name, old)) = self.undo.pop() {
            match old {
                Some(value) => self.values.insert(name, value),
                None => self.values.remove(&name),
            };
        }
        self.revision = c.revision;
        self.writes.truncate(c.writes);
    }

    /// Record `name`'s value before a write, for `restore`.
    fn remember(&mut self, name: &str) {
        let old = self.values.get(name).cloned();
        self.copied += name.len() + old.as_ref().map_or(0, Vec::len);
        self.undo.push((name.to_string(), old));
    }

    /// Bytes copied to make transactions refusable, since the store was made.
    pub fn copied_bytes(&self) -> usize {
        self.copied
    }
}

impl Store {
    /// The writes recorded so far, in order (the runner journals the new
    /// ones once a commit stands).
    #[doc(hidden)]
    pub fn writes(&self) -> &[StoreWrite] {
        &self.writes
    }

    /// Bit-exact canonical projection of [`Store`] without `..` (LLP 1196 D1a).
    #[doc(hidden)]
    pub fn project_canonical(
        &self,
        enc: &mut impl StoreCanonicalSink,
        boundary_violations: &mut Vec<&'static str>,
    ) {
        let Store {
            granted,
            scope_reader,
            unparsed,
            restricted,
            values,
            presence,
            opened_with_secrets,
            opened_locked,
            locked_read,
            writes,
            revision,
            reads,
            entropy,
            topics,
            announced,
            sockets,
            answer_sockets,
            socket_buffered,
            socket_open,
            socket_call,
            socket_overload,
            clock_ms,
            undo,
            copied,
        } = self;

        // `reads`, `entropy`, `copied`, `revision` are bookkeeping/diagnostic counters;
        // `clock_ms` is overwritten before each call from `Runner.now_ms` (projected in Runner).
        let _ = (revision, reads, entropy, clock_ms, copied);

        enc.tag(b"STORE");
        enc.count_item();
        enc.u64(granted.len() as u64);
        for name in granted {
            enc.str(name);
        }
        match scope_reader {
            ScopeReader::Module => enc.u8(0),
            ScopeReader::Strict(link) => {
                enc.u8(1);
                enc.bool(link.is_some());
            }
        }
        enc.bool(unparsed.is_some());
        if let Some(why) = unparsed {
            enc.str(why);
        }
        enc.bool(*restricted);
        enc.u64(values.len() as u64);
        for (k, v) in values.iter() {
            enc.count_item();
            enc.str(k);
            enc.bytes(v);
        }
        enc.u64(presence.len() as u64);
        for (name, policy) in presence {
            enc.str(name);
            enc.str(&format!("{policy:?}"));
        }
        enc.bool(*opened_with_secrets);
        enc.bool(*opened_locked);
        let lr = locked_read.borrow();
        enc.bool(lr.is_some());
        if let Some(name) = lr.as_deref() {
            enc.str(name);
        }
        enc.u64(writes.len() as u64);
        for w in writes {
            enc.str(&w.name);
            enc.bool(w.durable);
            enc.bool(w.value.is_some());
            if let Some(v) = &w.value {
                enc.bytes(v);
            }
        }
        let topics_ref = topics.borrow();
        enc.u64(topics_ref.len() as u64);
        for t in topics_ref.iter() {
            enc.str(t);
        }
        let ann_ref = announced.borrow();
        enc.u64(ann_ref.len() as u64);
        for a in ann_ref.iter() {
            enc.str(a);
        }
        if !sockets.is_empty() || !answer_sockets.is_empty() || !undo.is_empty() {
            boundary_violations.push("Store.inflight_transaction");
        }
        enc.u64(sockets.len() as u64);
        enc.u64(answer_sockets.len() as u64);
        enc.u64(socket_buffered.len() as u64);
        for &(r, n) in socket_buffered {
            enc.u64(r as u64);
            enc.u64(n);
        }
        enc.u64(socket_open.len() as u64);
        for &(r, t) in socket_open {
            enc.u64(r as u64);
            enc.u64(t);
        }
        enc.str(&format!("{socket_call:?}"));
        enc.bool(socket_overload.is_some());
        if let Some(why) = socket_overload {
            enc.str(why);
        }
        enc.u64(undo.len() as u64);
    }
}

/// Sink used by runner canonical state projection without coupling the seam to the encoder.
#[doc(hidden)]
#[allow(missing_docs)]
pub trait StoreCanonicalSink {
    fn tag(&mut self, tag: &[u8]);
    fn count_item(&mut self);
    fn u8(&mut self, value: u8);
    fn u64(&mut self, value: u64);
    fn bool(&mut self, value: bool);
    fn str(&mut self, value: &str);
    fn bytes(&mut self, value: &[u8]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_changes_readers_only_when_a_value_or_presence_was_kept() {
        for durable in [false, true] {
            for (policy, snapshot) in [
                ("", vec![]),
                ("", vec![("token".into(), b"".to_vec())]),
                ("", vec![("token".into(), b"kept".to_vec())]),
                (" user-presence", vec![]),
                (" user-presence optional", vec![]),
                (
                    " user-presence optional",
                    vec![("token".into(), b"kept".to_vec())],
                ),
                (
                    " user-presence",
                    vec![(format!("{}token", Store::PRESENCE), b"locked".to_vec())],
                ),
                (
                    " user-presence",
                    vec![(format!("{}token", Store::PRESENCE), b"pending".to_vec())],
                ),
            ] {
                let mut store = Store::new(&format!("secret.keep token{policy}"), snapshot);
                let before = store.snapshot();
                let occupied = store.has("token");
                let revision = store.revision();
                let checkpoint = store.checkpoint();
                for _ in 0..2 {
                    if durable {
                        store.forget_durable("token").unwrap();
                    } else {
                        store.forget("token").unwrap();
                    }
                    assert_eq!(store.read("token"), Ok(None));
                    assert!(!store.has("token") && !store.locked("token"));
                    assert_eq!(store.revision(), revision + u64::from(occupied));
                }
                assert_eq!(
                    store.writes(),
                    vec![
                        StoreWrite {
                            name: "token".into(),
                            value: None,
                            durable
                        };
                        2
                    ]
                );
                if !occupied {
                    assert_eq!(store.copied_bytes(), 0);
                }
                store.restore(checkpoint);
                assert_eq!(store.snapshot(), before);
                assert_eq!(store.revision(), revision);
                assert!(store.writes().is_empty());
            }
        }
    }

    #[test]
    fn module_mirror_has_only_its_host_endowed_secret_scope() {
        let mut mirror = Store::module_mirror(
            "secret.keep token\nnet.fetch https://example.test",
            vec![
                ("token".into(), "value".into()),
                ("other".into(), "hidden".into()),
            ],
        );
        assert_eq!(mirror.get("token"), Some("value"));
        assert_eq!(mirror.get("other"), None);
        mirror.with_grants("secret.keep other", |s| {
            assert!(s.set("token", "no").is_err())
        });
        assert!(mirror.set("token", "yes").is_ok());
        let mut mirror = Store::module_mirror(
            "secret.keep exact.kept.token",
            vec![("exact.kept.token".into(), "hidden".into())],
        );
        assert_eq!(mirror.get("exact.kept.token"), None);
        assert!(mirror.set("exact.kept.token", "no").is_err());
    }

    #[test]
    fn a_checkpoint_copies_what_the_transaction_writes_not_the_store() {
        let kept = format!("{}answer", Store::KEPT);
        let big = "x".repeat(1 << 20);
        let mut store = Store::new(
            "secret.keep token\n",
            [
                (kept.clone(), big.clone().into_bytes()),
                ("token".into(), "old".into()),
            ],
        );
        let c = store.checkpoint();
        store.set("token", "new").unwrap();
        assert!(store.copied_bytes() < 64, "{}", store.copied_bytes());
        store.restore(c);
        assert_eq!(store.get("token"), Some("old"));
        assert_eq!(store.kept(&kept), Some(big.as_bytes()));
        assert!(store.take_writes().is_empty());
    }

    #[test]
    fn grants_that_do_not_parse_name_no_secret_and_every_refusal_says_why() {
        // One camelCase secret name among valid lines invalidates the grants.
        // A native host holds nothing; neither does this.
        let kept = format!("{}answer", Store::KEPT);
        let mut store = Store::new(
            "net.fetch https://crew.test\nsecret.keep crewHost\nsecret.keep token\n",
            [
                ("token".into(), "old".into()),
                ("crewHost".into(), "h".into()),
                (kept.clone(), "seed".into()),
            ],
        );
        assert!(store.granted().is_empty());
        assert_eq!(store.get("token"), None);
        assert_eq!(store.get("crewHost"), None);
        assert_eq!(store.names(), [kept.as_str()], "the runner's own stay");
        let why = "the app's grants did not parse: line 2: `crewHost` is not a secret name ([a-z0-9._-]{1,64})";
        assert_eq!(store.unparsed(), Some(why));
        for refused in [store.set("token", "new"), store.forget("token")] {
            assert_eq!(
                DataError::from(refused.unwrap_err()),
                DataError::Unavailable(format!("secret token is not granted: {why}"))
            );
        }
        assert!(store.take_writes().is_empty());
        // A child's scope reads the same parse.
        let mut parent = Store::new("secret.keep a\nsecret.keep b", []);
        parent.with_grants("secret.keep a\nsecret.keep B", |scope| {
            assert!(scope.set("a", "1").is_err());
        });
        assert_eq!(parent.unparsed(), None);
        assert!(parent.set("a", "1").is_ok());
    }

    #[test]
    fn keeping_what_is_kept_is_no_change() {
        let mut store = Store::new("secret.keep token\n", [("token".into(), "same".into())]);
        let before = store.revision();
        store.set("token", "same").unwrap();
        assert_eq!(store.revision(), before);
        assert!(store.take_writes().is_empty());
        store.set("token", "new").unwrap();
        assert_eq!(store.revision(), before + 1);
        assert_eq!(store.take_writes().len(), 1);
        let revision = store.revision();
        assert_eq!(
            store.refresh_snapshot(store.snapshot()),
            StoreChange::default()
        );
        assert_eq!(store.revision(), revision);
        let kept = format!("{}token", Store::KEPT);
        let mut peer = store.snapshot();
        peer.push((kept.clone(), b"answer".to_vec()));
        let change = store.refresh_snapshot(peer);
        assert!(
            change.any && !change.read,
            "a kept answer is no reader's input"
        );
        assert_eq!(store.revision(), revision);
        assert!(
            store
                .refresh_snapshot(vec![("token".into(), b"peer".to_vec())])
                .read
        );
        assert_eq!(store.revision(), revision + 1);
    }
}

/// The declared kept path's own reads and writes (LLP 1162.000 D2): linked only by a host that
/// boots with a kept image.
impl Store {
    /// Hold `bytes` under the kept name `name` as the host's image gave it: a value the boot
    /// read, not a write to persist.
    #[inline]
    #[doc(hidden)]
    pub fn seed_kept(&mut self, name: &str, bytes: Vec<u8>) {
        debug_assert!(Store::is_kept(name));
        self.values.insert(name.to_string(), bytes);
    }

    /// Drain the kept answers' writes alone, leaving every other write (a
    /// secret's, a state's) in order for [`Store::take_writes`]: whether any was there.
    #[inline]
    #[doc(hidden)]
    pub fn take_kept_writes(&mut self) -> bool {
        let before = self.writes.len();
        self.writes.retain(|w| !w.name.starts_with(Store::KEPT));
        self.writes.len() != before
    }

    /// Every kept answer the store holds, by name, in name order.
    #[inline]
    #[doc(hidden)]
    pub fn kept_entries(&self) -> impl Iterator<Item = (&str, &[u8])> {
        (self.values.iter())
            .filter(|(name, _)| name.starts_with(Store::KEPT))
            .map(|(name, value)| (name.as_str(), value.as_slice()))
    }
}

/// The store's count of device-state observations. A development build also adds each to the
/// tally a kept launch's cost law reads across every runner it boots
/// ([`Store::count_reads_into`]).
#[cfg(not(debug_assertions))]
type ReadCount = std::cell::Cell<usize>;

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default)]
struct ReadCount(
    std::cell::Cell<usize>,
    Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
);

#[cfg(debug_assertions)]
impl ReadCount {
    fn new(n: usize) -> Self {
        Self(std::cell::Cell::new(n), None)
    }

    fn get(&self) -> usize {
        self.0.get()
    }

    fn set(&self, n: usize) {
        if let Some(tally) = &self.1 {
            let more = n.saturating_sub(self.0.get());
            tally.fetch_add(more, std::sync::atomic::Ordering::Relaxed);
        }
        self.0.set(n);
    }
}

/// Two stores' counts compare as their counts alone.
#[cfg(debug_assertions)]
impl PartialEq for ReadCount {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

#[cfg(debug_assertions)]
impl Store {
    /// Development only: add each device-state observation from now on to `tally` as well.
    #[doc(hidden)]
    pub fn count_reads_into(&mut self, tally: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        self.reads.1 = Some(tally);
    }
}

/// A store is `Send`, as a session's state may move to another thread; the development tally
/// it counts reads into keeps it so.
const _: () = {
    const fn send<T: Send>() {}
    send::<Store>()
};
