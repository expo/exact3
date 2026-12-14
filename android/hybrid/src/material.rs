//! Android hybrid translucent material fallback helper (`LLP 1053.000`, `LLP 1069.011`).

#[cfg(exact_native)]
use exact_scene::Material;
#[cfg(all(exact_native, exact_scene_admission))]
use exact_scene::{ColourScope, Revision, ScopeAccent, ScopeScheme, Snapshot, Table};
#[cfg(all(exact_native, exact_scene_admission))]
use std::collections::{BTreeSet, HashMap};

/// Cached non-inherit `Table::ColourScope` state per node: `(scheme, accent, light, dark)`.
#[cfg(all(exact_native, exact_scene_admission))]
pub(crate) type ScopeKey = (u32, u32, u32, u32);

/// Nodes invalidated by `Table::ColourScope` updates across one revision.
#[cfg(all(exact_native, exact_scene_admission))]
pub(crate) struct ScopeInvalidations {
    pub scheme: Vec<u32>,
    #[cfg(exact_dynamic_colours)]
    pub accent: Vec<u32>,
}

/// Snapshot one node's non-inherit `ColourScope` entry during a whole-delta walk.
#[cfg(all(exact_native, exact_scene_admission))]
pub(crate) fn record_whole_scope(
    snapshot: &Snapshot,
    id: u32,
    sent_scopes: &mut HashMap<u32, ScopeKey>,
) {
    if let Some((scope, _)) = snapshot.row::<ColourScope>(id) {
        let is_inherit = scope.scheme == ScopeScheme::Inherit as u32
            && scope.accent == ScopeAccent::Inherit as u32;
        if !is_inherit {
            sent_scopes.insert(id, (scope.scheme, scope.accent, scope.light, scope.dark));
        }
    }
}

/// Resolve a node's effective colour scheme (`true` = dark, `false` = light) from the nearest
/// enclosing `Table::ColourScope` row, falling back to `host_dark` when no ancestor overrides it.
pub(crate) fn effective_dark(
    snap: &exact_scene::Snapshot,
    node: u32,
    host_dark: bool,
    seed_ignore: bool,
) -> bool {
    #[cfg(all(exact_native, exact_scene_admission))]
    {
        if seed_ignore {
            return host_dark;
        }
        let mut cur = Some(node);
        for _ in 0..crate::MAX_SCENE_DEPTH {
            let Some(id) = cur else {
                break;
            };
            if let Some((scope, _)) = snap.row::<ColourScope>(id) {
                if scope.scheme == ScopeScheme::Dark as u32 {
                    return true;
                }
                if scope.scheme == ScopeScheme::Light as u32 {
                    return false;
                }
            }
            cur = snap.parent(id);
        }
        host_dark
    }
    #[cfg(not(all(exact_native, exact_scene_admission)))]
    {
        let _ = (snap, node, seed_ignore);
        host_dark
    }
}

