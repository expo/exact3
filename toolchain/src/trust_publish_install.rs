//! Transactional durable installation and forward-recovery logic for
//! `PreparedOriginTrust` (LLP 1193 S2, LLP 1247.003).
use crate::release::sync_after_replace;
use crate::trust_publish::{TARGETS_FILE, TIMESTAMP_FILE, TRUST_SUBDIR};
use crate::trust_publish_origin::{
    active_marker_name, cleanup_stale_stage_files, create_stage_file, install_immutable_stage_with,
    open_trust_subdir, prev_targets_name, sync_existing_file_and_dir_with, ts_targets_name,
    write_atomic_witness_with, PreparedOriginTrust,
};
use crate::{io, refuse, Refusal, Result};
use rustix::{
    fs::{renameat, unlinkat, AtFlags},
    io::Errno,
};
use std::fs::File;

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallOp {
    StageAll,
    RootLink,
    RootSync,
    WitnessWrite,
    WitnessSync,
    StageRename,
    StageSync,
    TimestampUnlink,
    OriginDirSync,
    CleanupStale,
}

impl PreparedOriginTrust {
    /// Root exposure or checkpoint advancement is irreversible: clients may
    /// already have fetched the new root or the checkpoint has committed to the
    /// candidate floor. Never retract the root or roll back metadata; instead,
    /// disarm `Drop` on fsynced staged files so publication recovers forward on
    /// retry.
    fn preserve_for_forward_recovery(
        &mut self,
        cause: Refusal,
        failed_targets: Option<String>,
        failed_timestamp: Option<String>,
        root_exposed: bool,
    ) -> Refusal {
        let mut preserved = Vec::new();
        for name in [
            failed_targets,
            self.targets_stage.take(),
            failed_timestamp,
            self.timestamp_stage.take(),
        ]
        .into_iter()
        .flatten()
        {
            preserved.push(name);
        }
        let anchor = if root_exposed {
            format!("root.{}.txt is exposed and irreversible", self.root_version)
        } else {
            format!(
                "trust checkpoint {} is committed and irreversible",
                active_marker_name(self.root_version)
            )
        };
        let detail = if preserved.is_empty() {
            format!(
                "{anchor}; retry publication or run --repair-head ... --trust-bridge with root v{} to complete forward recovery",
                self.root_version
            )
        } else {
            format!(
                "{anchor}; preserved staged metadata [{}] for forward recovery (retry publication or run --repair-head ... --trust-bridge with root v{} to complete)",
                preserved.join(", "),
                self.root_version
            )
        };
        refuse("toolchain.io", format!("{}; {detail}", cause.reason))
    }

    pub fn install(self, origin_fd: &File) -> Result<()> {
        self.install_inner(origin_fd, sync_after_replace)
    }

    #[cfg(test)]
    pub(crate) fn install_with_sync_hook(
        self,
        origin_fd: &File,
        sync_fn: impl FnMut(&File, &str) -> Result<()>,
    ) -> Result<()> {
        self.install_inner(origin_fd, sync_fn)
    }

    #[cfg(test)]
    pub(crate) fn install_with_observer(
        self,
        origin_fd: &File,
        on_op: impl FnMut(InstallOp, &str) -> Result<()>,
    ) -> Result<()> {
        self.install_observed(origin_fd, sync_after_replace, on_op)
    }

    fn install_inner(
        self,
        origin_fd: &File,
        sync_fn: impl FnMut(&File, &str) -> Result<()>,
    ) -> Result<()> {
        #[cfg(test)]
        {
            self.install_observed(origin_fd, sync_fn, |_, _| Ok(()))
        }
        #[cfg(not(test))]
        {
            self.install_linear(origin_fd, sync_fn)
        }
    }

    fn stage_files(&mut self, origin_fd: &File) -> Result<()> {
        if self.trust_fd.is_none() {
            let fd = open_trust_subdir(origin_fd)?;
            fd.lock().map_err(io)?;
            self.trust_fd = Some(fd);
        }
        let trust_fd = self.trust_fd.as_ref().expect("trust_fd opened above");
        if !self.root_exists {
            self.root_stage = Some(create_stage_file(trust_fd, &self.root_bytes)?);
        }
        self.targets_stage = Some(create_stage_file(trust_fd, &self.targets_bytes)?);
        if let Some(ts) = self.timestamp_bytes.as_deref() {
            self.timestamp_stage = Some(create_stage_file(trust_fd, ts)?);
        }
        trust_fd.sync_all().map_err(io)?;
        origin_fd.sync_all().map_err(io)?;
        Ok(())
    }

