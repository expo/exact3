//! The kept image a host stores between launches (LLP 1162.000 D2). Linked only by a host whose
//! plan has a declared resource that says `keep` ([`Interim::requires_kept`]): it constructs the
//! engine over [`KeptDeclared`], the source that selects the runner's kept path at compile time,
//! so an engine over [`Declared`] links none of this and compiles to what it was before it.
use super::*;

/// The image's format: one tag byte, then each entry's name and bytes, each a little-endian
/// `u32` length and then its bytes. An image under another tag misses and opens as an empty one.
const TAG: u8 = 1;

/// The image of `entries`.
#[inline]
fn encode<'a>(entries: impl Iterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    let mut image = vec![TAG];
    for (name, bytes) in entries {
        for part in [name.as_bytes(), bytes] {
            image.extend_from_slice(&(part.len() as u32).to_le_bytes());
            image.extend_from_slice(part);
        }
    }
    image
}

/// The entries `image` holds, or why it cannot be read. Only the kept answers this plan's
/// resources may hold (`names`), each once, within [`exact_runner::KEPT_ENTRY_BYTES`] and
/// [`exact_runner::KEPT_IMAGE_BYTES`] together, are read; anything else makes the whole image
/// unreadable. Every check reads the lengths and names in place, before anything is copied.
#[inline]
fn decode(image: &[u8], names: &[String]) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
    let Some((&tag, mut rest)) = image.split_first() else {
        return Ok(Vec::new());
    };
    if tag != TAG {
        return Err("its format tag is not this engine's");
    }
    fn part<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
        let (len, after) = rest
            .split_first_chunk::<4>()
            .ok_or("it ends inside a length")?;
        let len = u32::from_le_bytes(*len) as usize;
        let bytes = after.get(..len).ok_or("it ends inside an entry")?;
        *rest = &after[len..];
        Ok(bytes)
    }
    let (mut entries, mut total) = (Vec::<(usize, &[u8])>::new(), 0usize);
    while !rest.is_empty() {
        let name = part(&mut rest)?;
        let bytes = part(&mut rest)?;
        let at = (names.iter().position(|n| n.as_bytes() == name))
            .ok_or("an entry is not a kept answer of this app's plan")?;
        if entries.iter().any(|&(seen, _)| seen == at) {
            return Err("an entry is named twice");
        }
        if bytes.len() > exact_runner::KEPT_ENTRY_BYTES {
            return Err("an entry is over its 256 KiB");
        }
        total += bytes.len();
        if total > exact_runner::KEPT_IMAGE_BYTES {
            return Err("its entries are over 512 KiB together");
        }
        entries.push((at, bytes));
    }
    Ok((entries.into_iter())
        .map(|(at, bytes)| (names[at].clone(), bytes.to_vec()))
        .collect())
}

impl Interim<Declared> {
    /// Whether a delivered plan has a declared resource that says `keep`: a host whose plan
    /// has one constructs [`Interim::<KeptDeclared>`](KeptDeclared), boots with
    /// [`KeptAnswers::open_kept`] and stores what `take_kept` gives.
    #[inline]
    pub fn requires_kept(bytes: &[u8]) -> Result<bool, String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        let keeps = exact_runner::kept_declared_rows(&plan).next().is_some();
        Ok(keeps)
    }
}

/// The interim's data source for a plan whose declared resources say `keep`:
/// [`CapturedInputs<CLOCK, SHOWN>`](CapturedInputs)'s, with its input queue and clock, and it
/// selects the runner's kept path, holds the host's image until the boot takes it, and reads
/// `Cache-Control: no-store` off each reply it parses. Generic, so a product that never names
/// it compiles none of the engine over it.
pub struct KeptDeclared<T = (), const CLOCK: bool = false, const SHOWN: bool = false> {
    image: Vec<(String, Vec<u8>)>,
    /// The tickets whose reply said `no-store`, until each lands.
    no_store: Vec<Ticket>,
    /// Every reply reads as `no-store`: the session's plan draws on a canvas.
    keeps_nothing: bool,
    of: std::marker::PhantomData<T>,
    /// Development only: what the kept path did for this launch, shared with the source of
    /// the boot that replaces a refused one.
    #[cfg(debug_assertions)]
    counts: std::rc::Rc<exact_runner::KeptCounts>,
}

impl<T, const CLOCK: bool, const SHOWN: bool> KeptDeclared<T, CLOCK, SHOWN> {
    fn holding(image: Vec<(String, Vec<u8>)>) -> Self {
        Self {
            image,
            no_store: Vec::new(),
            keeps_nothing: false,
            of: std::marker::PhantomData,
            #[cfg(debug_assertions)]
            counts: Default::default(),
        }
    }

