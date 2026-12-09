//! Raw OpenType `kern`/`GPOS`/`GSUB` byte-slice parsers for `certify`.
use super::{GlyphSet, TableAcc};

#[inline]
pub(super) fn u16_be(data: &[u8], off: usize) -> Option<u16> {
    let slice = data.get(off..off + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

#[inline]
fn i16_be(data: &[u8], off: usize) -> Option<i16> {
    u16_be(data, off).map(|v| v as i16)
}

#[inline]
pub(super) fn u32_be(data: &[u8], off: usize) -> Option<u32> {
    let slice = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn parse_kern(data: &[u8], acc: &mut TableAcc) -> bool {
    let Some(version) = u16_be(data, 0) else {
        return false;
    };
    let (mut off, n_tables, apple_header) = if version == 0 {
        let Some(n) = u16_be(data, 2) else {
            return false;
        };
        (4usize, n as usize, false)
    } else if version == 1 && u16_be(data, 2) == Some(0) {
        let Some(n) = u32_be(data, 4) else {
            return false;
        };
        (8usize, n as usize, true)
    } else {
        return false;
    };

    for _ in 0..n_tables {
        let (sub_len, format, body_off) = if apple_header {
            let Some(len) = u32_be(data, off) else {
                return false;
            };
            let Some(cov) = u16_be(data, off + 4) else {
                return false;
            };
            let fmt = (cov & 0x00FF) as u8;
            // Reject vertical or cross-stream subtables only if format != 0.
            (len as usize, fmt, off + 8)
        } else {
            let Some(len) = u16_be(data, off + 2) else {
                return false;
            };
            let Some(cov) = u16_be(data, off + 4) else {
                return false;
            };
            let fmt = (cov >> 8) as u8;
            (len as usize, fmt, off + 6)
        };
        if sub_len < (body_off - off) || off + sub_len > data.len() {
            return false;
        }
        if format != 0 {
            // Format 2/3 class or state-table kerning: fail closed.
            return false;
        }
        let Some(n_pairs) = u16_be(data, body_off) else {
            return false;
        };
        let pairs_start = body_off + 8;
        let needed = pairs_start.checked_add(n_pairs as usize * 6);
        if needed.is_none_or(|end| end > off + sub_len) {
            return false;
        }
        for i in 0..n_pairs as usize {
            let p = pairs_start + i * 6;
            let (Some(left), Some(right), Some(val)) =
                (u16_be(data, p), u16_be(data, p + 2), i16_be(data, p + 4))
            else {
                return false;
            };
            if val != 0 {
                acc.record_pair(left, right);
            }
        }
        off += sub_len;
    }
    true
}

pub(super) fn parse_layout_table(data: &[u8], is_gpos: bool, acc: &mut TableAcc) -> bool {
    let Some(major) = u16_be(data, 0) else {
        return false;
    };
    if major != 1 {
        return false;
    }
    let Some(lookup_list_off) = u16_be(data, 8).map(usize::from) else {
        return false;
    };
    if lookup_list_off == 0 {
        return true;
    }
    let Some(lookup_count) = u16_be(data, lookup_list_off) else {
        return false;
    };
    for i in 0..lookup_count as usize {
        let Some(rel) = u16_be(data, lookup_list_off + 2 + i * 2) else {
            return false;
        };
        let lookup_off = lookup_list_off + usize::from(rel);
        let Some(lookup_type) = u16_be(data, lookup_off) else {
            return false;
        };
        let Some(lookup_flag) = u16_be(data, lookup_off + 2) else {
            return false;
        };
        let Some(sub_count) = u16_be(data, lookup_off + 4) else {
            return false;
        };
        for s in 0..sub_count as usize {
            let Some(sub_rel) = u16_be(data, lookup_off + 6 + s * 2) else {
                return false;
            };
            let mut sub_off = lookup_off + usize::from(sub_rel);
            let mut real_type = lookup_type;
            let ext_type = if is_gpos { 9 } else { 7 };
            if real_type == ext_type {
                let Some(fmt) = u16_be(data, sub_off) else {
                    return false;
                };
                if fmt != 1 {
                    return false;
                }
                let Some(ext_lt) = u16_be(data, sub_off + 2) else {
                    return false;
                };
                let Some(ext_rel) = u32_be(data, sub_off + 4) else {
                    return false;
                };
                real_type = ext_lt;
                let Some(resolved) = sub_off.checked_add(ext_rel as usize) else {
                    return false;
                };
                sub_off = resolved;
            }
            let is_multi_glyph = if is_gpos {
                real_type != 1
            } else {
                real_type > 3
            };
            if is_multi_glyph && (lookup_flag & 0x0002) != 0 {
                // `IGNORE_BASE_GLYPHS` can bridge across a base glyph barrier.
                acc.barrier_valid = false;
            }
            let ok = if is_gpos {
                parse_gpos_subtable(data, real_type, sub_off, acc)
            } else {
                parse_gsub_subtable(data, real_type, sub_off, acc)
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

fn parse_coverage(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let Some(gid) = u16_be(data, off + 4 + i * 2) else {
                    return false;
                };
                touched.insert(gid);
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end)) = (u16_be(data, base), u16_be(data, base + 2)) else {
                    return false;
                };
                touched.insert_range(start, end);
            }
            true
        }
        _ => false,
    }
}

/// Marks every glyph explicitly assigned a non-zero class in `ClassDef`.
fn parse_class_def(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(start), Some(count)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            for i in 0..count as usize {
                let Some(cls) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if cls != 0 {
                    let Some(gid) = start.checked_add(i as u16) else {
                        return false;
                    };
                    touched.insert(gid);
                }
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end), Some(cls)) = (
                    u16_be(data, base),
                    u16_be(data, base + 2),
                    u16_be(data, base + 4),
                ) else {
                    return false;
                };
                if cls != 0 {
                    touched.insert_range(start, end);
                }
            }
            true
        }
        _ => false,
    }
}

