//! The design server's build, stopped at the design's retention.

use super::{
    rows,
    scan::{Read, Said},
};
use crate::LowerCtx;
use contract_syntax::{Component, File};
use std::sync::Arc;

/// A validated expansion's token uses and grouped row map. Only the
/// compiler driver may offer this again, after validating its loaded
/// program, strings, types and expansion (`contract::retained`).
#[derive(Clone)]
pub struct DesignScan {
    declared: Arc<rows::Declared>,
    views: std::collections::BTreeMap<String, crate::DeclaredView>,
    read: Read,
    rows: Vec<rows::Row>,
}

#[derive(Default)]
pub(crate) struct Scanning {
    pub(crate) keep: bool,
    pub(crate) scan: Option<DesignScan>,
}

pub(super) fn scan(
    ctx: &mut LowerCtx,
    file: &File,
    root: &Component,
    design: &exact_forma::Design,
    declared: &Arc<rows::Declared>,
    typing: &rows::Typing,
) -> Said {
    if !ctx.scanning.keep {
        let mut read = Read::of(ctx, file, root, declared, typing);
        rows::note(ctx, std::mem::take(&mut read.rows));
        rows::note_left(ctx, read.left.clone());
        return read.bind(design);
    }
    // The expansion is scanned independently of the design. Fonts are read anew:
    // a changed font file can change a row's font checks without moving
    // the program whose types the driver validated.
    let views = crate::native_typed::declarations(ctx);
    let offered = ctx
        .scanning
        .scan
        .take()
        .filter(|s| s.declared == *declared && s.views == views);
    let scan = offered.unwrap_or_else(|| {
        let mut read = Read::of(ctx, file, root, declared, typing);
        let rows = rows::grouped(std::mem::take(&mut read.rows));
        DesignScan {
            declared: declared.clone(),
            views,
            read,
            rows,
        }
    });
    if !ctx.first_refusal {
        rows::note_grouped(ctx, scan.rows.clone());
        rows::note_left(ctx, scan.read.left.clone());
    }
    let said = scan.read.bind(design);
    ctx.scanning.scan = Some(scan);
    said
}