    fn rename_stage_and_sync(
        &mut self,
        dest: &str,
        is_timestamp: bool,
        root_exposed: bool,
        sync_fn: &mut impl FnMut(&File, &str) -> Result<()>,
        #[cfg(test)] on_op: &mut impl FnMut(InstallOp, &str) -> Result<()>,
    ) -> Result<()> {
        let stage = if is_timestamp {
            self.timestamp_stage.take()
        } else {
            self.targets_stage.take()
        };
        let Some(stage) = stage else {
            return Ok(());
        };
        let trust_fd = self.trust_fd.as_ref().unwrap();
        if let Err(e) = renameat(trust_fd, stage.as_str(), trust_fd, dest) {
            let (t, ts) = if is_timestamp {
                (None, Some(stage))
            } else {
                (Some(stage), None)
            };
            return Err(self.preserve_for_forward_recovery(io(e), t, ts, root_exposed));
        }
        #[cfg(test)]
        if let Err(err) = on_op(InstallOp::StageRename, dest) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        if let Err(err) = sync_fn(self.trust_fd.as_ref().unwrap(), dest) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        #[cfg(test)]
        if let Err(err) = on_op(InstallOp::StageSync, dest) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        Ok(())
    }

    fn finish_install(
        &mut self,
        origin_fd: &File,
        root_exposed: bool,
        sync_fn: &mut impl FnMut(&File, &str) -> Result<()>,
        #[cfg(test)] on_op: &mut impl FnMut(InstallOp, &str) -> Result<()>,
    ) -> Result<()> {
        if let Err(err) = sync_fn(origin_fd, TRUST_SUBDIR) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        #[cfg(test)]
        if let Err(err) = on_op(InstallOp::OriginDirSync, TRUST_SUBDIR) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        if let Err(err) =
            cleanup_stale_stage_files(self.trust_fd.as_ref().unwrap(), self.root_version)
        {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        #[cfg(test)]
        if let Err(err) = on_op(InstallOp::CleanupStale, TRUST_SUBDIR) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }
        Ok(())
    }

    #[cfg(not(test))]
    fn install_linear(
        mut self,
        origin_fd: &File,
        mut sync_fn: impl FnMut(&File, &str) -> Result<()>,
    ) -> Result<()> {
        self.stage_files(origin_fd)?;
        let marker = active_marker_name(self.root_version);

        // Fresh v1 origin (`root.1.txt` not yet exposed): persist `.trust-active.1.txt`,
        // `targets.txt`, and optional `timestamp.txt` BEFORE linking `root.1.txt` so
        // `root.1.txt` can never exist on disk without its signed checkpoint and metadata.
        if self.root_version == 1 && self.root_stage.is_some() {
            let mut checkpoint_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &marker,
                &self.checkpoint_bytes,
                &mut checkpoint_replaced,
                &mut sync_fn,
            ) {
                return Err(if checkpoint_replaced {
                    self.preserve_for_forward_recovery(err, None, None, false)
                } else {
                    err
                });
            }
            self.rename_stage_and_sync(TARGETS_FILE, false, false, &mut sync_fn)?;
            self.rename_stage_and_sync(TIMESTAMP_FILE, true, false, &mut sync_fn)?;
            let mut root_exposed = false;
            if let Some(stage) = self.root_stage.take() {
                if let Err(err) = install_immutable_stage_with(
                    self.trust_fd.as_ref().unwrap(),
                    &stage,
                    self.root_version,
                    &self.root_bytes,
                    &mut root_exposed,
                    &mut sync_fn,
                ) {
                    return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
                }
            }
            return self.finish_install(origin_fd, root_exposed, &mut sync_fn);
        }