    /// The source of the boot that replaces a refused image's: no image, and in development
    /// this launch's counts.
    fn fallback(&self) -> Self {
        Self {
            #[cfg(debug_assertions)]
            counts: self.counts.clone(),
            ..Self::holding(Vec::new())
        }
    }
}

impl<T, const CLOCK: bool, const SHOWN: bool> DataSource for KeptDeclared<T, CLOCK, SHOWN> {
    #[inline(always)]
    fn selects_timer_index() -> bool {
        CapturedInputs::<CLOCK, SHOWN>::selects_timer_index()
    }
    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        CapturedInputs::<CLOCK, SHOWN>.query(name, args)
    }
    fn has_kept_entry() -> bool {
        true
    }
    fn take_kept_image(&mut self) -> Vec<(String, Vec<u8>)> {
        std::mem::take(&mut self.image)
    }
    fn take_kept_no_store(&mut self, ticket: u64) -> bool {
        let at = self.no_store.iter().position(|&t| t == ticket);
        at.map(|at| self.no_store.swap_remove(at)).is_some() || self.keeps_nothing
    }
    #[cfg(debug_assertions)]
    fn kept_counts_any(&self) -> Option<Box<dyn core::any::Any>> {
        Some(Box::new(self.counts.clone()))
    }
}

/// The captured source's own selections: every one is read from its impl, so the input queue,
/// the clock storage and what each admits cannot differ between the two sources. Only `fresh`
/// and the `no-store` read are the kept door's.
impl<T: 'static, const CLOCK: bool, const SHOWN: bool> Answering for KeptDeclared<T, CLOCK, SHOWN>
where
    CapturedInputs<CLOCK, SHOWN>: Answering,
{
    const CALLS: bool = CapturedInputs::<CLOCK, SHOWN>::CALLS;
    type Clock = <CapturedInputs<CLOCK, SHOWN> as Answering>::Clock;
    const CAPTURES_SHOWN: bool = CapturedInputs::<CLOCK, SHOWN>::CAPTURES_SHOWN;
    const LEGACY_CLOCK: bool = CapturedInputs::<CLOCK, SHOWN>::LEGACY_CLOCK;
    fn fresh() -> Self {
        Self::holding(Vec::new())
    }
    fn issued(&mut self, out: &RequestOut, capability: &Capability) -> bool {
        CapturedInputs::<CLOCK, SHOWN>.issued(out, capability)
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        CapturedInputs::<CLOCK, SHOWN>.released()
    }
    fn land(&mut self, plan: &Plan, ticket: Ticket, reply: Reply) -> Result<Outcome, String> {
        if let Reply::Response { headers, .. } = &reply {
            if exact_runner::says_no_store(headers) {
                self.no_store.push(ticket);
            }
        }
        CapturedInputs::<CLOCK, SHOWN>.land(plan, ticket, reply)
    }
    fn wrote(_: &mut Runner<Self>, _: Verdict, _: &mut Vec<Write>) {}
}

/// The bridge's shown-input bound: a kept source that captures shown inputs.
impl<T: 'static, const CLOCK: bool> CapturesShown for KeptDeclared<T, CLOCK, true> where
    KeptDeclared<T, CLOCK, true>: Answering
{
}

