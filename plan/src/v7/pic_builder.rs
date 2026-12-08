//! Zero-relocation Format-7 PIC `ComponentArtifact` builder and canonical linker
//! (`LLP 1228.002` D1).
//!
//! Each compiled `PicDefArtifact` holds strictly 0-based def-local table rows,
//! 0-based def-local bytecode, 0-based def-local `view` entries, and symbolic
//! `ImportSpec`s that are kind-partitioned and canonically sorted by resolved
//! semantic content before assigning 0-based import indices.
//!
//! [`link_pic_plan`] concatenates `[root, def_1, ..., def_k]` straight into a
//! validated [`Plan`] performing **zero bytecode relocation and zero row range
//! rebasing**.

use crate::asm::Asm;
use crate::{
    ActionsRow, ArgsRow, ArmsRow, BindingsRow, ChromeFillsRow, Code, CollectionSetFieldsRow,
    CollectionWritesRow, ComponentEventBindingsRow, ComponentUsesRow, ContextProvidersRow,
    DefImportsRange, DefImportsRow, DeriveKind, DerivesId, DerivesRow, EventParamMapsRow,
    HandlersRow, ImportKind, LooksRow, MutationRefreshesRow, MutationsRow, NodesRow, ParamsRow,
    PicDefsId, PicDefsRow, Plan, PlanError, RegionsRow, ResourcesRow, SduiExportNamesRange,
    SduiExportNamesRow, SduiExportsRow, SlotFillsRow, SlotOutletsRow, SlotsRow, StrId, TimersRow,
    ViewRow, WritesRow,
};
use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// One symbolic external import declared by a PIC `ComponentDef` (`def_id >= 1`),
/// resolved to a global table/pool index during [`link_pic_plan`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PicImport {
    /// Import namespace kind (`ImportKind`).
    pub kind: ImportKind,
    /// Canonical semantic sort key ensuring insertion-order independence.
    pub canonical_key: String,
    /// Resolved global target index in the linked `Plan`.
    pub global_target: u32,
}

/// Explicit SDUI export metadata attached to an exported PIC `ComponentDef`
/// (`LLP 1228.002` D1, replacing `"{name}::"` string conventions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SduiExportSpec {
    /// Exported public component name.
    pub name: String,
    /// Public prop names in positional order matching `def.derives[0..props_end]`.
    pub prop_names: Vec<String>,
    /// Public server/host action names exposed by this exported island.
    pub action_names: Vec<String>,
}

