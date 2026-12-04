//! TUF-verified app OTA check, stage, activate, crash-marker tracking, and
//! `report_unhealthy` demotion/rollback engine (LLP 1210.007 D1, LLP 1193 D1.5).
use crate::ed25519::PureEd25519Verifier;
use crate::storage::{
    CrashMarker, DeliverySlots, ExitReason, ReleaseSlot, TrustStore, DEFAULT_HEALTH_WINDOW_SECS,
    DEMOTION_CRASH_THRESHOLD,
};
use crate::{DeliveryError, Result};
use exact_trust::{
    sha256_bytes, sha256_hex, verify_release, verify_root_chain, verify_root_self_signature,
    Ed25519Verifier, TargetsMetadata, TrustState, VerifierPolicy,
};

/// Result of `DeliveryClient::check_update`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate {
        sequence: u64,
        root_version: u64,
    },
    Available {
        targets: TargetsMetadata,
        root_version: u64,
        manifest_sha256: String,
    },
}

/// Result of activating a staged release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivationOutcome {
    pub active: ReleaseSlot,
    pub previous_good: Option<ReleaseSlot>,
    pub crash_marker: CrashMarker,
}

/// Outcome of a boot crash-marker inspection, exit event, or `report_unhealthy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HealthDecision {
    Healthy,
    Armed {
        consecutive_crashes: u8,
    },
    IgnoredExit {
        reason: ExitReason,
    },
    Demoted {
        demoted: ReleaseSlot,
        rolled_back_to: Option<ReleaseSlot>,
        reason: String,
    },
}

/// Opt-in app OTA client parameterized over storage (`TrustStore`) and Ed25519
/// verifier (`PureEd25519Verifier` by default — zero `ring`).
pub struct DeliveryClient<S, V = PureEd25519Verifier> {
    store: S,
    verifier: V,
    policy: VerifierPolicy,
    health_window_secs: u64,
}

impl<S: TrustStore> DeliveryClient<S, PureEd25519Verifier> {
    pub fn new(store: S) -> Self {
        Self::with_verifier(store, PureEd25519Verifier)
    }

    /// Bootstraps a fresh `TrustStore` from a pinned TUF `root.1` envelope,
    /// verifying its self-signature before atomically persisting `TrustState`.
    pub fn bootstrap(mut store: S, initial_root: &[u8], now: u64) -> Result<Self> {
        let verifier = PureEd25519Verifier;
        let policy = VerifierPolicy::default();
        let meta = verify_root_self_signature(initial_root, Some(now), &verifier, policy)
            .map_err(DeliveryError::Trust)?;
        let state = TrustState {
            domain: meta.domain,
            channel: meta.channel,
            root_version: meta.version,
            root_bytes: initial_root.to_vec(),
            timestamp_seq_floor: 0,
            timestamp_sha256: None,
            timestamp_floor_keys: None,
            targets_seq_floor: 0,
            targets_sha256: [0u8; 32],
            time_floor: meta.issued_at.min(now),
        };
        verify_root_chain(&state, Some(now), &[], &verifier, policy)
            .map_err(|e| DeliveryError::Trust(e.error))?;
        store.save_trust_state(&state)?;
        Ok(Self {
            store,
            verifier,
            policy,
            health_window_secs: DEFAULT_HEALTH_WINDOW_SECS,
        })
    }
}

impl<S: TrustStore, V: Ed25519Verifier> DeliveryClient<S, V> {
    pub fn with_verifier(store: S, verifier: V) -> Self {
        Self {
            store,
            verifier,
            policy: VerifierPolicy::default(),
            health_window_secs: DEFAULT_HEALTH_WINDOW_SECS,
        }
    }

