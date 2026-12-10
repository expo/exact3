//! The design server's build, stopped at the design's retention.

use super::{
    rows,
    scan::{Read, Said},
};
use crate::cx::LowerCx;
use contract_syntax::{Attr, Component, File};
use std::collections::HashSet;
use std::sync::Arc;

/// A validated expansion's token uses and grouped row map. Only the
/// compiler driver may offer this again, after validating its loaded
/// program, strings, types and expansion (`contract::retained`).
#[derive(Clone)]
pub struct DesignScan {
    declared: Arc<rows::Declared>,
    views: std::collections::BTreeMap<String, crate::DeclaredView>,
    carried_rows: Vec<Attr>,
    read: Read,
    rows: Vec<rows::Row>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan(
    cx: &mut LowerCx,
    file: &File,
    root: &Component,
    design: &exact_forma::Design,
    declared: &Arc<rows::Declared>,
    typing: impl FnOnce() -> rows::Typing,
    declaration_arms: &HashSet<(u32, u8)>,
    carried_rows: &[Attr],
) -> Said {
    if !cx.keep_design_scan {
        let read = Read::of_lite(file, root);
        return read.bind(design);
    }
    let typing = typing();
    // The expansion is scanned independently of the design, but for the rows
    // `var_tokens::carry` wrote by its token names. Fonts are read anew:
    // a changed font file can change a row's font checks without moving
    // the program whose types the driver validated.
    let views = crate::native_typed::declarations(cx);
    let offered = cx
        .design_scan
        .take()
        .filter(|s| s.declared == *declared && s.views == views && s.carried_rows == carried_rows);
    let scan = offered.unwrap_or_else(|| {
        let mut read = Read::of(cx, file, root, declared, &typing, declaration_arms);
        let rows = rows::grouped(std::mem::take(&mut read.rows));
        DesignScan {
            declared: declared.clone(),
            views,
            carried_rows: carried_rows.to_vec(),
            read,
            rows,
        }
    });
    if !cx.stops_at_refusal() {
        cx.rows = scan.rows.clone();
        cx.left = scan.read.left.clone();
    }
    let said = scan.read.bind(design);
    cx.design_scan = Some(scan);
    said
}