/// One position-independent def slice (`def_id == 0` for `Root`, `def_id >= 1` for PIC defs).
///
/// Every table range, `Code`, and `view` entry inside this struct is strictly
/// 0-based relative to THIS artifact's own vectors.
#[derive(Debug, Clone, Default)]
pub struct PicDefArtifact {
    /// Whether this def is exported for SDUI / external mounting.
    pub exported: bool,
    /// Optional explicit SDUI export metadata (populated in `plan.sdui_exports` when `Some`).
    pub sdui_export: Option<SduiExportSpec>,
    /// Contiguous derive partition boundary: `[0..props_end)` are `DeriveKind::Prop`.
    pub props_end: u32,
    /// Contiguous derive partition boundary: `[props_end..contexts_end)` are `DeriveKind::Context`.
    pub contexts_end: u32,
    /// Contiguous derive partition boundary: `[contexts_end..slot_params_end)` are `DeriveKind::SlotParam`.
    pub slot_params_end: u32,
    /// Contiguous derive partition boundary: `[slot_params_end..ordinary_derives_end)` are `Ordinary | SharingThunk`.
    pub ordinary_derives_end: u32,
    /// Contiguous action partition boundary: `[0..events_end)` are event placeholders.
    pub events_end: u32,
    /// Optional def-local accessibility text derive index.
    pub a11y_text_derive: Option<DerivesId>,
    /// External imports (empty on `Root`; kind-partitioned & canonically sorted on `def_id >= 1`).
    pub imports: Vec<PicImport>,
    /// Def-local bytecode pool (`Code { offset, len }` is 0-based inside this vector).
    pub code: Vec<u8>,
    /// Def-local `slots`.
    pub slots: Vec<SlotsRow>,
    /// Def-local `derives`.
    pub derives: Vec<DerivesRow>,
    /// Def-local `resources`.
    pub resources: Vec<ResourcesRow>,
    /// Def-local `mutations`.
    pub mutations: Vec<MutationsRow>,
    /// Def-local `mutation_refreshes`.
    pub mutation_refreshes: Vec<MutationRefreshesRow>,
    /// Def-local `args`.
    pub args: Vec<ArgsRow>,
    /// Def-local `actions`.
    pub actions: Vec<ActionsRow>,
    /// Def-local `params`.
    pub params: Vec<ParamsRow>,
    /// Def-local `writes`.
    pub writes: Vec<WritesRow>,
    /// Def-local `timers`.
    pub timers: Vec<TimersRow>,
    /// Def-local `regions`.
    pub regions: Vec<RegionsRow>,
    /// Def-local `arms`.
    pub arms: Vec<ArmsRow>,
    /// Def-local `nodes`.
    pub nodes: Vec<NodesRow>,
    /// Def-local pre-order `view` stream (`payload` and `subtree_end` are 0-based).
    pub view: Vec<ViewRow>,
    /// Def-local `bindings`.
    pub bindings: Vec<BindingsRow>,
    /// Def-local `looks`.
    pub looks: Vec<LooksRow>,
    /// Def-local `handlers`.
    pub handlers: Vec<HandlersRow>,
    /// Def-local `component_uses`.
    pub component_uses: Vec<ComponentUsesRow>,
    /// Def-local `collection_set_fields`.
    pub collection_set_fields: Vec<CollectionSetFieldsRow>,
    /// Def-local `collection_writes`.
    pub collection_writes: Vec<CollectionWritesRow>,
    /// Def-local `slot_outlets`.
    pub slot_outlets: Vec<SlotOutletsRow>,
    /// Def-local `slot_fills`.
    pub slot_fills: Vec<SlotFillsRow>,
    /// Def-local `chrome_fills`.
    pub chrome_fills: Vec<ChromeFillsRow>,
    /// Def-local `event_param_maps`.
    pub event_param_maps: Vec<EventParamMapsRow>,
    /// Def-local `component_event_bindings`.
    pub component_event_bindings: Vec<ComponentEventBindingsRow>,
    /// Def-local `context_providers`.
    pub context_providers: Vec<ContextProvidersRow>,
}

impl PicDefArtifact {
    /// Append assembled bytecode to this def's local code pool with deduplication.
    pub fn push_code(&mut self, asm: Asm) -> Code {
        let bytes = asm.finish();
        let offset = self.code.len() as u32;
        let len = bytes.len() as u32;
        self.code.extend_from_slice(&bytes);
        Code { offset, len }
    }

    /// Sort and deduplicate imports by `(kind, canonical_key)` and return the
    /// 0-based kind-relative import index map `(kind, canonical_key) -> u32`.
    pub fn canonicalize_imports(&mut self) -> BTreeMap<(ImportKind, String), u32> {
        self.imports
            .sort_by(|a, b| (a.kind, &a.canonical_key).cmp(&(b.kind, &b.canonical_key)));
        self.imports
            .dedup_by(|a, b| a.kind == b.kind && a.canonical_key == b.canonical_key);
        let mut counts = [0u32; crate::pic::IMPORT_KIND_COUNT];
        let mut out = BTreeMap::new();
        for imp in &self.imports {
            let slot = &mut counts[imp.kind as usize];
            let idx = *slot;
            *slot += 1;
            out.insert((imp.kind, imp.canonical_key.clone()), idx);
        }
        out
    }

    /// Convenience helper ensuring default `DeriveKind::Ordinary` partition boundaries
    /// when all derives are ordinary.
    pub fn set_all_ordinary_derives(&mut self) {
        self.props_end = 0;
        self.contexts_end = 0;
        self.slot_params_end = 0;
        self.ordinary_derives_end = self.derives.len() as u32;
        for d in &mut self.derives {
            d.kind = DeriveKind::Ordinary;
        }
    }
}