    pub fn with_health_window_secs(mut self, secs: u64) -> Self {
        self.health_window_secs = secs;
        self
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn trust_state(&self) -> Result<TrustState> {
        self.store
            .load_trust_state()?
            .ok_or(DeliveryError::NotBootstrapped)
    }

    pub fn slots(&self) -> Result<DeliverySlots> {
        self.store.load_slots()
    }

    /// Two-stage TUF metadata verification:
    /// 1. Verifies `root_chain` and atomically persists any root rotation (or
    ///    authenticated prefix on error) BEFORE evaluating `timestamp` or `targets`.
    /// 2. Verifies `timestamp` + `targets` via `exact-trust` (enforcing monotonic
    ///    sequence, expiry, and `time_floor`).
    /// 3. Refuses releases whose manifest digest was previously demoted.
    pub fn check_update(
        &mut self,
        now: u64,
        root_chain: &[&[u8]],
        timestamp_bytes: Option<&[u8]>,
        targets_bytes: &[u8],
    ) -> Result<UpdateCheck> {
        let current = self.trust_state()?;
        let verified_root =
            match verify_root_chain(&current, Some(now), root_chain, &self.verifier, self.policy) {
                Ok(vr) => {
                    if vr.rotated {
                        self.store.save_trust_state(&vr.next_state)?;
                    }
                    vr
                }
                Err(err) => {
                    if let Some(prefix) = err.rotated_root.as_deref() {
                        self.store.save_trust_state(prefix)?;
                    }
                    return Err(DeliveryError::Trust(err.error));
                }
            };

        let outcome = verify_release(
            &verified_root,
            Some(now),
            timestamp_bytes,
            targets_bytes,
            &self.verifier,
            self.policy,
        )
        .map_err(DeliveryError::Trust)?;

        self.store.save_trust_state(&outcome.next_state)?;

        let manifest_sha256 = hex_bytes(&outcome.targets.manifest_sha256);
        let slots = self.store.load_slots()?;
        if slots.demoted_manifests.contains(&manifest_sha256) {
            return Err(DeliveryError::DemotedRelease {
                manifest_sha256,
                sequence: outcome.targets.sequence,
            });
        }
        if let Some(active) = &slots.active {
            if active.sequence == outcome.targets.sequence
                && active.manifest_sha256 == manifest_sha256
            {
                return Ok(UpdateCheck::UpToDate {
                    sequence: outcome.targets.sequence,
                    root_version: outcome.next_state.root_version,
                });
            }
        }
        Ok(UpdateCheck::Available {
            targets: outcome.targets,
            root_version: outcome.next_state.root_version,
            manifest_sha256,
        })
    }

    /// Verifies manifest bytes and artifact hashes against a TUF-verified
    /// `TargetsMetadata`, then stages the release atomically.
    pub fn stage_update(
        &mut self,
        targets: &TargetsMetadata,
        root_version: u64,
        manifest_bytes: &[u8],
        artifacts: &[(&[u8; 32], &[u8])],
    ) -> Result<ReleaseSlot> {
        let state = self.trust_state()?;
        if targets.domain != state.domain || targets.channel != state.channel {
            return Err(DeliveryError::InvalidDigest(
                "targets domain/channel disagrees with persisted trust state".into(),
            ));
        }
        if manifest_bytes.len() as u64 != targets.manifest_bytes {
            return Err(DeliveryError::InvalidDigest(format!(
                "manifest byte length {} differs from signed manifest_bytes {}",
                manifest_bytes.len(),
                targets.manifest_bytes
            )));
        }
        if sha256_bytes(manifest_bytes) != targets.manifest_sha256 {
            return Err(DeliveryError::InvalidDigest(
                "manifest SHA-256 differs from signed targets metadata".into(),
            ));
        }
        for (expected_sha, data) in artifacts {
            if &sha256_bytes(data) != *expected_sha {
                return Err(DeliveryError::InvalidDigest(format!(
                    "artifact SHA-256 {} differs from expected {}",
                    sha256_hex(data),
                    hex_bytes(expected_sha),
                )));
            }
        }
        let manifest_sha256 = hex_bytes(&targets.manifest_sha256);
        let mut slots = self.store.load_slots()?;
        if slots.demoted_manifests.contains(&manifest_sha256) {
            return Err(DeliveryError::DemotedRelease {
                manifest_sha256,
                sequence: targets.sequence,
            });
        }
        self.store
            .save_staged_manifest(&manifest_sha256, manifest_bytes)?;
        let slot = ReleaseSlot {
            sequence: targets.sequence,
            root_version,
            channel: targets.channel.clone(),
            commit: targets.commit.clone(),
            manifest_sha256,
            manifest_bytes: targets.manifest_bytes,
        };
        slots.staged = Some(slot.clone());
        self.store.save_slots(&slots)?;
        Ok(slot)
    }

    /// Activates the currently staged release, re-checking manifest integrity and
    /// demotion status, promoting the prior active slot to `previous_good`, and
    /// arming the synchronous on-disk crash marker for the 30s health window.
    pub fn activate_staged(&mut self, now: u64, boot_id: u64) -> Result<ActivationOutcome> {
        let mut slots = self.store.load_slots()?;
        let staged = slots.staged.clone().ok_or(DeliveryError::NothingStaged)?;
        if slots.demoted_manifests.contains(&staged.manifest_sha256) {
            return Err(DeliveryError::DemotedRelease {
                manifest_sha256: staged.manifest_sha256,
                sequence: staged.sequence,
            });
        }
        let manifest = self
            .store
            .load_staged_manifest(&staged.manifest_sha256)?
            .ok_or_else(|| {
                DeliveryError::Storage("staged manifest bytes missing before activation".into())
            })?;
        if sha256_hex(&manifest) != staged.manifest_sha256
            || manifest.len() as u64 != staged.manifest_bytes
        {
            return Err(DeliveryError::InvalidDigest(
                "staged manifest corrupted before activation".into(),
            ));
        }

        let marker = CrashMarker {
            manifest_sha256: staged.manifest_sha256.clone(),
            sequence: staged.sequence,
            boot_id,
            activated_at: now,
            first_pixel_at: None,
            consecutive_crashes: 0,
            armed: true,
        };
        // Persist crash marker synchronously BEFORE switching the active slot so
        // an immediate crash during first boot is always observed on next launch.
        self.store.save_crash_marker(Some(&marker))?;

        // Never overwrite `previous_good` with an unconfirmed release; only
        // `confirm_healthy` promotes a release to `previous_good`.
        slots.active = Some(staged.clone());
        slots.staged = None;
        self.store.save_slots(&slots)?;

        Ok(ActivationOutcome {
            active: staged,
            previous_good: slots.previous_good,
            crash_marker: marker,
        })
    }

    /// Inspects the persisted crash marker at process startup. If a previous
    /// boot left the marker armed without a clean/OS/user disarm, counts it as
    /// an unclean crash and demotes + rolls back on the second exit.
    pub fn on_boot(&mut self, boot_id: u64, now: u64) -> Result<HealthDecision> {
        let Some(mut marker) = self.store.load_crash_marker()? else {
            return Ok(HealthDecision::Healthy);
        };
        if !marker.armed {
            // Prior boot exited cleanly or via OS Jetsam / user swipe-kill before
            // the 30s health window completed; re-arm this boot without incrementing
            // `consecutive_crashes`.
            marker.boot_id = boot_id;
            marker.first_pixel_at = None;
            marker.armed = true;
            self.store.save_crash_marker(Some(&marker))?;
            return Ok(HealthDecision::Armed {
                consecutive_crashes: marker.consecutive_crashes,
            });
        }
        if marker.boot_id != boot_id {
            let within_window = marker
                .first_pixel_at
                .is_none_or(|fp| now.saturating_sub(fp) < self.health_window_secs);
            if within_window {
                marker.consecutive_crashes = marker.consecutive_crashes.saturating_add(1);
                if marker.consecutive_crashes >= DEMOTION_CRASH_THRESHOLD {
                    return self.demote_active(
                        "two consecutive unclean exits within post-first-pixel health window",
                    );
                }
                marker.boot_id = boot_id;
                marker.first_pixel_at = None;
                self.store.save_crash_marker(Some(&marker))?;
                return Ok(HealthDecision::Armed {
                    consecutive_crashes: marker.consecutive_crashes,
                });
            }
            self.store.save_crash_marker(None)?;
            return Ok(HealthDecision::Healthy);
        }
        Ok(HealthDecision::Armed {
            consecutive_crashes: marker.consecutive_crashes,
        })
    }

    /// Records the timestamp of the first presented pixel for the active boot,
    /// starting the 30-second stability window.
    pub fn record_first_pixel(&mut self, now: u64) -> Result<()> {
        if let Some(mut marker) = self.store.load_crash_marker()? {
            if marker.armed && marker.first_pixel_at.is_none() {
                marker.first_pixel_at = Some(now);
                self.store.save_crash_marker(Some(&marker))?;
            }
        }
        Ok(())
    }

    /// Records a synchronous process exit or panic/signal hook.
    /// Excludes `ExitReason::OsJetsam` and `ExitReason::UserSwipeKill` from
    /// crash counting per LLP 1193 D1.5.
    pub fn record_exit(&mut self, reason: ExitReason, now: u64) -> Result<HealthDecision> {
        let Some(mut marker) = self.store.load_crash_marker()? else {
            return Ok(HealthDecision::Healthy);
        };
        if !marker.armed {
            return Ok(HealthDecision::Healthy);
        }
        if !reason.counts_as_crash() {
            // Disarm this boot cleanly so OS Jetsam / user swipe-kill / clean exit
            // never registers as an unclean crash on the next boot.
            marker.armed = false;
            self.store.save_crash_marker(Some(&marker))?;
            return Ok(HealthDecision::IgnoredExit { reason });
        }
        let within_window = marker
            .first_pixel_at
            .is_none_or(|fp| now.saturating_sub(fp) < self.health_window_secs);
        if !within_window {
            self.store.save_crash_marker(None)?;
            return Ok(HealthDecision::Healthy);
        }
        marker.consecutive_crashes = marker.consecutive_crashes.saturating_add(1);
        if marker.consecutive_crashes >= DEMOTION_CRASH_THRESHOLD {
            return self.demote_active("two crashes within 30s post-first-pixel health window");
        }
        self.store.save_crash_marker(Some(&marker))?;
        Ok(HealthDecision::Armed {
            consecutive_crashes: marker.consecutive_crashes,
        })
    }

    /// Confirms the active release once the 30-second post-first-pixel window
    /// has elapsed without crashing, clearing the crash marker and promoting
    /// the release to `previous_good`.
    pub fn confirm_healthy(&mut self, now: u64) -> Result<HealthDecision> {
        let Some(marker) = self.store.load_crash_marker()? else {
            return Ok(HealthDecision::Healthy);
        };
        if !marker.armed {
            self.store.save_crash_marker(None)?;
            return Ok(HealthDecision::Healthy);
        }
        let Some(fp) = marker.first_pixel_at else {
            return Ok(HealthDecision::Armed {
                consecutive_crashes: marker.consecutive_crashes,
            });
        };
        if now.saturating_sub(fp) < self.health_window_secs {
            return Ok(HealthDecision::Armed {
                consecutive_crashes: marker.consecutive_crashes,
            });
        }
        self.store.save_crash_marker(None)?;
        let mut slots = self.store.load_slots()?;
        if let Some(active) = slots.active.clone() {
            slots.previous_good = Some(active);
            self.store.save_slots(&slots)?;
        }
        Ok(HealthDecision::Healthy)
    }

    /// Explicit app/runtime health failure API (`deliveryReportUnhealthy`):
    /// immediately demotes the active release, records its manifest digest so
    /// it will not be re-activated, clears the crash marker, and rolls back to
    /// `previous_good` when available.
    pub fn report_unhealthy(&mut self, reason: &str) -> Result<HealthDecision> {
        self.demote_active(reason)
    }

    fn demote_active(&mut self, reason: &str) -> Result<HealthDecision> {
        let mut slots = self.store.load_slots()?;
        let demoted = slots.active.take().ok_or(DeliveryError::NoActiveRelease)?;
        slots
            .demoted_manifests
            .insert(demoted.manifest_sha256.clone());
        let rolled_back_to = slots.previous_good.clone().filter(|slot| {
            slot.manifest_sha256 != demoted.manifest_sha256
                && !slots.demoted_manifests.contains(&slot.manifest_sha256)
        });
        slots.active = rolled_back_to.clone();
        self.store.save_slots(&slots)?;
        self.store.save_crash_marker(None)?;
        Ok(HealthDecision::Demoted {
            demoted,
            rolled_back_to,
            reason: reason.to_owned(),
        })
    }
}

fn hex_bytes(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