        let mut root_exposed = self.root_exists;
        if let Some(stage) = self.root_stage.take() {
            if let Err(err) = install_immutable_stage_with(
                self.trust_fd.as_ref().unwrap(),
                &stage,
                self.root_version,
                &self.root_bytes,
                &mut root_exposed,
                &mut sync_fn,
            ) {
                return Err(if root_exposed {
                    self.preserve_for_forward_recovery(err, None, None, true)
                } else {
                    err
                });
            }
        } else {
            let root_name = format!("root.{}.txt", self.root_version);
            sync_existing_file_and_dir_with(
                self.trust_fd.as_ref().unwrap(),
                &root_name,
                &mut sync_fn,
            )?;
        }

        // By here `root.<v>.txt` is unconditionally linked and durable on disk
        // (either pre-existing or newly exposed above), so any later failure
        // preserves staged recovery artifacts for forward repair.
        if let Some(snap_bytes) = self.ts_targets_to_write.take() {
            let tt = ts_targets_name(self.root_version);
            let mut ts_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &tt,
                &snap_bytes,
                &mut ts_replaced,
                &mut sync_fn,
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        if let Some(prev_bytes) = self.prev_targets_to_write.take() {
            let pt = prev_targets_name(self.root_version);
            let mut prev_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &pt,
                &prev_bytes,
                &mut prev_replaced,
                &mut sync_fn,
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        let mut checkpoint_replaced = false;
        if let Err(err) = write_atomic_witness_with(
            self.trust_fd.as_ref().unwrap(),
            &marker,
            &self.checkpoint_bytes,
            &mut checkpoint_replaced,
            &mut sync_fn,
        ) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }

        self.rename_stage_and_sync(TARGETS_FILE, false, root_exposed, &mut sync_fn)?;
        if self.timestamp_stage.is_some() {
            self.rename_stage_and_sync(TIMESTAMP_FILE, true, root_exposed, &mut sync_fn)?;
        } else if self.had_prev_timestamp {
            match unlinkat(
                self.trust_fd.as_ref().unwrap(),
                TIMESTAMP_FILE,
                AtFlags::empty(),
            ) {
                Ok(()) | Err(Errno::NOENT) => {
                    if let Err(err) = self.trust_fd.as_ref().unwrap().sync_all().map_err(io) {
                        return Err(self.preserve_for_forward_recovery(
                            err,
                            None,
                            None,
                            root_exposed,
                        ));
                    }
                }
                Err(e) => {
                    return Err(self.preserve_for_forward_recovery(
                        io(e),
                        None,
                        None,
                        root_exposed,
                    ));
                }
            }
        }
        self.finish_install(origin_fd, root_exposed, &mut sync_fn)
    }

    #[cfg(test)]
    fn install_observed(
        mut self,
        origin_fd: &File,
        mut sync_fn: impl FnMut(&File, &str) -> Result<()>,
        mut on_op: impl FnMut(InstallOp, &str) -> Result<()>,
    ) -> Result<()> {
        self.stage_files(origin_fd)?;
        on_op(InstallOp::StageAll, TRUST_SUBDIR)?;
        let marker = active_marker_name(self.root_version);

        if self.root_version == 1 && self.root_stage.is_some() {
            let mut checkpoint_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &marker,
                &self.checkpoint_bytes,
                &mut checkpoint_replaced,
                &mut |dir, obj| {
                    on_op(InstallOp::WitnessWrite, obj)?;
                    sync_fn(dir, obj)?;
                    on_op(InstallOp::WitnessSync, obj)
                },
            ) {
                return Err(if checkpoint_replaced {
                    self.preserve_for_forward_recovery(err, None, None, false)
                } else {
                    err
                });
            }
            self.rename_stage_and_sync(TARGETS_FILE, false, false, &mut sync_fn, &mut on_op)?;
            self.rename_stage_and_sync(TIMESTAMP_FILE, true, false, &mut sync_fn, &mut on_op)?;
            let mut root_exposed = false;
            if let Some(stage) = self.root_stage.take() {
                if let Err(err) = install_immutable_stage_with(
                    self.trust_fd.as_ref().unwrap(),
                    &stage,
                    self.root_version,
                    &self.root_bytes,
                    &mut root_exposed,
                    &mut |dir, obj| {
                        on_op(InstallOp::RootLink, obj)?;
                        sync_fn(dir, obj)?;
                        on_op(InstallOp::RootSync, obj)
                    },
                ) {
                    return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
                }
            }
            return self.finish_install(origin_fd, root_exposed, &mut sync_fn, &mut on_op);
        }