/// Concatenate a `base` global-table [`Plan`] (strings, types, fields, stacks,
/// sources, fetches, routes, collections, theme, icons, keyframes) with `root`
/// (`def_id == 0`) and `defs` (`def_id >= 1`) into a validated Format-7 PIC [`Plan`]
/// performing **ZERO bytecode relocation and ZERO row range rebasing**.
pub fn link_pic_plan(
    mut plan: Plan,
    root: PicDefArtifact,
    defs: Vec<PicDefArtifact>,
) -> Result<Plan, PlanError> {
    if defs.is_empty() {
        return Err(PlanError::BadReference {
            table: "pic_defs",
            row: 0,
            field: "count",
        });
    }
    ensure_empty_base_for_pic_link(&plan)?;
    let mut string_index: BTreeMap<String, StrId> = BTreeMap::new();
    for i in 0..plan.strings.len() {
        if let Some(s) = plan.strings.get(i) {
            string_index
                .entry(String::from(s))
                .or_insert(StrId(i as u32));
        }
    }
    let mut code = Vec::new();
    let mut pic_defs = Vec::with_capacity(1 + defs.len());
    let mut def_imports = Vec::new();
    let mut nodes_vec = Vec::new();
    let mut bindings_vec = Vec::new();
    let mut view_vec = Vec::new();

    for (di, art) in core::iter::once(root).chain(defs).enumerate() {
        let imp_start = def_imports.len() as u32;
        if di > 0 {
            for imp in &art.imports {
                def_imports.push(DefImportsRow {
                    kind: imp.kind,
                    target: imp.global_target,
                });
            }
        } else if !art.imports.is_empty() {
            return Err(PlanError::BadReference {
                table: "pic_defs",
                row: 0,
                field: "imports",
            });
        }
        let imp_len = (def_imports.len() as u32) - imp_start;

        // Zero-relocation raw slice concatenation!
        code.extend_from_slice(&art.code);
        plan.slots.extend(art.slots);
        plan.derives.extend(art.derives);
        plan.resources.extend(art.resources);
        plan.mutations.extend(art.mutations);
        plan.mutation_refreshes.extend(art.mutation_refreshes);
        plan.args.extend(art.args);
        plan.actions.extend(art.actions);
        plan.params.extend(art.params);
        plan.writes.extend(art.writes);
        plan.timers.extend(art.timers);
        plan.regions.extend(art.regions);
        plan.arms.extend(art.arms);
        nodes_vec.extend(art.nodes);
        view_vec.extend(art.view);
        bindings_vec.extend(art.bindings);
        plan.looks.extend(art.looks);
        plan.handlers.extend(art.handlers);
        plan.component_uses.extend(art.component_uses);
        plan.collection_set_fields.extend(art.collection_set_fields);
        plan.collection_writes.extend(art.collection_writes);
        plan.slot_outlets.extend(art.slot_outlets);
        plan.slot_fills.extend(art.slot_fills);
        plan.chrome_fills.extend(art.chrome_fills);
        plan.event_param_maps.extend(art.event_param_maps);
        plan.component_event_bindings
            .extend(art.component_event_bindings);
        plan.context_providers.extend(art.context_providers);

        let is_exported = art.exported || art.sdui_export.is_some();
        if let Some(spec) = art.sdui_export {
            if di == 0 {
                return Err(PlanError::BadReference {
                    table: "sdui_exports",
                    row: 0,
                    field: "def",
                });
            }
            let name_id = intern_str(&mut plan.strings, &mut string_index, &spec.name);
            let prop_start = plan.sdui_export_names.len() as u32;
            for pn in &spec.prop_names {
                let id = intern_str(&mut plan.strings, &mut string_index, pn);
                plan.sdui_export_names.push(SduiExportNamesRow { name: id });
            }
            let prop_len = (plan.sdui_export_names.len() as u32) - prop_start;
            let action_start = plan.sdui_export_names.len() as u32;
            for an in &spec.action_names {
                let id = intern_str(&mut plan.strings, &mut string_index, an);
                plan.sdui_export_names.push(SduiExportNamesRow { name: id });
            }
            let action_len = (plan.sdui_export_names.len() as u32) - action_start;
            plan.sdui_exports.push(SduiExportsRow {
                def: PicDefsId(di as u32),
                name: name_id,
                prop_names: SduiExportNamesRange {
                    start: prop_start,
                    len: prop_len,
                },
                action_names: SduiExportNamesRange {
                    start: action_start,
                    len: action_len,
                },
            });
        }

        pic_defs.push(PicDefsRow {
            exported: is_exported,
            imports: DefImportsRange {
                start: imp_start,
                len: imp_len,
            },
            props_end: art.props_end,
            contexts_end: art.contexts_end,
            slot_params_end: art.slot_params_end,
            ordinary_derives_end: art.ordinary_derives_end,
            events_end: art.events_end,
            a11y_text_derive: art.a11y_text_derive,
            code_end: code.len() as u32,
            slots_end: plan.slots.len() as u32,
            derives_end: plan.derives.len() as u32,
            resources_end: plan.resources.len() as u32,
            mutations_end: plan.mutations.len() as u32,
            mutation_refreshes_end: plan.mutation_refreshes.len() as u32,
            args_end: plan.args.len() as u32,
            actions_end: plan.actions.len() as u32,
            params_end: plan.params.len() as u32,
            writes_end: plan.writes.len() as u32,
            timers_end: plan.timers.len() as u32,
            regions_end: plan.regions.len() as u32,
            arms_end: plan.arms.len() as u32,
            nodes_end: nodes_vec.len() as u32,
            view_end: view_vec.len() as u32,
            bindings_end: bindings_vec.len() as u32,
            looks_end: plan.looks.len() as u32,
            handlers_end: plan.handlers.len() as u32,
            component_uses_end: plan.component_uses.len() as u32,
            collection_set_fields_end: plan.collection_set_fields.len() as u32,
            collection_writes_end: plan.collection_writes.len() as u32,
            slot_outlets_end: plan.slot_outlets.len() as u32,
            slot_fills_end: plan.slot_fills.len() as u32,
            chrome_fills_end: plan.chrome_fills.len() as u32,
            event_param_maps_end: plan.event_param_maps.len() as u32,
            component_event_bindings_end: plan.component_event_bindings.len() as u32,
            context_providers_end: plan.context_providers.len() as u32,
        });
    }

    plan.code = Cow::Owned(code);
    plan.nodes = crate::Rows::from(nodes_vec);
    plan.bindings = crate::Rows::from(bindings_vec);
    plan.view = crate::Rows::from(view_vec);
    plan.def_imports = def_imports;
    plan.pic_defs = pic_defs;
    plan.validate()?;
    Ok(plan)
}

