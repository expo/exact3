//! Incremental `CompilerSession` with SHA-256 `InputLedger` and per-def PIC
//! `PicDefArtifact` caching (`LLP 1226.000` D2.3, `LLP 1228.002` D3, `LLP 1228.003` D2).
//!
//! Editing one component's private body while holding its `ModuleInterface` hash fixed
//! re-lowers ONLY that single def (`relowered_defs == 1`, zero calls to `emit_cached_pic_def`
//! on untouched defs) and links a Format-7 `Plan` byte-for-byte identical to a fresh clean build!

use crate::cst::{parse_module, SlateDiag, SlateModule};
use crate::def_ir::{lower_hir_to_def_ir, DefIrComponent};
use crate::emit::{
    base_plan_skeleton, emit_cached_pic_def, emit_format7_plan, replay_cached_pic_def,
    EmittedPicDef,
};
use crate::hir::check_modules;
use contract_hir_api::{DesignInput, InputLedger, ModuleId};
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact};
use exact_plan::{Plan, StrId, TypesId};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Statistics from one [`CompilerSession::compile_in_memory`] pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildStats {
    pub total_defs: usize,
    pub relowered_defs: usize,
    pub cache_hits: usize,
    pub promoted_fragments: usize,
}

#[derive(Clone, Debug)]
struct CachedDefEntry {
    def_id: u32,
    body_digest: [u8; 32],
    imported_ifaces_digest: [u8; 32],
    design_digest: [u8; 32],
    def_names_digest: [u8; 32],
    emitted: EmittedPicDef,
}

/// Session-owned incremental Contract Slate compiler (`P12`: zero `thread_local!`!).
#[derive(Clone, Debug, Default)]
pub struct CompilerSession {
    pub design: DesignInput,
    pub ledger: InputLedger,
    def_cache: BTreeMap<String, CachedDefEntry>,
}

impl CompilerSession {
    pub fn new(design: DesignInput) -> Self {
        Self {
            design,
            ledger: InputLedger::new(),
            def_cache: BTreeMap::new(),
        }
    }

    /// Compile an in-memory multi-module Slate workspace into a Format-7 [`Plan`],
    /// updating `self.ledger` and reusing cached PIC `PicDefArtifact`s whenever a def's
    /// body, imported interfaces, and `DesignInput` digest are unchanged.
    pub fn compile_in_memory(
        &mut self,
        sources: &BTreeMap<String, String>,
        entry_path: &str,
    ) -> Result<(Plan, BuildStats), Vec<SlateDiag>> {
        self.ledger = InputLedger::new();
        let mut parsed = BTreeMap::<String, SlateModule>::new();
        for (idx, (path, src)) in sources.iter().enumerate() {
            self.ledger.record_bytes(path, src.as_bytes());
            let m = parse_module(ModuleId(idx as u32), src, None)?;
            parsed.insert(path.clone(), m);
        }

        let hir = check_modules(&parsed, entry_path, &self.design)?;
        let ir = lower_hir_to_def_ir(&hir, &self.design)?;

        // Single-component apps use the zero-overhead root-only Format-7 path.
        if ir.components.len() == 1 {
            let plan = emit_format7_plan(&ir)?;
            return Ok((
                plan,
                BuildStats {
                    total_defs: 1,
                    relowered_defs: 1,
                    cache_hits: 0,
                    promoted_fragments: ir.promoted_fragments,
                },
            ));
        }

        // Multi-component PIC path: true per-def incremental cache!
        let design_digest = self.design.digest();
        let mut ifaces_h = Sha256::new();
        for iface in hir.interfaces.values() {
            ifaces_h.update(iface.interface_hash());
        }
        let imported_ifaces_digest: [u8; 32] = ifaces_h.finalize().into();

        let def_index_by_name: BTreeMap<String, u32> = ir
            .components
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.clone(), i as u32))
            .collect();
        let def_names_digest = {
            let mut h = Sha256::new();
            for (i, c) in ir.components.iter().enumerate() {
                h.update((i as u32).to_le_bytes());
                h.update(c.name.as_bytes());
                h.update([0]);
            }
            let d: [u8; 32] = h.finalize().into();
            d
        };

        let mut clean_plan = base_plan_skeleton();
        let mut str_map = BTreeMap::<String, StrId>::new();
        let mut ty_map = BTreeMap::<contract_hir_api::Ty, TypesId>::new();

        let mut relowered_defs = 0usize;
        let mut cache_hits = 0usize;
        let mut new_cache = BTreeMap::new();
        let mut artifacts = Vec::with_capacity(ir.components.len());

        for (i, comp) in ir.components.iter().enumerate() {
            let def_id = i as u32;
            let body_digest = def_body_digest(comp);
            let cached = self.def_cache.get(&comp.name).filter(|entry| {
                entry.def_id == def_id
                    && entry.body_digest == body_digest
                    && entry.imported_ifaces_digest == imported_ifaces_digest
                    && entry.design_digest == design_digest
                    && (def_id > 0 || entry.def_names_digest == def_names_digest)
            });

            let (art, cache_emitted) = if let Some(hit) = cached {
                // True cache hit: replay global pool intern events and refresh only
                // `imports[*].global_target` in O(|imports|) — ZERO re-lowering!
                cache_hits += 1;
                let reused = replay_cached_pic_def(
                    &hit.emitted,
                    &def_index_by_name,
                    &mut clean_plan,
                    &mut str_map,
                    &mut ty_map,
                );
                (reused, hit.emitted.clone())
            } else {
                relowered_defs += 1;
                let emitted = emit_cached_pic_def(
                    comp,
                    def_id,
                    &def_index_by_name,
                    &mut clean_plan,
                    &mut str_map,
                    &mut ty_map,
                )?;
                let art = emitted.artifact.clone();
                (art, emitted)
            };

            new_cache.insert(
                comp.name.clone(),
                CachedDefEntry {
                    def_id,
                    body_digest,
                    imported_ifaces_digest,
                    design_digest,
                    def_names_digest,
                    emitted: cache_emitted,
                },
            );
            artifacts.push(art);
        }
        self.def_cache = new_cache;

        let mut iter = artifacts.into_iter();
        let root = iter.next().unwrap();
        let defs: Vec<PicDefArtifact> = iter.collect();
        let plan = link_pic_plan(clean_plan, root, defs).map_err(|e| {
            vec![SlateDiag::new(
                "E002",
                format!("incremental PIC link failed: {e:?}"),
                contract_hir_api::Span::default(),
            )]
        })?;

        Ok((
            plan,
            BuildStats {
                total_defs: ir.components.len(),
                relowered_defs,
                cache_hits,
                promoted_fragments: ir.promoted_fragments,
            },
        ))
    }
}

fn def_body_digest(comp: &DefIrComponent) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"EXACT_SLATE_DEF_BODY_V1");
    h.update(format!("{comp:?}").as_bytes());
    h.finalize().into()
}
