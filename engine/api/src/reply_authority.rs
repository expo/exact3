//! Authority for one-shot work issued by a running engine (LLP 1172.005 E11).
use crate::Construction;
use alloc::string::String;
use core::num::NonZeroU64;
use core::sync::atomic::{AtomicU64, Ordering};
use exact_model::{CapabilityInfo, Class, Kind, Recovery, Ticket, Verdict};
#[cfg(not(exact_core_no_std))]
use std::hash::{BuildHasher, Hasher, RandomState};

/// The construction's process-local identity. The issuer never recycles an identity,
/// even after the engine and all its carriers have been dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplyStamp(NonZeroU64);

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Session,
    Generation,
    Stamp,
    Owner,
}

#[derive(Clone, Debug, Default)]
pub struct ReplyEpoch {
    stamp: Option<ReplyStamp>,
    generation: u64,
}

impl ReplyEpoch {
    /// Rotate the construction stamp and generation so every capability minted
    /// before this fence is rejected with [`Verdict::StaleGeneration`] (`LLP 1212.000` D4).
    pub fn rotate(&mut self) {
        self.stamp = None;
        self.generation = 0;
    }

    /// Mint a reply for an owner supplied by an allocator that never reuses its leases.
    pub fn issue_for_owner(
        &mut self,
        session: u64,
        ticket: Ticket,
        owner: u64,
    ) -> (CapabilityInfo, ReplyStamp) {
        self.issue_kind(session, ticket, owner, Kind::OneShot)
    }

    /// Mint a durable capability for an owner supplied by an allocator that never reuses
    /// its leases (LLP 1177 §5, LLP 1172.008 E9).
    pub fn issue_durable(
        &mut self,
        session: u64,
        ticket: Ticket,
        owner: u64,
        recovery: Recovery,
    ) -> (CapabilityInfo, ReplyStamp) {
        self.issue_kind(session, ticket, owner, Kind::Durable(recovery))
    }

    fn issue_kind(
        &mut self,
        session: u64,
        ticket: Ticket,
        owner: u64,
        kind: Kind,
    ) -> (CapabilityInfo, ReplyStamp) {
        let construction = self.construction(session);
        (
            CapabilityInfo {
                ticket,
                session,
                generation: construction.generation,
                owner,
                kind,
            },
            construction.stamp,
        )
    }

    pub fn construction(&mut self, session: u64) -> Construction {
        let stamp = match self.stamp {
            Some(stamp) => stamp,
            None => {
                static NEXT_CONSTRUCTION: AtomicU64 = AtomicU64::new(0);
                let previous = NEXT_CONSTRUCTION
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |serial| {
                        serial.checked_add(1)
                    })
                    .expect("reply construction identity space exhausted");
                let stamp = ReplyStamp(NonZeroU64::new(previous + 1).unwrap());
                // The public generation also distinguishes processes. Its high bit
                // reserves the old build's range while staying exact in JSON.
                #[cfg(not(exact_core_no_std))]
                let mixed = {
                    let mut hasher = RandomState::new().build_hasher();
                    hasher.write_u64(previous);
                    hasher.finish()
                };
                #[cfg(exact_core_no_std)]
                let mixed = {
                    let mut z = previous.wrapping_add(0x9e37_79b9_7f4a_7c15)
                        ^ (&raw const NEXT_CONSTRUCTION as usize as u64);
                    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    z ^ (z >> 31)
                };
                self.generation = (mixed & ((1 << 52) - 1)) | (1 << 52);
                self.stamp = Some(stamp);
                stamp
            }
        };
        Construction {
            session,
            generation: self.generation,
            stamp,
        }
    }

    pub fn admit(
        &self,
        session: u64,
        info: &CapabilityInfo,
        stamp: &ReplyStamp,
        issued: impl FnOnce(Ticket) -> Option<(u64, Verdict)>,
    ) -> Verdict {
        let construction = Construction {
            session: info.session,
            generation: info.generation,
            stamp: *stamp,
        };
        if let Err(verdict) = self.check_construction(session, &construction, |_| true) {
            return verdict;
        }
        match issued(info.ticket) {
            Some((owner, _)) if info.owner != owner => Verdict::OwnerGone,
            Some((_, status)) => status,
            None => Verdict::UnknownCapability,
        }
    }

    /// Admit a durable completion. Refuses non-durable capabilities before touching the
    /// ticket table, then enforces `(session, generation, stamp, owner)` authority.
    pub fn admit_durable(
        &self,
        session: u64,
        info: &CapabilityInfo,
        stamp: &ReplyStamp,
        issued: impl FnOnce(Ticket) -> Option<(u64, Verdict)>,
    ) -> Verdict {
        if info.class() != Class::Durable {
            return Verdict::CommitRefused;
        }
        self.admit(session, info, stamp, issued)
    }

    #[doc(hidden)]
    pub fn check_construction(
        &self,
        session: u64,
        construction: &Construction,
        compares: impl Fn(Comparison) -> bool,
    ) -> Result<(), Verdict> {
        if compares(Comparison::Session) && construction.session != session {
            return Err(Verdict::WrongSession);
        }
        let Some(current) = self.stamp else {
            return Err(Verdict::StaleGeneration);
        };
        if compares(Comparison::Generation) && construction.generation != self.generation {
            return Err(Verdict::StaleGeneration);
        }
        if compares(Comparison::Stamp) && current != construction.stamp {
            return Err(Verdict::StaleGeneration);
        }
        Ok(())
    }
}

