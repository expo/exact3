//! Android hybrid translucent material fallback helper (`LLP 1053.000`, `LLP 1069.011`).

#[cfg(exact_native)]
use exact_scene::Material;
#[cfg(all(exact_native, exact_scene_admission))]
use exact_scene::{ColourScope, Revision, ScopeScheme, Snapshot, Table};
#[cfg(all(exact_native, exact_scene_admission))]
use std::collections::{BTreeSet, HashMap};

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

/// Collect nodes whose effective colour scheme changed across `rev`, updating `sent_schemes`.
/// Stops descending at unchanged nested `Light`/`Dark` `ColourScope` overrides and ignores
/// accent-only `ColourScope` edits whose `scheme` did not change (`P1`).
#[cfg(all(exact_native, exact_scene_admission))]
pub(crate) fn collect_scope_invalidations(
    snapshot: &Snapshot,
    rev: &Revision,
    sent_schemes: &mut HashMap<u32, u32>,
) -> Vec<u32> {
    let mut changed_roots: Vec<u32> = Vec::new();
    for row in &rev.scopes {
        let prev = sent_schemes
            .get(&row.node)
            .copied()
            .unwrap_or(ScopeScheme::Inherit as u32);
        if row.scheme == ScopeScheme::Inherit as u32 {
            sent_schemes.remove(&row.node);
        } else {
            sent_schemes.insert(row.node, row.scheme);
        }
        if row.scheme != prev {
            changed_roots.push(row.node);
        }
    }
    for r in &rev.removals {
        if r.table == Table::ColourScope as u32 {
            let id = r.key as u32;
            if sent_schemes.remove(&id).is_some() {
                changed_roots.push(id);
            }
        }
    }
    if changed_roots.is_empty() {
        return Vec::new();
    }
    let changed_set: BTreeSet<u32> = changed_roots.iter().copied().collect();
    let mut visited: BTreeSet<u32> = BTreeSet::new();
    let mut out: Vec<u32> = Vec::new();
    let mut stack: Vec<(u32, bool)> = changed_roots.into_iter().map(|id| (id, true)).collect();
    while let Some((cur, is_root)) = stack.pop() {
        if !is_root
            && !changed_set.contains(&cur)
            && snapshot
                .row::<ColourScope>(cur)
                .is_some_and(|(s, _)| s.scheme != ScopeScheme::Inherit as u32)
        {
            continue;
        }
        if !visited.insert(cur) {
            continue;
        }
        let Some(item) = snapshot.item(cur) else {
            continue;
        };
        out.push(cur);
        for &child in &item.children {
            stack.push((child, false));
        }
    }
    out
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
    let is_glass_button = matches!(mat.button_style, 9..=12);
    if mat.material == 0 && !is_glass_button {
        return;
    }
    let tint_rgba = if mat.tinted != 0 {
        let c = if dark { mat.tint_dark } else { mat.tint_light };
        ((c & 0xFF) != 0).then_some(c)
    } else {
        None
    };
    let fallback_rgba = if let Some(c) = tint_rgba {
        c
    } else if mat.material > 0 {
        exact_core_plan::vocab::MATERIALS
            .get((mat.material - 1) as usize)
            .and_then(|name| exact_core_plan::vocab::material(name))
            .map(|m| {
                let c = if dark { m.dark } else { m.light };
                u32::from_be_bytes(c)
            })
            .unwrap_or(if dark { 0x2626_29B3 } else { 0xFFFF_FFB3 })
    } else {
        match mat.button_style {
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
        }
    };
    let applied_fallback_bg = *bg == 0 && fallback_rgba != 0;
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
