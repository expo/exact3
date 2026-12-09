//! A declared source's kept answer (LLP 1162.000 D2, LLP 1172.009 E1): a root resource of a
//! source declared in Contract that says `keep` keeps its last complete answer, and on a host
//! with no rendered page that answer seeds the next launch's commit 0 while the resource is
//! asked again, only when the request that launch sends is the request that fetched it.
//! Linked only through [`KeptEntry`], which a data source selects at compile time
//! ([`DataSource::kept_entry`](super::DataSource)): over any other source each site below folds
//! to what it was before it, and the product links none of it.

use super::kept::kept_name;
use super::{DataSource, ResourceState, Runner};
use exact_plan::{Plan, Value};

/// Whether resource `i` keeps a declared source's answer: a row of the plan (a list's members
/// are numbered after them), it says `keep`, it is not over a list, and its source is declared
/// in Contract. The build refuses `keep` on any other declared-source resource, on one whose
/// request names a secret, and on one whose request reads anything but literals and the router.
#[inline]
pub(crate) fn kept_declared(plan: &Plan, i: usize) -> bool {
    plan.resources.get(i).is_some_and(|row| {
        row.keep
            && !row.transient
            && row.each.len == 0
            && plan.fetch_named(plan.str(row.source)).is_some()
    })
}

/// The resources of `plan` that keep a declared source's answer.
#[inline]
pub fn kept_declared_rows(plan: &Plan) -> impl Iterator<Item = usize> + '_ {
    (0..plan.resources.len()).filter(move |&i| kept_declared(plan, i))
}

/// The store names a kept image may hold for `plan` (LLP 1162.000 D2): one for each resource
/// that keeps a declared source's answer. A host's image holding any other name is unreadable.
#[inline]
pub fn kept_image_names(plan: &Plan) -> Vec<String> {
    (kept_declared_rows(plan))
        .map(|i| kept_name(plan.str(plan.resources[i].name)))
        .collect()
}

/// The most bytes one entry of a kept image may hold.
pub const KEPT_ENTRY_BYTES: usize = super::kept::MAX_KEPT_BYTES;
/// The most bytes a kept image's entries may hold together.
pub const KEPT_IMAGE_BYTES: usize = super::kept::KEPT_TOTAL_BYTES;

/// The key of the request resource `i` sends for `args`: a digest of its source's declaration
/// as lowered (every field of its `fetches` row), of its parameters' types and its answer's
/// type, and of every argument the launch feeds it, the `with` parameters included.
#[inline]
pub(super) fn request_key(plan: &Plan, i: usize, args: &[Value]) -> Option<Value> {
    use sha2::{Digest, Sha256};
    let row = &plan.resources[i];
    let fetch = plan.fetch_named(plan.str(row.source))?;
    let text = |s| Value::str(plan.str(s));
    // A record argument is positional: its field names, which the request's body is written
    // with, are only in its parameter's type.
    let (mut places, mut types) = (vec![0; plan.types.len()], Vec::new());
    for p in plan.sources[fetch.source.0 as usize].params.iter() {
        type_print(
            plan,
            plan.source_params[p.0 as usize].ty,
            &mut places,
            &mut types,
        )?;
    }
    type_print(plan, row.ty, &mut places, &mut types)?;
    let pairs = |range| {
        let parts = plan.fetch_parts(range);
        Value::list(
            parts
                .flat_map(|(n, v)| [Value::str(n), Value::str(v)])
                .collect(),
        )
    };
    let declaration = Value::list(vec![
        text(row.source),
        text(fetch.method),
        text(fetch.url),
        text(fetch.origin),
        pairs(fetch.params),
        pairs(fetch.headers),
        text(fetch.body),
        text(fetch.document),
        text(fetch.pointer),
        Value::list(types),
        Value::list(args.to_vec()),
    ]);
    let mut w = exact_plan::bytes::Writer::default();
    declaration.encode(&mut w);
    Some(Value::str(&format!("{:x}", Sha256::digest(w.into_vec()))))
}