#[inline]
fn value_record_bytes(format: u16) -> usize {
    (format.count_ones() as usize) * 2
}

#[inline]
fn value_record_nonzero(data: &[u8], off: usize, bytes: usize) -> Option<bool> {
    let slice = data.get(off..off + bytes)?;
    Some(slice.iter().any(|&b| b != 0))
}

fn collect_coverage_gids(data: &[u8], off: usize, out: &mut Vec<u16>) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            out.reserve(count as usize);
            for i in 0..count as usize {
                let Some(gid) = u16_be(data, off + 4 + i * 2) else {
                    return false;
                };
                out.push(gid);
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end)) = (u16_be(data, base), u16_be(data, base + 2)) else {
                    return false;
                };
                if start > end {
                    return false;
                }
                for gid in start..=end {
                    out.push(gid);
                }
            }
            true
        }
        _ => false,
    }
}

fn class_of(data: &[u8], off: usize, target: u16) -> Option<u16> {
    match u16_be(data, off)? {
        1 => {
            let (start, count) = (u16_be(data, off + 2)?, u16_be(data, off + 4)?);
            if target >= start && usize::from(target - start) < usize::from(count) {
                u16_be(data, off + 6 + usize::from(target - start) * 2)
            } else {
                Some(0)
            }
        }
        2 => {
            let count = u16_be(data, off + 2)? as usize;
            for i in 0..count {
                let base = off + 4 + i * 6;
                let (s, e, cls) = (
                    u16_be(data, base)?,
                    u16_be(data, base + 2)?,
                    u16_be(data, base + 4)?,
                );
                if target >= s && target <= e {
                    return Some(cls);
                }
            }
            Some(0)
        }
        _ => None,
    }
}

fn insert_class_glyphs(
    data: &[u8],
    off: usize,
    active_classes: &[bool],
    out: &mut GlyphSet,
) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(start), Some(count)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            for i in 0..count as usize {
                let Some(cls) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if active_classes.get(cls as usize).copied().unwrap_or(false) {
                    let Some(gid) = start.checked_add(i as u16) else {
                        return false;
                    };
                    out.insert(gid);
                }
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(s), Some(e), Some(cls)) = (
                    u16_be(data, base),
                    u16_be(data, base + 2),
                    u16_be(data, base + 4),
                ) else {
                    return false;
                };
                if active_classes.get(cls as usize).copied().unwrap_or(false) {
                    out.insert_range(s, e);
                }
            }
            true
        }
        _ => false,
    }
}