// The captured source's engine traits, by the same macros over the kept source.
engine!(Interim::input_event, clock_journal; impl<T: 'static, const CLOCK: bool, const SHOWN: bool> Engine for Interim<KeptDeclared<T, CLOCK, SHOWN>> where KeptDeclared<T, CLOCK, SHOWN>: Answering);
input::deadlines!(impl<T: 'static, const CLOCK: bool, const SHOWN: bool> Deadlines for Interim<KeptDeclared<T, CLOCK, SHOWN>> where KeptDeclared<T, CLOCK, SHOWN>: Answering);
#[cfg(exact_native)]
use viewport::valid_insets;
#[cfg(exact_native)]
viewport::inset_viewport!(impl<T: 'static, const CLOCK: bool, const SHOWN: bool> InsetViewport for Interim<KeptDeclared<T, CLOCK, SHOWN>> where KeptDeclared<T, CLOCK, SHOWN>: Answering);
shown_input::shown_inputs!(impl<T: 'static, const CLOCK: bool> ShownInputs for Interim<KeptDeclared<T, CLOCK, true>> where KeptDeclared<T, CLOCK, true>: Answering);

impl<T: 'static, const CLOCK: bool, const SHOWN: bool> Interim<KeptDeclared<T, CLOCK, SHOWN>>
where
    KeptDeclared<T, CLOCK, SHOWN>: Answering,
{
    /// Compile an app whose plan keeps declared answers, as [`Interim::new`] does.
    pub fn new_kept(app: &Path, session: u64) -> Result<Self, String> {
        Self::compiled_with_source(&Compiled::new(app)?, session)
    }

    /// Construct from a delivered plan whose declared resources say `keep`, as
    /// [`Interim::from_plan`] does. Inlined into the host, as
    /// [`Interim::from_captured_plan`] is, so the host's constant links decide the runner's
    /// entries where they are formed: a plan with no list links no list entry, and so neither
    /// the list commit nor the kernel's staged commit it alone reaches.
    #[inline(always)]
    pub fn from_kept_plan(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::calling(plan, session, host, viewport, links)
    }

    /// Construct from a delivered plan whose declared resources say `keep`, with the
    /// registry's typed selection, as [`Interim::from_plan_selected`] does. The list entry is
    /// the registry's ([`SelectedLinks::from_registry`]): one whose plan has no list names
    /// none, so the product links neither the list commit nor the kernel's staged commit it
    /// alone reaches, however the host passes the selection along.
    #[inline(always)]
    pub fn from_kept_selected(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: SelectedLinks<KeptDeclared<T, CLOCK, SHOWN>>,
    ) -> Result<Self, String> {
        let input = Self::select_input::<true>(Self::host_input::<true>());
        Self::calling_with_input(plan, session, host, viewport, links, input)
    }

    /// Boot at `url` over `source`, which holds the image's entries, as `open` boots.
    fn boot_kept(
        &mut self,
        url: &str,
        source: KeptDeclared<T, CLOCK, SHOWN>,
    ) -> Result<String, Refusal> {
        let canonical = match self.canonical {
            Some(url_entry) => url_entry(&self.plan, Some(url))?,
            None if url == "/" => url.into(),
            None => {
                return Err(Refusal {
                    reason: Reason::UnknownRoute,
                    detail: url.into(),
                    fix: "open / for a plan without routes",
                })
            }
        };
        let url = canonical.as_str();
        let mut refused = None;
        let verdict = self.turn(Cause::Open(url.into()), |me| {
            // A clock lent before the launch reaches its first settle, as it reaches `open`'s.
            let booted = me.boot_with_lent_clock(|me| {
                let kernel = Kernel::new((me.measure)());
                #[cfg(exact_native)]
                let kernel = me.boot_with_insets(kernel);
                Runner::boot_fresh_with_delivery_linked(
                    me.runner_links(),
                    me.plan.clone(),
                    source,
                    kernel,
                    vec![],
                    Default::default(),
                    exact_runner::Viewport::sized(
                        me.viewport.width as f64,
                        me.viewport.height as f64,
                    ),
                    url,
                )
            });
            // A session whose first tree is refused does not open, and says why.
            if let Err(e) = &booted {
                me.at.refusal = Some(format!("{e:?}"));
                refused.clone_from(&me.at.refusal);
            }
            me.runner = booted.map(Runner::observing_assignments).ok();
            #[cfg(all(test, exact_native))]
            me.seed_late_check();
            #[cfg(exact_native)]
            if let (Some(carrier), Some(runner)) = (&me.dialogs, &mut me.runner) {
                if carrier.publication().commands_selected() {
                    (carrier.hooks().enable)(runner);
                }
            }
            if me.runner.is_some() && me.plan.router.is_none() {
                me.at.url = "/".into();
            }
            me.runner
                .as_ref()
                .map_or(Verdict::CommitRefused, |_| Verdict::Accepted)
        });
        match verdict {
            Verdict::Accepted => Ok(self.at.url.clone()),
            v => Err(Refusal {
                reason: Reason::Table,
                detail: refused.map_or(format!("{v:?}"), |why| format!("{v:?}: {why}")),
                fix: v.fix(),
            }),
        }
    }
}

/// A launch reads a clock lent before it once, as `open`'s one boot does: the boot that replaces
/// a refused image's starts at the instant the refused one read.
impl<T: 'static, const CLOCK: bool, const SHOWN: bool> Interim<KeptDeclared<T, CLOCK, SHOWN>>
where
    KeptDeclared<T, CLOCK, SHOWN>: Answering,
{
    /// Take the clock lent before the launch, and lend the boots its one reading.
    #[inline(always)]
    fn hold_lent_clock(&mut self) -> Option<Box<dyn FnMut() -> f64>> {
        if !CLOCK {
            return None;
        }
        let clock = self.replies.as_mut()?.clock.arm_mut()?;
        let mut host = clock.before_open.take()?;
        let at = host();
        clock.before_open = Some(Box::new(move || at));
        Some(host)
    }

    /// Give the host's clock back: the session's live clock once the launch opened, else the
    /// clock lent before a launch.
    #[inline(always)]
    fn return_lent_clock(&mut self, host: Option<Box<dyn FnMut() -> f64>>) {
        let Some(host) = host else {
            return;
        };
        if self.runner.is_some() {
            self.lend_clock(host);
        } else if let Some(clock) = self.replies.as_mut().and_then(|b| b.clock.arm_mut()) {
            clock.before_open = Some(host);
        }
    }
}

impl<T: 'static, const CLOCK: bool, const SHOWN: bool> KeptAnswers
    for Interim<KeptDeclared<T, CLOCK, SHOWN>>
where
    KeptDeclared<T, CLOCK, SHOWN>: Answering,
{
    fn open_kept(&mut self, url: &str, kept: &[u8]) -> Result<String, Refusal> {
        if self.runner.is_some() {
            return Err(Refusal {
                reason: Reason::Table,
                detail: "the session is already open".into(),
                fix: "boot once with open_kept, then navigate with open",
            });
        }
        let names = exact_runner::kept_image_names(&self.plan);
        let (image, unread) = match decode(kept, &names) {
            Ok(entries) => (entries, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        // A plan that draws on a canvas keeps nothing in this slice: it opens as `open` does,
        // whatever the image holds, and every reply it lands reads as `no-store`.
        #[cfg(exact_canvas_draw)]
        if self.draw_surfaces.is_some() {
            let opened = Engine::open(self, url)?;
            if let Some(runner) = self.runner.as_mut() {
                runner.data().keeps_nothing = true;
                if !kept.is_empty() {
                    runner.log("a plan that draws on a canvas keeps nothing: this launch opened without its kept image, and keeps no answer it lands (LLP 1162.000 D2)");
                }
            }
            return Ok(opened);
        }
        let given: Vec<String> = image.iter().map(|(name, _)| name.clone()).collect();
        // An image never refuses a launch `open` would open: one whose boot is refused boots
        // again from nothing, as `open` boots (the source's `fresh` holds no image), and the
        // next image taken replaces it. A refusal returned is `open`'s. One boot site serves
        // both launches, so a keeping host links no second copy of the boot.
        let source = KeptDeclared::holding(image);
        let fallback = source.fallback();
        let host = self.hold_lent_clock();
        let booted = match self.boot_kept(url, source) {
            Err(refusal) if self.runner.is_none() && !given.is_empty() => {
                self.at.refusal = None;
                (self.boot_kept(url, fallback)).map(|opened| (opened, Some(refusal.detail)))
            }
            opened => opened.map(|opened| (opened, None)),
        };
        self.return_lent_clock(host);
        let (opened, refused) = booted?;
        if let Some(runner) = self.runner.as_mut() {
            if let Some(why) = unread {
                runner.log(format!(
                    "the kept image is unreadable ({why}): this launch shows no kept answer, and the next answer kept replaces the image (LLP 1162.000 D2)"
                ));
            }
            if let Some(detail) = refused {
                runner.log(format!(
                    "the kept image made the launch refuse ({detail}): this launch opened without its kept image, and the next image taken replaces it (LLP 1162.000 D2)"
                ));
                runner.forget_refused_image(&given);
            }
        }
        Ok(opened)
    }

    fn take_kept(&mut self) -> Option<Vec<u8>> {
        let runner = self.runner.as_mut()?;
        runner
            .take_kept_writes()
            .then(|| encode(runner.kept_entries()))
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod promise;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_round_trips_and_a_damaged_one_is_refused_by_name() {
        let entries = [
            ("exact.kept.list", &b"\x01\x02"[..]),
            ("exact.kept.detail", b""),
        ];
        let image = encode(entries.iter().copied());
        let names = [
            "exact.kept.list".to_string(),
            "exact.kept.detail".to_string(),
        ];
        let back = decode(&image, &names).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].0.as_str(), &back[0].1[..]), entries[0]);
        assert_eq!((back[1].0.as_str(), &back[1].1[..]), entries[1]);
        assert_eq!(decode(&[], &names), Ok(Vec::new()));
        assert_eq!(decode(&[TAG], &names), Ok(Vec::new()));
        assert!(decode(&image[..image.len() - 1], &names).is_err());
        let mut other = image.clone();
        other[0] = TAG + 1;
        assert_eq!(
            decode(&other, &names),
            Err("its format tag is not this engine's")
        );
        let only_list = &names[..1];
        assert_eq!(
            decode(&image, only_list),
            Err("an entry is not a kept answer of this app's plan")
        );
    }
}

// In a module of its own: an impl added beside the macro-made impls above would renumber
// theirs and reorder the code of products that never call it.
mod styled;