/// The structure of a type the key covers, a parameter's or the answer's: its kind, name, list
/// maximum, element and named fields, at any depth the build admits. A type row is written in full where
/// the walk first meets it, and `places` keeps where (one more than its first value's index in
/// `out`); each later reference to it is that place negated. So the print grows with the plan's
/// type rows, not with the paths through them, and two prints are equal only when their types
/// are. A row outside the plan's type table is a damaged plan, whose request has no key.
#[inline]
fn type_print(
    plan: &Plan,
    ty: exact_plan::TypesId,
    places: &mut [u32],
    out: &mut Vec<Value>,
) -> Option<()> {
    let place = places.get_mut(ty.0 as usize)?;
    if *place != 0 {
        out.push(Value::Number(-f64::from(*place)));
        return Some(());
    }
    *place = out.len() as u32 + 1;
    let row = plan.type_(ty);
    out.push(Value::Number(row.kind as u8 as f64));
    out.push(Value::str(plan.str(row.name)));
    let maximum = plan.list_maximum(ty).map_or(0, |m| m.get());
    out.push(Value::Number(f64::from(maximum)));
    out.push(Value::Bool(row.elem.is_some()));
    if let Some(elem) = row.elem {
        type_print(plan, elem, places, out)?;
    }
    out.push(Value::Number(row.fields.len as f64));
    for f in row.fields.iter() {
        let f = plan.field(f);
        out.push(Value::str(plan.str(f.name)));
        type_print(plan, f.ty, places, out)?;
    }
    Some(())
}

/// What a site in the shared runner asks of the declared kept path.
pub(super) enum Hook<'a> {
    /// Seed commit 0 from the source's image, after the other kept seeds; never at a page's
    /// boot.
    Seed(&'a [bool]),
    /// An answer landed for resource `i`; `whole` is false for a stream's message or a
    /// `no-store` reply. Whether the declared path took it.
    Landed {
        i: usize,
        args: &'a [Value],
        value: &'a Value,
        whole: bool,
    },
}

/// The declared kept path, which a data source selects ([`DataSource::kept_entry`](super::DataSource))
/// when its host boots with a kept image.
pub struct KeptEntry<D: DataSource> {
    hook: fn(&mut Runner<D>, Hook<'_>) -> bool,
    /// The host's image, which the source holds until the boot takes it, once.
    image: fn(&mut D) -> Vec<(String, Vec<u8>)>,
    /// Whether the reply to a ticket said `Cache-Control: no-store`, asked once as it lands.
    no_store: fn(&mut D, u64) -> bool,
    /// Development only: the counts the source adds this path's work to, if any.
    #[cfg(debug_assertions)]
    counts: fn(&D) -> Option<std::rc::Rc<KeptCounts>>,
}

/// Development only: what a launch's declared kept path did, counted across every runner a
/// session boots for that launch, the one a refused image's boot discards included (the cost
/// law's check, LLP 1177.010 W10).
#[cfg(debug_assertions)]
#[derive(Debug, Default)]
pub struct KeptCounts {
    /// Images a runner took from its source holding an entry: each a read of the host's file.
    pub images: std::cell::Cell<usize>,
    /// Entries seeded into a store, each time one is.
    pub seeds: std::cell::Cell<usize>,
    /// A store's device-state observations, from its kept seed on: shared with the store, which
    /// stays `Send`.
    pub reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl<D: DataSource> Copy for KeptEntry<D> {}
impl<D: DataSource> Clone for KeptEntry<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D: DataSource> KeptEntry<D> {
    /// The declared kept path over a source that holds the host's image (`image`, taken once
    /// at boot) and says which replies were `no-store` (`no_store`, asked once as one lands).
    pub const fn linked(
        image: fn(&mut D) -> Vec<(String, Vec<u8>)>,
        no_store: fn(&mut D, u64) -> bool,
    ) -> Self {
        Self {
            hook: Runner::kept_hook,
            image,
            no_store,
            #[cfg(debug_assertions)]
            counts: |_| None,
        }
    }

    /// Development only: this path, adding its work to the counts `counts` gives.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub const fn counted(self, counts: fn(&D) -> Option<std::rc::Rc<KeptCounts>>) -> Self {
        Self { counts, ..self }
    }