        let mut root_exposed = self.root_exists;
        if let Some(stage) = self.root_stage.take() {
            if let Err(err) = install_immutable_stage_with(
                self.trust_fd.as_ref().unwrap(),
                &stage,
                self.root_version,
                &self.root_bytes,
                &mut root_exposed,
                &mut |dir, obj| {
                    on_op(InstallOp::RootLink, obj)?;
                    sync_fn(dir, obj)?;
                    on_op(InstallOp::RootSync, obj)
                },
            ) {
                return Err(if root_exposed {
                    self.preserve_for_forward_recovery(err, None, None, true)
                } else {
                    err
                });
            }
        } else {
            let root_name = format!("root.{}.txt", self.root_version);
            sync_existing_file_and_dir_with(
                self.trust_fd.as_ref().unwrap(),
                &root_name,
                &mut |dir, obj| {
                    sync_fn(dir, obj)?;
                    on_op(InstallOp::RootSync, obj)
                },
            )?;
        }

        if let Some(snap_bytes) = self.ts_targets_to_write.take() {
            let tt = ts_targets_name(self.root_version);
            let mut ts_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &tt,
                &snap_bytes,
                &mut ts_replaced,
                &mut |dir, obj| {
                    on_op(InstallOp::WitnessWrite, obj)?;
                    sync_fn(dir, obj)?;
                    on_op(InstallOp::WitnessSync, obj)
                },
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        if let Some(prev_bytes) = self.prev_targets_to_write.take() {
            let pt = prev_targets_name(self.root_version);
            let mut prev_replaced = false;
            if let Err(err) = write_atomic_witness_with(
                self.trust_fd.as_ref().unwrap(),
                &pt,
                &prev_bytes,
                &mut prev_replaced,
                &mut |dir, obj| {
                    on_op(InstallOp::WitnessWrite, obj)?;
                    sync_fn(dir, obj)?;
                    on_op(InstallOp::WitnessSync, obj)
                },
            ) {
                return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
            }
        }
        let mut checkpoint_replaced = false;
        if let Err(err) = write_atomic_witness_with(
            self.trust_fd.as_ref().unwrap(),
            &marker,
            &self.checkpoint_bytes,
            &mut checkpoint_replaced,
            &mut |dir, obj| {
                on_op(InstallOp::WitnessWrite, obj)?;
                sync_fn(dir, obj)?;
                on_op(InstallOp::WitnessSync, obj)
            },
        ) {
            return Err(self.preserve_for_forward_recovery(err, None, None, root_exposed));
        }

        self.rename_stage_and_sync(TARGETS_FILE, false, root_exposed, &mut sync_fn, &mut on_op)?;
        if self.timestamp_stage.is_some() {
            self.rename_stage_and_sync(
                TIMESTAMP_FILE,
                true,
                root_exposed,
                &mut sync_fn,
                &mut on_op,
            )?;
        } else if self.had_prev_timestamp {
            match unlinkat(
                self.trust_fd.as_ref().unwrap(),
                TIMESTAMP_FILE,
                AtFlags::empty(),
            ) {
                Ok(()) | Err(Errno::NOENT) => {
                    if let Err(err) = on_op(InstallOp::TimestampUnlink, TIMESTAMP_FILE) {
                        return Err(self.preserve_for_forward_recovery(
                            err,
                            None,
                            None,
                            root_exposed,
                        ));
                    }
                    if let Err(err) = self.trust_fd.as_ref().unwrap().sync_all().map_err(io) {
                        return Err(self.preserve_for_forward_recovery(
                            err,
                            None,
                            None,
                            root_exposed,
                        ));
                    }
                }
                Err(e) => {
                    return Err(self.preserve_for_forward_recovery(
                        io(e),
                        None,
                        None,
                        root_exposed,
                    ));
                }
            }
        }
        self.finish_install(origin_fd, root_exposed, &mut sync_fn, &mut on_op)
    }
}

impl Drop for PreparedOriginTrust {
    fn drop(&mut self) {
        let Some(trust_fd) = self.trust_fd.as_ref() else {
            return;
        };
        for stage in [
            self.root_stage.take(),
            self.targets_stage.take(),
            self.timestamp_stage.take(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = unlinkat(trust_fd, stage.as_str(), AtFlags::empty());
        }
    }
}