fn ensure_empty_base_for_pic_link(plan: &Plan) -> Result<(), PlanError> {
    let check = |non_empty: bool, table: &'static str| -> Result<(), PlanError> {
        if non_empty {
            return Err(PlanError::BadReference {
                table,
                row: 0,
                field: "non_empty_base",
            });
        }
        Ok(())
    };
    check(!plan.code.is_empty(), "code")?;
    check(!plan.pic_defs.is_empty(), "pic_defs")?;
    check(!plan.def_imports.is_empty(), "def_imports")?;
    check(!plan.component_defs.is_empty(), "component_defs")?;
    check(!plan.slots.is_empty(), "slots")?;
    check(!plan.derives.is_empty(), "derives")?;
    check(!plan.resources.is_empty(), "resources")?;
    check(!plan.mutations.is_empty(), "mutations")?;
    check(!plan.mutation_refreshes.is_empty(), "mutation_refreshes")?;
    check(!plan.args.is_empty(), "args")?;
    check(!plan.actions.is_empty(), "actions")?;
    check(!plan.params.is_empty(), "params")?;
    check(!plan.writes.is_empty(), "writes")?;
    check(!plan.timers.is_empty(), "timers")?;
    check(!plan.regions.is_empty(), "regions")?;
    check(!plan.arms.is_empty(), "arms")?;
    check(!plan.nodes.is_empty(), "nodes")?;
    check(!plan.view.is_empty(), "view")?;
    check(!plan.bindings.is_empty(), "bindings")?;
    check(!plan.looks.is_empty(), "looks")?;
    check(!plan.handlers.is_empty(), "handlers")?;
    check(!plan.component_uses.is_empty(), "component_uses")?;
    check(
        !plan.collection_set_fields.is_empty(),
        "collection_set_fields",
    )?;
    check(!plan.collection_writes.is_empty(), "collection_writes")?;
    check(!plan.slot_outlets.is_empty(), "slot_outlets")?;
    check(!plan.slot_fills.is_empty(), "slot_fills")?;
    check(!plan.chrome_fills.is_empty(), "chrome_fills")?;
    check(!plan.event_param_maps.is_empty(), "event_param_maps")?;
    check(
        !plan.component_event_bindings.is_empty(),
        "component_event_bindings",
    )?;
    check(!plan.context_providers.is_empty(), "context_providers")?;
    Ok(())
}

fn intern_str(
    pool: &mut crate::pool::Strings,
    index: &mut BTreeMap<String, StrId>,
    value: &str,
) -> StrId {
    if let Some(&id) = index.get(value) {
        return id;
    }
    let id = StrId(pool.len() as u32);
    pool.push(value);
    index.insert(String::from(value), id);
    id
}