/// Collect descendants whose effective colour scheme or `accent-color` changed across `rev` or
/// due to reparenting existing same-generation subtrees (`reparented_roots`), updating
/// `sent_scopes` once. Stops at unchanged nested overrides (`P1`).
#[cfg(all(exact_native, exact_scene_admission))]
pub(crate) fn collect_scope_invalidations(
    snapshot: &Snapshot,
    rev: &Revision,
    reparented_roots: &[u32],
    sent_scopes: &mut HashMap<u32, ScopeKey>,
) -> ScopeInvalidations {
    let inherit_key: ScopeKey = (
        ScopeScheme::Inherit as u32,
        ScopeAccent::Inherit as u32,
        0,
        0,
    );
    let mut scheme_roots: Vec<u32> = Vec::new();
    #[cfg(exact_dynamic_colours)]
    let mut accent_roots: Vec<u32> = Vec::new();
    for &id in reparented_roots {
        let scope = snapshot.row::<ColourScope>(id).map(|(s, _)| s);
        if scope.is_none_or(|s| s.scheme == ScopeScheme::Inherit as u32) {
            scheme_roots.push(id);
        }
        #[cfg(exact_dynamic_colours)]
        if scope.is_none_or(|s| s.accent == ScopeAccent::Inherit as u32) {
            accent_roots.push(id);
        }
    }
    for r in &rev.removals {
        if r.table == Table::ColourScope as u32 {
            let id = r.key as u32;
            if let Some(prev) = sent_scopes.remove(&id) {
                if prev.0 != ScopeScheme::Inherit as u32 {
                    scheme_roots.push(id);
                }
                #[cfg(exact_dynamic_colours)]
                if prev.1 != ScopeAccent::Inherit as u32 {
                    accent_roots.push(id);
                }
            }
        } else if r.table == Table::Node as u32 {
            // In-place replacement wipes side rows silently (`scene/src/sides.rs`); clear stale
            // `sent_scopes` and re-encode descendants when the replacement carries no `ColourScope`.
            let id = r.key as u32;
            if snapshot.row::<ColourScope>(id).is_none() {
                if let Some(prev) = sent_scopes.remove(&id) {
                    if snapshot.item(id).is_some() {
                        if prev.0 != ScopeScheme::Inherit as u32 {
                            scheme_roots.push(id);
                        }
                        #[cfg(exact_dynamic_colours)]
                        if prev.1 != ScopeAccent::Inherit as u32 {
                            accent_roots.push(id);
                        }
                    }
                }
            }
        }
    }
    for row in &rev.scopes {
        let next: ScopeKey = (row.scheme, row.accent, row.light, row.dark);
        let prev = sent_scopes.get(&row.node).copied().unwrap_or(inherit_key);
        if next.0 == ScopeScheme::Inherit as u32 && next.1 == ScopeAccent::Inherit as u32 {
            sent_scopes.remove(&row.node);
        } else {
            sent_scopes.insert(row.node, next);
        }
        if next.0 != prev.0 {
            scheme_roots.push(row.node);
        }
        #[cfg(exact_dynamic_colours)]
        if (next.1, next.2, next.3) != (prev.1, prev.2, prev.3) {
            accent_roots.push(row.node);
        }
    }
    let walk = |roots: Vec<u32>,
                stops_at: fn(&ColourScope) -> bool,
                include: fn(&Snapshot, u32) -> bool|
     -> Vec<u32> {
        if roots.is_empty() {
            return Vec::new();
        }
        let root_set: BTreeSet<u32> = roots.iter().copied().collect();
        let mut visited: BTreeSet<u32> = BTreeSet::new();
        let mut out: Vec<u32> = Vec::new();
        let mut stack: Vec<(u32, bool)> = roots.into_iter().map(|id| (id, true)).collect();
        while let Some((cur, is_root)) = stack.pop() {
            if !is_root
                && !root_set.contains(&cur)
                && snapshot
                    .row::<ColourScope>(cur)
                    .is_some_and(|(s, _)| stops_at(s))
            {
                continue;
            }
            if !visited.insert(cur) {
                continue;
            }
            let Some(item) = snapshot.item(cur) else {
                continue;
            };
            if include(snapshot, cur) {
                out.push(cur);
            }
            for &child in &item.children {
                stack.push((child, false));
            }
        }
        out
    };
    let scheme = walk(
        scheme_roots,
        |s| s.scheme != ScopeScheme::Inherit as u32,
        |_, _| true,
    );
    #[cfg(exact_dynamic_colours)]
    let accent = walk(
        accent_roots,
        |s| s.accent != ScopeAccent::Inherit as u32,
        crate::dynamic_colours::node_follows_accent,
    );
    ScopeInvalidations {
        scheme,
        #[cfg(exact_dynamic_colours)]
        accent,
    }
}

/// Compute the RGBA fallback background fill for a `Table::Material` row (`None` when the row
/// carries neither an active `backgroundMaterial` nor a glass `buttonStyle`).
#[cfg(exact_native)]
pub(crate) fn material_background_rgba(mat: &Material, dark: bool) -> Option<u32> {
    let is_glass_button = matches!(mat.button_style, 9..=12);
    if mat.material == 0 && !is_glass_button {
        return None;
    }
    if mat.tinted != 0 {
        let c = if dark { mat.tint_dark } else { mat.tint_light };
        if (c & 0xFF) != 0 {
            return Some(c);
        }
    }
    if mat.material > 0 {
        return Some(
            exact_core_plan::vocab::MATERIALS
                .get((mat.material - 1) as usize)
                .and_then(|name| exact_core_plan::vocab::material(name))
                .map(|m| {
                    let c = if dark { m.dark } else { m.light };
                    u32::from_be_bytes(c)
                })
                .unwrap_or(if dark { 0x2626_29B3 } else { 0xFFFF_FFB3 }),
        );
    }
    Some(match mat.button_style {
        10 | 12 => 0x0A84_FFCC,
        11 => {
            if dark {
                0xFFFF_FF1A
            } else {
                0xFFFF_FF26
            }
        }
        _ => {
            if dark {
                0x2626_29B3
            } else {
                0xFFFF_FFB3
            }
        }
    })
}

/// Populate translucent background fill and subtle hairline border fallback on Android when
/// a node declares `backgroundMaterial` or glass `buttonStyle` without an explicit fill/border.
#[cfg(exact_native)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_material_fallback(
    mat: &Material,
    dark: bool,
    bg: &mut u32,
    top: &mut f32,
    right: &mut f32,
    bottom: &mut f32,
    left: &mut f32,
    bt: &mut u32,
    br: &mut u32,
    bb: &mut u32,
    bl: &mut u32,
) {
    let Some(fallback_rgba) = material_background_rgba(mat, dark) else {
        return;
    };
    let applied_fallback_bg = (*bg & 0xFF) == 0 && fallback_rgba != 0;
    if applied_fallback_bg {
        *bg = fallback_rgba;
    }
    if applied_fallback_bg && *top == 0.0 && *right == 0.0 && *bottom == 0.0 && *left == 0.0 {
        let hairline = if dark { 0xFFFF_FF2E } else { 0x0000_001F };
        *top = 0.5;
        *right = 0.5;
        *bottom = 0.5;
        *left = 0.5;
        *bt = hairline;
        *br = hairline;
        *bb = hairline;
        *bl = hairline;
    }
}