impl ReplyStamp {
    /// A construction identity in the scene wire's generation range. One is
    /// reserved for scene producers that have no construction-scoped effects.
    #[doc(hidden)]
    pub fn scene_generation(self) -> Result<u32, String> {
        u32::try_from(self.0.get())
            .ok()
            .and_then(|serial| serial.checked_add(1))
            .ok_or_else(|| "scene construction generations exhausted; restart the process".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::{BTreeMap, HashSet},
        env,
        process::Command,
        time::Instant,
    };

    fn construction_generation() -> u64 {
        let generation = ReplyEpoch::default().issue_for_owner(7, 1, 1).0.generation;
        assert!(((1 << 52)..(1 << 53)).contains(&generation));
        assert_eq!(generation as f64 as u64, generation);
        generation
    }

    fn pairwise_distinct(generations: impl IntoIterator<Item = u64>) -> bool {
        let mut seen = HashSet::new();
        generations
            .into_iter()
            .all(|generation| seen.insert(generation))
    }

    #[test]
    fn construction_generations_differ_across_processes() {
        const CHILD: &str = "EXACT_REPLY_GENERATION_CHILD";
        const OUTPUT: &str = "reply-generation=";
        if env::var_os(CHILD).is_some() {
            println!("\n{OUTPUT}{}", construction_generation());
            return;
        }

        let start = Instant::now();
        let child_generation = || {
            let output = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "reply_authority::tests::construction_generations_differ_across_processes",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(output.status.success(), "{stdout}\n{:?}", output.stderr);
            stdout
                .lines()
                .find_map(|line| line.strip_prefix(OUTPUT))
                .expect("the child must issue one generation")
                .parse::<u64>()
                .unwrap()
        };
        let local = [construction_generation(), construction_generation()];
        let children = [child_generation(), child_generation()];
        assert!(
            pairwise_distinct(local),
            "two local constructions reused a generation"
        );
        assert!(
            pairwise_distinct(local.into_iter().chain(children)),
            "two processes reused a generation"
        );
        assert!(!pairwise_distinct(
            local.into_iter().chain([children[0]; 2])
        ));
        println!(
            "four constructions across three processes: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn ten_thousand_construction_generations_are_distinct() {
        let start = Instant::now();
        let generations = (0..10_000).map(|_| construction_generation());
        assert!(
            pairwise_distinct(generations),
            "a construction reused a generation"
        );
        assert!(!pairwise_distinct([construction_generation(); 10_000]));
        println!("10,000 constructions in one process: {:?}", start.elapsed());
    }

    #[test]
    fn admission_looks_up_only_the_addressed_owner() {
        for retained in [8, 64] {
            let mut epoch = ReplyEpoch::default();
            let issued: BTreeMap<_, _> = (1..=retained)
                .map(|ticket| (ticket, epoch.issue_for_owner(7, ticket, ticket)))
                .collect();
            let (current, stamp) = &issued[&retained];
            let check = |info: &CapabilityInfo, seed_scan| {
                let mut accesses = 0;
                let start = Instant::now();
                let verdict = epoch.admit(7, info, stamp, |ticket| {
                    if seed_scan {
                        for entry in &issued {
                            std::hint::black_box(entry);
                            accesses += 1;
                        }
                    }
                    accesses += 1;
                    issued
                        .get(&ticket)
                        .map(|(info, _)| (info.owner, Verdict::Queued))
                });
                println!(
                    "{retained} leases: {verdict:?}, {accesses} accesses, {:?}",
                    start.elapsed()
                );
                (verdict, accesses)
            };
            let mut wrong = current.clone();
            wrong.session += 1;
            assert_eq!(check(&wrong, false), (Verdict::WrongSession, 0));
            wrong.session = current.session;
            wrong.generation += 1;
            assert_eq!(check(&wrong, false), (Verdict::StaleGeneration, 0));
            wrong.generation = current.generation;
            wrong.owner += 1;
            assert_eq!(check(&wrong, false), (Verdict::OwnerGone, 1));
            assert_eq!(check(current, false), (Verdict::Queued, 1));
            let within_bound = |(_, accesses)| accesses <= 1;
            assert!(within_bound(check(current, false)));
            assert!(!within_bound(check(current, true)));
        }
    }
}