    /// Development only: [`Self::linked`], encoding every kept entry again at each landed
    /// answer, the seeded excess work the cost law's check refuses.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub const fn reencoding_all(
        image: fn(&mut D) -> Vec<(String, Vec<u8>)>,
        no_store: fn(&mut D, u64) -> bool,
    ) -> Self {
        Self {
            hook: |r, hook| {
                let landed = matches!(hook, Hook::Landed { .. });
                let taken = r.kept_hook(hook);
                if landed {
                    r.reencode_every_entry();
                }
                taken
            },
            image,
            no_store,
            #[cfg(debug_assertions)]
            counts: |_| None,
        }
    }
}

/// Whether a reply says it must not be stored (`Cache-Control: no-store`): what a source that
/// selects the kept path reads of each reply it parses.
#[inline]
pub fn says_no_store(headers: &[(String, String)]) -> bool {
    (headers.iter())
        .filter(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
        .flat_map(|(_, value)| value.split(','))
        .any(|directive| directive.trim().eq_ignore_ascii_case("no-store"))
}

/// The sites in the shared runner, each one line there: over a source that selects no kept
/// path each folds to what the line was before it.
impl<D: DataSource> Runner<D> {
    /// The first frame's kept answers ([`Runner::seed_at_boot`]), then a declared source's,
    /// but at a page's or a checkpoint's boot.
    #[inline(always)]
    pub(super) fn seed_at_launch(
        &mut self,
        seeded: &[bool],
        ready: bool,
        private: bool,
        page: bool,
    ) {
        self.seed_at_boot(seeded, ready, private);
        if let Some(kept) = self.kept_entry.filter(|_| !page) {
            (kept.hook)(self, Hook::Seed(seeded));
        }
    }

    /// Keep a landed answer: a declared source's under its request's key, any other as
    /// [`Runner::keep_answer`] does.
    #[inline(always)]
    pub(super) fn keep_landed(
        &mut self,
        i: usize,
        args: &[Value],
        value: &Value,
        ticket: u64,
        message: bool,
    ) {
        if let Some(kept) = self.kept_entry {
            let whole = !(kept.no_store)(&mut self.data, ticket) && !message;
            if (kept.hook)(
                self,
                Hook::Landed {
                    i,
                    args,
                    value,
                    whole,
                },
            ) {
                return;
            }
        }
        self.keep_answer(i, args, value);
    }

    /// Whether resource `i` shows a declared source's kept answer that no reply has replaced
    /// since boot: never an answer to a checkpoint or a carry, which would restore it current.
    #[inline(always)]
    pub(super) fn unanswered_kept(&self, i: usize) -> bool {
        self.kept_entry.is_some()
            && kept_declared(&self.plan, i)
            && (self.resources[i].state.as_ref()).is_some_and(|s| s.slept)
    }

    /// What a carry leaves out: a resource a write affects, or an unanswered kept seed.
    #[inline(always)]
    pub(super) fn uncarried(&self, i: usize) -> bool {
        self.written(i) || self.unanswered_kept(i)
    }

    /// Drain the kept answers' writes alone (LLP 1162.000 D2), leaving every other write for
    /// [`Runner::take_store_writes`]: whether a committed commit changed a kept answer since
    /// the last drain.
    pub fn take_kept_writes(&mut self) -> bool {
        self.store.take_kept_writes()
    }

    /// Every kept answer the store holds, by name: what a host's kept image holds.
    pub fn kept_entries(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.store.kept_entries()
    }
}

impl<D: DataSource> Runner<D> {
    fn kept_hook(&mut self, hook: Hook<'_>) -> bool {
        match hook {
            Hook::Seed(seeded) => self.seed_kept_declared(seeded),
            Hook::Landed {
                i,
                args,
                value,
                whole,
            } => {
                if !kept_declared(&self.plan, i) {
                    return false;
                }
                self.keep_declared(i, args, value, whole);
            }
        }
        true
    }

    /// What this launch feeds resource `i`'s request, evaluated before anything is installed:
    /// every argument, the `with` parameters included, when its gate is open; `None` when the
    /// gate is closed or an input is not known. The build admits only literals, the router and
    /// derives and pure functions of them, so this is what the settlement computes.
    fn launch_request(&self, i: usize) -> Option<Vec<Value>> {
        use crate::instance::{Deps, Input};
        fn after_its_inputs(deps: &Deps, d: usize, seen: &mut [bool], order: &mut Vec<usize>) {
            if std::mem::replace(&mut seen[d], true) {
                return;
            }
            for input in deps.inputs(&deps.derives[d]) {
                if let Input::Derive(e) = input {
                    after_its_inputs(deps, e, seen, order);
                }
            }
            order.push(d);
        }
        let row = self.resource_row(i).clone();
        let deps = self.sites.deps();
        let (mut seen, mut order) = (vec![false; self.plan.derives.len()], Vec::new());
        for a in row.args.iter().chain(row.gate.iter()) {
            let reads = deps.reads_of(&self.plan, self.plan.arg(a).expr);
            for input in deps.inputs(&reads) {
                if let Input::Derive(d) = input {
                    after_its_inputs(deps, d, &mut seen, &mut order);
                }
            }
        }
        let mut derives: Vec<Option<Value>> = vec![None; self.plan.derives.len()];
        let eval = |derives: &[Option<Value>], code| {
            let mut env = self.env(&[], &[]);
            env.derives = derives;
            crate::vm::eval(self.plan.code(code), &env, &[]).ok()
        };
        for d in order {
            derives[d] = Some(eval(&derives, self.plan.derives[d].body)?.value);
        }
        for g in row.gate.iter() {
            if eval(&derives, self.plan.arg(g).expr)?.value != Value::Bool(true) {
                return None;
            }
        }
        (row.args.iter())
            .map(|a| eval(&derives, self.plan.arg(a).expr).map(|o| o.value))
            .collect()
    }

    /// Each declared kept resource shows the answer kept for the request this launch sends, and
    /// is asked again at launch. An entry kept for another request (another declaration,
    /// arguments or `with` parameters), or a resource whose gate is closed, shows the
    /// placeholder, and the entry stays for the landing reply to replace. A private session or
    /// a launch with a presence secret locked shows none. A locked launch still forgets an
    /// account-scoped row's entry, and holds the image's other entries, unshown, so that any
    /// image the host takes next (after a write to forget an entry the boot found obsolete, or
    /// this one) keeps them.
    fn seed_kept_declared(&mut self, seeded: &[bool]) {
        if !self.keeping.modules {
            return;
        }
        let locked = self.store.opened_locked();
        let image = self
            .kept_entry
            .map_or_else(Vec::new, |kept| (kept.image)(&mut self.data));
        #[cfg(debug_assertions)]
        let counts = self.kept_entry.and_then(|kept| (kept.counts)(&self.data));
        #[cfg(debug_assertions)]
        if let Some(counts) = &counts {
            let taken = counts.images.get() + usize::from(!image.is_empty());
            counts.images.set(taken);
            self.store.count_reads_into(counts.reads.clone());
        }
        // Only this plan's kept resources' entries reach the store (the door refuses an image
        // holding any other). An account-scoped row's answer can be another account's at this
        // launch: an entry kept for one is forgotten, never seeded (`kept::account_scoped`).
        let names = kept_image_names(&self.plan);
        let account: Vec<String> = (kept_declared_rows(&self.plan))
            .filter(|&i| self.account_row(i))
            .map(|i| kept_name(self.plan.str(self.resource_row(i).name)))
            .collect();
        let image: Vec<_> = (image.into_iter())
            .filter(|(name, _)| names.contains(name))
            .collect();
        for (name, bytes) in image {
            if account.contains(&name) {
                self.store.forget_unread_kept(&name);
                continue;
            }
            #[cfg(debug_assertions)]
            if let Some(counts) = &counts {
                counts.seeds.set(counts.seeds.get() + 1);
            }
            self.store.seed_kept(&name, bytes);
        }
        if locked {
            return;
        }
        let rows: Vec<usize> = kept_declared_rows(&self.plan).collect();
        for i in rows {
            if seeded[i] || self.resources[i].state.is_some() {
                continue;
            }
            let name = kept_name(self.plan.str(self.resource_row(i).name));
            let Some((key, value)) = self.store.kept(&name).and_then(super::kept::decode) else {
                continue;
            };
            let args = self.launch_request(i);
            let key_now = args
                .as_ref()
                .and_then(|args| request_key(&self.plan, i, args));
            let why = match (&args, key_now) {
                (None, _) => "its gate is closed or its request is not known at launch",
                (_, Some(now)) if key.as_slice() == std::slice::from_ref(&now) => {
                    match self.check_shape(i, &value) {
                        Ok(()) => "",
                        Err(_) => "it no longer fits its shape",
                    }
                }
                _ => "it was kept for another request",
            };
            let (Some(mut args), "") = (args, why) else {
                let line =
                    super::lines::kept_refused(self.plan.str(self.resource_row(i).name), None, why);
                self.keeping.refused.push((i, line));
                continue;
            };
            let row = self.resource_row(i);
            args.truncate(row.args.len as usize - usize::from(row.context));
            self.resources[i].state = Some(ResourceState {
                inspection_generation: 0,
                args,
                value: crate::held::Held::new(value),
                store_revision: self.store.revision(),
                placeholder: false,
                kept_seed: true,
                answered_for: None,
                asleep: false,
                // No answer until a fresh one, asked at launch, lands: `current` is false, and
                // the settlement asks with it shown, as for a value kept across idleness
                // (LLP 1161.001 D1).
                slept: true,
                origin: 0,
            });
        }
    }

    /// Keep resource `i`'s landed answer under the key of the request that fetched it,
    /// replacing the entry kept for any other: one entry a resource. A stream's message or a
    /// `no-store` reply is not kept, and leaves the entry as it was; a private session, or one
    /// whose launch began with a presence secret locked, keeps nothing, and neither does an
    /// account-scoped row, whose answer can be another account's at the next launch.
    fn keep_declared(&mut self, i: usize, args: &[Value], value: &Value, whole: bool) {
        self.answered_waiting(i, args, false);
        if !whole || !self.keeping.modules || self.store.opened_locked() || self.account_row(i) {
            return;
        }
        let name = kept_name(self.plan.str(self.resource_row(i).name));
        let Some(key) = request_key(&self.plan, i, args) else {
            return;
        };
        let entry = super::kept::encode(&[key], value);
        if entry.len() > super::kept::MAX_KEPT_BYTES {
            self.answered_waiting(i, args, true);
            self.store.forget_kept(&name);
            self.log(format!(
                "too big to keep: resource `{}` answered with more than {} KiB counting its key, so the next launch shows its placeholder until it answers (LLP 1027 D4)",
                self.plan.str(self.resource_row(i).name),
                super::kept::MAX_KEPT_BYTES / 1024,
            ));
            return;
        }
        self.answered_waiting(i, args, true);
        self.make_room(&name, entry.len());
        self.store.keep(&name, entry);
    }

    /// The seeded excess work the cost law's check refuses: every entry encoded again.
    #[cfg(debug_assertions)]
    fn reencode_every_entry(&mut self) {
        let all: Vec<(String, Vec<u8>)> = (self.store.kept_entries())
            .map(|(n, v)| (n.to_string(), v.to_vec()))
            .collect();
        for (name, bytes) in all {
            if let Some((args, value)) = super::kept::decode(&bytes) {
                let again = super::kept::encode(&args, &value);
                self.store.forget_kept(&name);
                self.store.keep(&name, again);
            }
        }
    }

    /// The host's kept image made the boot refuse, and the launch opened without it: each of
    /// its entries is forgotten, so the next image the host takes replaces the file.
    pub fn forget_refused_image(&mut self, names: &[String]) {
        for name in names {
            self.store.forget_unread_kept(name);
        }
    }
}

#[cfg(test)]
#[path = "kept_key_tests.rs"]
mod key_tests;

#[cfg(test)]
#[path = "kept_account_tests.rs"]
mod account_tests;