fn parse_gpos_subtable(data: &[u8], lookup_type: u16, off: usize, acc: &mut TableAcc) -> bool {
    match lookup_type {
        // Type 1: SinglePos is 1-glyph independent of neighbors.
        1 => true,
        // Type 2: PairPos (kerning & pair positioning).
        2 => {
            let Some(fmt) = u16_be(data, off) else {
                return false;
            };
            let Some(cov_rel) = u16_be(data, off + 2) else {
                return false;
            };
            let (Some(vf1), Some(vf2)) = (u16_be(data, off + 4), u16_be(data, off + 6)) else {
                return false;
            };
            let sz1 = value_record_bytes(vf1);
            let sz2 = value_record_bytes(vf2);
            match fmt {
                1 => {
                    let mut first_gids = Vec::new();
                    if !collect_coverage_gids(data, off + usize::from(cov_rel), &mut first_gids) {
                        return false;
                    }
                    let Some(set_count) = u16_be(data, off + 8) else {
                        return false;
                    };
                    if usize::from(set_count) > first_gids.len() {
                        return false;
                    }
                    let rec_size = 2 + sz1 + sz2;
                    let sp = acc.space_gid;
                    let hy = acc.hyphen_gid;
                    for i in 0..set_count as usize {
                        let first = first_gids[i];
                        let Some(set_rel) = u16_be(data, off + 10 + i * 2) else {
                            return false;
                        };
                        let set_off = off + usize::from(set_rel);
                        let Some(pair_count) = u16_be(data, set_off) else {
                            return false;
                        };
                        let pair_count = pair_count as usize;
                        let table_start = set_off + 2;
                        let Some(table_end) = table_start.checked_add(pair_count * rec_size) else {
                            return false;
                        };
                        if table_end > data.len() {
                            return false;
                        }
                        if pair_count == 0 {
                            continue;
                        }
                        let first_is_space = sp == Some(first);
                        let first_is_hyphen = hy == Some(first);
                        if !first_is_space {
                            acc.touched.insert(first);
                        }
                        acc.barrier_unsafe.insert(first);
                        let mut rec = table_start;
                        for _ in 0..pair_count {
                            let second = u16::from_be_bytes([data[rec], data[rec + 1]]);
                            if first_is_space || sp == Some(second) || first_is_hyphen {
                                if data[rec + 2..rec + rec_size].iter().any(|&b| b != 0) {
                                    acc.record_pair(first, second);
                                }
                            } else {
                                acc.touched.insert(second);
                                acc.barrier_unsafe.insert(second);
                            }
                            rec += rec_size;
                        }
                    }
                    true
                }
                2 => {
                    let mut tmp = GlyphSet::default();
                    let cov_off = off + usize::from(cov_rel);
                    if !parse_coverage(data, cov_off, &mut tmp) {
                        return false;
                    }
                    let (Some(cd1_rel), Some(cd2_rel), Some(c1_cnt), Some(c2_cnt)) = (
                        u16_be(data, off + 8),
                        u16_be(data, off + 10),
                        u16_be(data, off + 12),
                        u16_be(data, off + 14),
                    ) else {
                        return false;
                    };
                    let cd1_off = off + usize::from(cd1_rel);
                    let cd2_off = off + usize::from(cd2_rel);
                    let hy_covered = acc.hyphen_gid.is_some_and(|hy| tmp.contains(hy));
                    if !parse_class_def(data, cd1_off, &mut tmp)
                        || !parse_class_def(data, cd2_off, &mut tmp)
                    {
                        return false;
                    }
                    acc.touched.union_from(&tmp);
                    acc.barrier_unsafe.union_from(&tmp);
                    // Verify class 0 in ClassDef2 has no non-zero adjustments;
                    // class 0 matches all unenumerated glyphs (including space).
                    let rec_size = sz1 + sz2;
                    let row_size = usize::from(c2_cnt) * rec_size;
                    let records_off = off + 16;
                    if c2_cnt > 0 {
                        for c1 in 0..usize::from(c1_cnt) {
                            let cell0 = records_off + c1 * row_size;
                            if value_record_nonzero(data, cell0, rec_size).unwrap_or(true) {
                                return false;
                            }
                        }
                    }
                    // Extract exact non-zero class-2 right neighbors for `hyphen_gid`.
                    if hy_covered {
                        if let Some(hy) = acc.hyphen_gid {
                            let Some(c1) = class_of(data, cd1_off, hy) else {
                                acc.hyphen_pair_opaque = true;
                                return true;
                            };
                            if usize::from(c1) < usize::from(c1_cnt) {
                                let mut active = vec![false; usize::from(c2_cnt)];
                                let mut any_active = false;
                                for c2 in 1..usize::from(c2_cnt) {
                                    let cell =
                                        records_off + usize::from(c1) * row_size + c2 * rec_size;
                                    if value_record_nonzero(data, cell, rec_size).unwrap_or(true) {
                                        active[c2] = true;
                                        any_active = true;
                                    }
                                }
                                if any_active
                                    && !insert_class_glyphs(
                                        data,
                                        cd2_off,
                                        &active,
                                        &mut acc.hyphen_right_unsafe,
                                    )
                                {
                                    acc.hyphen_pair_opaque = true;
                                }
                            }
                        }
                    }
                    true
                }
                _ => false,
            }
        }
        // Type 3: CursivePos.
        3 => {
            let Some(cov_rel) = u16_be(data, off + 2) else {
                return false;
            };
            let mut tmp = GlyphSet::default();
            if !parse_coverage(data, off + usize::from(cov_rel), &mut tmp) {
                return false;
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        // Type 4: MarkBase — `c1` (marks) cannot start a clean line barrier;
        // `c2` (bases) are the leftmost element of `[base, mark]` so a cut
        // immediately before a base never separates a mark from its base.
        4 => {
            let (Some(c1), Some(c2)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            let mut marks = GlyphSet::default();
            let mut bases = GlyphSet::default();
            if !parse_coverage(data, off + usize::from(c1), &mut marks)
                || !parse_coverage(data, off + usize::from(c2), &mut bases)
            {
                return false;
            }
            acc.touched.union_from(&marks);
            acc.non_pair_touched.union_from(&marks);
            acc.barrier_unsafe.union_from(&marks);
            acc.touched.union_from(&bases);
            acc.non_pair_touched.union_from(&bases);
            true
        }
        // Types 5, 6: MarkLig, MarkMark (two coverages at +2 and +4).
        5..=6 => {
            let (Some(c1), Some(c2)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            let mut tmp = GlyphSet::default();
            if !parse_coverage(data, off + usize::from(c1), &mut tmp)
                || !parse_coverage(data, off + usize::from(c2), &mut tmp)
            {
                return false;
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        // Type 7: ContextPos.
        7 => {
            let mut tmp = GlyphSet::default();
            if !parse_context_subtable(data, off, &mut tmp) {
                return false;
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        // Type 8: ChainContextPos.
        8 => parse_chain_context_into(data, off, acc),
        _ => false,
    }
}

fn parse_gsub_subtable(data: &[u8], lookup_type: u16, off: usize, acc: &mut TableAcc) -> bool {
    match lookup_type {
        // Types 1, 2, 3: SingleSubst, MultipleSubst, AlternateSubst (1-glyph input).
        1..=3 => true,
        // Type 4: LigatureSubst.
        4 => {
            let (Some(fmt), Some(cov_rel), Some(set_count)) = (
                u16_be(data, off),
                u16_be(data, off + 2),
                u16_be(data, off + 4),
            ) else {
                return false;
            };
            let mut tmp = GlyphSet::default();
            if fmt != 1 || !parse_coverage(data, off + usize::from(cov_rel), &mut tmp) {
                return false;
            }
            for i in 0..set_count as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                let set_off = off + usize::from(set_rel);
                let Some(lig_count) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..lig_count as usize {
                    let Some(lig_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let lig_off = set_off + usize::from(lig_rel);
                    let Some(comp_count) = u16_be(data, lig_off + 2) else {
                        return false;
                    };
                    for k in 0..comp_count.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, lig_off + 4 + k * 2) else {
                            return false;
                        };
                        tmp.insert(gid);
                    }
                }
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        // Type 5: ContextSubst.
        5 => {
            let mut tmp = GlyphSet::default();
            if !parse_context_subtable(data, off, &mut tmp) {
                return false;
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        // Type 6: ChainContextSubst.
        6 => parse_chain_context_into(data, off, acc),
        // Type 8: ReverseChainSingleSubst.
        8 => {
            let (Some(fmt), Some(cov_rel)) = (u16_be(data, off), u16_be(data, off + 2)) else {
                return false;
            };
            let mut tmp = GlyphSet::default();
            if fmt != 1 || !parse_coverage(data, off + usize::from(cov_rel), &mut tmp) {
                return false;
            }
            let Some(back_cnt) = u16_be(data, off + 4) else {
                return false;
            };
            let mut cur = off + 6;
            for _ in 0..back_cnt as usize {
                let Some(rel) = u16_be(data, cur) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), &mut tmp) {
                    return false;
                }
                cur += 2;
            }
            let Some(look_cnt) = u16_be(data, cur) else {
                return false;
            };
            cur += 2;
            for _ in 0..look_cnt as usize {
                let Some(rel) = u16_be(data, cur) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), &mut tmp) {
                    return false;
                }
                cur += 2;
            }
            acc.touched.union_from(&tmp);
            acc.non_pair_touched.union_from(&tmp);
            acc.barrier_unsafe.union_from(&tmp);
            true
        }
        _ => false,
    }
}

/// Parses a `ChainContext` subtable (GPOS type 8 / GSUB type 6) into `acc`.
/// For format 3, the outermost backtrack coverage (`backtrack[back_cnt - 1]`)
/// is the leftmost glyph of the match and therefore never sits right of a cut
/// splitting the rule, so it is recorded in `touched` and `non_pair_touched`
/// without polluting `barrier_unsafe`.
fn parse_chain_context_into(data: &[u8], off: usize, acc: &mut TableAcc) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    if fmt == 3 {
        let mut cur = off + 2;
        for seq in 0..3 {
            let Some(cnt) = u16_be(data, cur) else {
                return false;
            };
            cur += 2;
            for j in 0..cnt as usize {
                let Some(rel) = u16_be(data, cur) else {
                    return false;
                };
                let mut tmp = GlyphSet::default();
                if !parse_coverage(data, off + usize::from(rel), &mut tmp) {
                    return false;
                }
                acc.touched.union_from(&tmp);
                acc.non_pair_touched.union_from(&tmp);
                // Exclude only the outermost backtrack glyph (`seq == 0 && j + 1 == cnt`).
                if !(seq == 0 && j + 1 == cnt as usize) {
                    acc.barrier_unsafe.union_from(&tmp);
                }
                cur += 2;
            }
        }
        return true;
    }
    let mut tmp = GlyphSet::default();
    if !parse_chain_context_subtable(data, off, &mut tmp) {
        return false;
    }
    acc.touched.union_from(&tmp);
    acc.non_pair_touched.union_from(&tmp);
    acc.barrier_unsafe.union_from(&tmp);
    true
}

fn parse_context_subtable(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(cov_rel), Some(set_cnt)) = (u16_be(data, off + 2), u16_be(data, off + 4))
            else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let rule_off = set_off + usize::from(rule_rel);
                    let Some(glyph_cnt) = u16_be(data, rule_off) else {
                        return false;
                    };
                    for k in 0..glyph_cnt.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, rule_off + 4 + k * 2) else {
                            return false;
                        };
                        touched.insert(gid);
                    }
                }
            }
            true
        }
        2 => {
            let (Some(cov_rel), Some(cd_rel), Some(set_cnt)) = (
                u16_be(data, off + 2),
                u16_be(data, off + 4),
                u16_be(data, off + 6),
            ) else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched)
                || !parse_class_def(data, off + usize::from(cd_rel), touched)
            {
                return false;
            }
            // Fail closed if any class rule references class 0.
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 8 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                if i == 0 {
                    return false;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let rule_off = set_off + usize::from(rule_rel);
                    let Some(glyph_cnt) = u16_be(data, rule_off) else {
                        return false;
                    };
                    for k in 0..glyph_cnt.saturating_sub(1) as usize {
                        if u16_be(data, rule_off + 4 + k * 2) == Some(0) {
                            return false;
                        }
                    }
                }
            }
            true
        }
        3 => {
            let Some(glyph_cnt) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..glyph_cnt as usize {
                let Some(rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), touched) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

fn parse_chain_context_subtable(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(cov_rel), Some(set_cnt)) = (u16_be(data, off + 2), u16_be(data, off + 4))
            else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let mut cur = set_off + usize::from(rule_rel);
                    let Some(back_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..back_cnt as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                    let Some(in_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..in_cnt.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                    let Some(look_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..look_cnt as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                }
            }
            true
        }
        2 => {
            let (Some(cov_rel), Some(back_cd), Some(in_cd), Some(look_cd), Some(set_cnt)) = (
                u16_be(data, off + 2),
                u16_be(data, off + 4),
                u16_be(data, off + 6),
                u16_be(data, off + 8),
                u16_be(data, off + 10),
            ) else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched)
                || !parse_class_def(data, off + usize::from(back_cd), touched)
                || !parse_class_def(data, off + usize::from(in_cd), touched)
                || !parse_class_def(data, off + usize::from(look_cd), touched)
            {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 12 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                if i == 0 {
                    return false;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let mut cur = set_off + usize::from(rule_rel);
                    for seq in 0..3 {
                        let Some(cnt) = u16_be(data, cur) else {
                            return false;
                        };
                        cur += 2;
                        let n = if seq == 1 { cnt.saturating_sub(1) } else { cnt };
                        for _ in 0..n as usize {
                            if u16_be(data, cur) == Some(0) {
                                return false;
                            }
                            cur += 2;
                        }
                    }
                }
            }
            true
        }
        3 => {
            let mut cur = off + 2;
            for _ in 0..3 {
                let Some(cnt) = u16_be(data, cur) else {
                    return false;
                };
                cur += 2;
                for _ in 0..cnt as usize {
                    let Some(rel) = u16_be(data, cur) else {
                        return false;
                    };
                    if !parse_coverage(data, off + usize::from(rel), touched) {
                        return false;
                    }
                    cur += 2;
                }
            }
            true
        }
        _ => false,
    }
}
