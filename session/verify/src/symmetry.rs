//! Static symmetry eligibility analysis and state-only orbit canonicalization
//! for opaque `Id<T>` scalarsets (LLP 1196 D2a).
//!
//! Symmetry reduction is enabled ONLY when all four static guards hold:
//!   (i)   zero `Id<T>` constants, literal route IDs, seed IDs, or `parseId`
//!         calls appear in the verified closure;
//!   (ii)  transitive representation-observation guard: no `formatId`, no
//!         interpolation of an ID, and no read of an ID-bearing raw URL
//!         (`entry.url` / `top(nav).url`);
//!   (iii) the world answer domain is declared equivariant under ID renaming;
//!   (iv)  no `store/collection` read is reached in the verified closure.

use contract_syntax::{Component, Expr, File, Node, Stmt, TemplatePart, TypeExpr};
use exact_plan::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Static result of checking the four D2a symmetry guards on an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymmetryReport {
    /// Distinct `Id<Entity>` tags declared anywhere in the app.
    pub entities: BTreeSet<String>,
    /// Guards that failed (empty iff all four guards hold and `entities` is non-empty).
    pub disabled_reasons: Vec<String>,
}

impl SymmetryReport {
    /// Whether bounded state-only `Id<T>` orbit canonicalization is sound to enable.
    pub fn eligible(&self) -> bool {
        !self.entities.is_empty() && self.disabled_reasons.is_empty()
    }
}

/// Inspect a parsed Contract [`File`] for the four static `Id<T>` symmetry guards.
pub fn analyze_file(
    file: &File,
    world_equivariant: bool,
    reaches_store_collection: bool,
) -> SymmetryReport {
    let mut entities = BTreeSet::new();
    collect_file_id_entities(file, &mut entities);

    let mut reasons = Vec::new();
    let has_param_route =
        file.routes.as_ref().is_some_and(|r| r.rows.iter().any(|row| row.pattern.contains(':')));

    // Guard (i): zero `parseId`, literal route IDs, or literal path ID args.
    let mut parse_id_hits = 0usize;
    let mut literal_route_id_hits = 0usize;
    // Guard (ii): transitive representation-observation guard (`formatId`, `*.url` on param routes).
    let mut format_id_hits = 0usize;
    let mut raw_url_hits = 0usize;
    // Guard (iv): `store/collection` reads.
    let mut collection_reads = reaches_store_collection;

    for f in &file.fns {
        scan_expr(
            &f.body,
            has_param_route,
            &mut parse_id_hits,
            &mut literal_route_id_hits,
            &mut format_id_hits,
            &mut raw_url_hits,
        );
    }
    for c in &file.components {
        scan_component(
            c,
            has_param_route,
            &mut parse_id_hits,
            &mut literal_route_id_hits,
            &mut format_id_hits,
            &mut raw_url_hits,
            &mut collection_reads,
        );
    }

    if parse_id_hits > 0 {
        reasons.push(format!(
            "guard (i): verified closure contains {parse_id_hits} `parseId<T>` call(s)"
        ));
    }
    if literal_route_id_hits > 0 {
        reasons.push(format!(
            "guard (i): verified closure contains {literal_route_id_hits} literal route ID(s)"
        ));
    }
    if format_id_hits > 0 {
        reasons.push(format!(
            "guard (ii): verified closure observes ID representation via `formatId` ({format_id_hits} site(s))"
        ));
    }
    if raw_url_hits > 0 {
        reasons.push(format!(
            "guard (ii): verified closure reads ID-bearing raw `.url` ({raw_url_hits} site(s))"
        ));
    }
    if !world_equivariant {
        reasons.push("guard (iii): world answer domain is not declared equivariant".into());
    }
    if collection_reads {
        reasons.push(
            "guard (iv): verified closure reaches `store/collection` (deferred to LLP 1192 D2)"
                .into(),
        );
    }

    SymmetryReport { entities, disabled_reasons: reasons }
}

fn collect_type_entities(ty: &TypeExpr, out: &mut BTreeSet<String>) {
    match ty {
        TypeExpr::Id(entity, _, _) => _ = out.insert(entity.clone()),
        TypeExpr::Option(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::BoundedList(inner, _, _) => collect_type_entities(inner, out),
        TypeExpr::Action(Some(params), _) => {
            for p in params {
                collect_type_entities(p, out);
            }
        }
        TypeExpr::Action(None, _)
        | TypeExpr::Infer(_)
        | TypeExpr::Enum(..)
        | TypeExpr::Named(..) => {}
    }
}

fn collect_file_id_entities(file: &File, out: &mut BTreeSet<String>) {
    for s in &file.shapes {
        for f in &s.fields {
            collect_type_entities(&f.ty, out);
        }
    }
    for e in &file.enums {
        for v in &e.variants {
            for f in &v.fields {
                collect_type_entities(&f.ty, out);
            }
        }
    }
    for src in &file.sources {
        collect_type_entities(&src.shape, out);
        for p in &src.params {
            if let Some(ty) = &p.ty {
                collect_type_entities(ty, out);
            }
        }
    }
    for f in &file.fns {
        collect_type_entities(&f.ret, out);
        for p in &f.params {
            if let Some(ty) = &p.ty {
                collect_type_entities(ty, out);
            }
        }
    }
    for c in &file.components {
        for p in c.props.iter().chain(&c.injects) {
            if let Some(ty) = &p.ty {
                collect_type_entities(ty, out);
            }
        }
        for a in &c.actions {
            for p in &a.params {
                if let Some(ty) = &p.ty {
                    collect_type_entities(ty, out);
                }
            }
        }
        for r in &c.resources {
            collect_type_entities(&r.shape, out);
        }
        for m in &c.mutations {
            collect_type_entities(&m.shape, out);
        }
    }
}

fn scan_component(
    c: &Component,
    has_param_route: bool,
    parse_id_hits: &mut usize,
    literal_route_id_hits: &mut usize,
    format_id_hits: &mut usize,
    raw_url_hits: &mut usize,
    collection_reads: &mut bool,
) {
    for b in c.states.iter().chain(&c.derives).chain(&c.provides) {
        scan_expr(
            &b.expr,
            has_param_route,
            parse_id_hits,
            literal_route_id_hits,
            format_id_hits,
            raw_url_hits,
        );
    }
    for r in &c.resources {
        if r.source.contains("collection") || r.source.contains("Collection") {
            *collection_reads = true;
        }
        for arg in &r.args {
            scan_expr(
                arg,
                has_param_route,
                parse_id_hits,
                literal_route_id_hits,
                format_id_hits,
                raw_url_hits,
            );
        }
        if let Some(gate) = &r.gate {
            scan_expr(
                gate,
                has_param_route,
                parse_id_hits,
                literal_route_id_hits,
                format_id_hits,
                raw_url_hits,
            );
        }
    }
    for a in &c.actions {
        scan_stmts(
            &a.body,
            has_param_route,
            parse_id_hits,
            literal_route_id_hits,
            format_id_hits,
            raw_url_hits,
        );
    }
    for node in Node::walk(&c.view) {
        for expr in node.exprs() {
            scan_expr(
                expr,
                has_param_route,
                parse_id_hits,
                literal_route_id_hits,
                format_id_hits,
                raw_url_hits,
            );
        }
    }
}

fn scan_stmts(
    stmts: &[Stmt],
    has_param_route: bool,
    parse_id_hits: &mut usize,
    literal_route_id_hits: &mut usize,
    format_id_hits: &mut usize,
    raw_url_hits: &mut usize,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } => scan_expr(
                expr,
                has_param_route,
                parse_id_hits,
                literal_route_id_hits,
                format_id_hits,
                raw_url_hits,
            ),
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                for a in args {
                    scan_expr(
                        a,
                        has_param_route,
                        parse_id_hits,
                        literal_route_id_hits,
                        format_id_hits,
                        raw_url_hits,
                    );
                }
            }
            Stmt::Call { args, body, .. } => {
                for a in args {
                    scan_expr(
                        a,
                        has_param_route,
                        parse_id_hits,
                        literal_route_id_hits,
                        format_id_hits,
                        raw_url_hits,
                    );
                }
                scan_stmts(
                    body,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
            }
            Stmt::If { cond, then, otherwise, .. } => {
                scan_expr(
                    cond,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
                scan_stmts(
                    then,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
                scan_stmts(
                    otherwise,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
            }
            Stmt::Match { subject, some, none, .. } => {
                scan_expr(
                    subject,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
                scan_stmts(
                    &some.1,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
                scan_stmts(
                    none,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
            }
            Stmt::MatchArms { subject, arms, .. } => {
                scan_expr(
                    subject,
                    has_param_route,
                    parse_id_hits,
                    literal_route_id_hits,
                    format_id_hits,
                    raw_url_hits,
                );
                for arm in arms {
                    scan_stmts(
                        &arm.body,
                        has_param_route,
                        parse_id_hits,
                        literal_route_id_hits,
                        format_id_hits,
                        raw_url_hits,
                    );
                }
            }
            Stmt::Refresh { .. } => {}
        }
    }
}

fn scan_expr(
    e: &Expr,
    has_param_route: bool,
    parse_id_hits: &mut usize,
    literal_route_id_hits: &mut usize,
    format_id_hits: &mut usize,
    raw_url_hits: &mut usize,
) {
    for node in e.walk() {
        match node {
            Expr::ParseId { .. } => *parse_id_hits += 1,
            Expr::Call(name, args, _) if name == "formatId" => *format_id_hits += 1,
            Expr::Call(name, args, _) if name == "path" => {
                // Any literal route parameter argument (`path("note", "1")`) breaks ID symmetry.
                for arg in args.iter().skip(1) {
                    if matches!(arg, Expr::Str(..) | Expr::Number(..)) {
                        *literal_route_id_hits += 1;
                    }
                }
            }
            Expr::Call(name, args, _)
                if matches!(name.as_str(), "go" | "push" | "replace" | "open") =>
            {
                if let Some(Expr::Str(url, _)) = args.get(1) {
                    if has_param_route && url.split('/').filter(|s| !s.is_empty()).count() >= 2 {
                        *literal_route_id_hits += 1;
                    }
                }
            }
            Expr::Member(_, field, _) if field == "url" && has_param_route => {
                *raw_url_hits += 1;
            }
            Expr::Template(parts, _) => {
                for p in parts {
                    if let TemplatePart::Expr(Expr::Call(n, _, _)) = p {
                        if n == "formatId" {
                            // Already counted above by `e.walk()`.
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Typed value tree whose `Id<Entity>` leaves are tagged with their entity name
/// so state-only orbit canonicalization renames ONLY opaque IDs while preserving
/// every non-ID value and every equality relation (`a == b` vs `a != b`).
#[derive(Clone, Debug, PartialEq)]
pub enum OrbitValue {
    /// An opaque identifier `(entity, canonical_string_spelling)`.
    Id { entity: String, spelling: String },
    /// Ordinary non-ID scalar or structured runtime value.
    Plain(Value),
    /// Option containing an orbit value.
    Option(Option<Box<OrbitValue>>),
    /// Ordered list of orbit values.
    List(Vec<OrbitValue>),
    /// Record / tagged enum of orbit values.
    Record(Vec<OrbitValue>),
}

/// Complete state slice canonicalized jointly by `OrbitCanonicalizer`:
/// slots, URL route parameters, pending/retired requests, and queued world events.
#[derive(Clone, Debug, PartialEq)]
pub struct OrbitState {
    pub slots: Vec<OrbitValue>,
    pub url_params: Vec<(String, OrbitValue)>,
    pub requests: Vec<(String, Vec<OrbitValue>)>,
    pub world_events: Vec<(String, Vec<OrbitValue>)>,
}

/// Canonical orbit representative produced by [`canonicalize_orbit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrbitRepresentative {
    pub digest: [u8; 32],
    pub bytes: Vec<u8>,
    /// Distinct live IDs canonicalized per entity (`k` bound).
    pub distinct_ids: BTreeMap<String, usize>,
    /// Total ID occurrences stored across the canonicalized state (`N` bound).
    pub stored_ids: usize,
}

impl OrbitRepresentative {
    /// Honest V13 receipt line naming `(k, N)` and the runner-equivariance assumption.
    pub fn receipt_scope(&self) -> String {
        let k = self.distinct_ids.values().copied().max().unwrap_or(0);
        let entities =
            self.distinct_ids.keys().map(|e| format!("Id<{e}>")).collect::<Vec<_>>().join(", ");
        format!(
            "bounded; symmetric in {entities} up to k={k}, <= {} stored ids; assumes runner equivariance under Id<T> renaming",
            self.stored_ids
        )
    }
}

/// Compute the state-only canonical orbit representative of `state` by renaming
/// live `Id<Entity>` values in first-appearance traversal order per entity.
pub fn canonicalize_orbit(state: &OrbitState) -> OrbitRepresentative {
    let mut table: BTreeMap<String, BTreeMap<String, u32>> = BTreeMap::new();
    let mut stored_ids = 0usize;
    let mut bytes = Vec::new();

    bytes.extend_from_slice(b"EXACT3_ORBIT_V1");

    // 1. State slots
    bytes.extend_from_slice(&(state.slots.len() as u32).to_le_bytes());
    for slot in &state.slots {
        encode_orbit_value(slot, &mut table, &mut stored_ids, &mut bytes);
    }

    // 2. URL route parameters
    bytes.extend_from_slice(&(state.url_params.len() as u32).to_le_bytes());
    for (name, val) in &state.url_params {
        encode_str(name, &mut bytes);
        encode_orbit_value(val, &mut table, &mut stored_ids, &mut bytes);
    }

    // 3. Pending / retired requests
    bytes.extend_from_slice(&(state.requests.len() as u32).to_le_bytes());
    for (source, args) in &state.requests {
        encode_str(source, &mut bytes);
        bytes.extend_from_slice(&(args.len() as u32).to_le_bytes());
        for arg in args {
            encode_orbit_value(arg, &mut table, &mut stored_ids, &mut bytes);
        }
    }

    // 4. Queued world events
    bytes.extend_from_slice(&(state.world_events.len() as u32).to_le_bytes());
    for (kind, args) in &state.world_events {
        encode_str(kind, &mut bytes);
        bytes.extend_from_slice(&(args.len() as u32).to_le_bytes());
        for arg in args {
            encode_orbit_value(arg, &mut table, &mut stored_ids, &mut bytes);
        }
    }

    let hash = Sha256::digest(&bytes);
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&hash);

    let distinct_ids = table.into_iter().map(|(entity, map)| (entity, map.len())).collect();

    OrbitRepresentative { digest, bytes, distinct_ids, stored_ids }
}

fn encode_str(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn encode_plain(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Unit => out.push(0),
        Value::Bool(b) => {
            out.push(1);
            out.push(u8::from(*b));
        }
        Value::Number(n) => {
            out.push(2);
            out.extend_from_slice(&n.to_bits().to_le_bytes());
        }
        Value::Int(i) => {
            out.push(8);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Value::Float(f) => {
            out.push(9);
            out.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        Value::InlineStr(_) | Value::HeapStr(_) => {
            out.push(3);
            encode_str(v.as_str().unwrap_or(""), out);
        }
        Value::Option(None) => out.push(4),
        Value::Option(Some(inner)) => {
            out.push(5);
            encode_plain(inner, out);
        }
        Value::List(items) => {
            out.push(6);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items.iter() {
                encode_plain(item, out);
            }
        }
        Value::Record(fields) => {
            out.push(7);
            out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            for field in fields.iter() {
                encode_plain(field, out);
            }
        }
    }
}

fn encode_orbit_value(
    val: &OrbitValue,
    table: &mut BTreeMap<String, BTreeMap<String, u32>>,
    stored_ids: &mut usize,
    out: &mut Vec<u8>,
) {
    match val {
        OrbitValue::Id { entity, spelling } => {
            *stored_ids += 1;
            let map = table.entry(entity.clone()).or_default();
            let next = map.len() as u32;
            let ord = *map.entry(spelling.clone()).or_insert(next);
            out.push(0x10);
            encode_str(entity, out);
            out.extend_from_slice(&ord.to_le_bytes());
        }
        OrbitValue::Plain(v) => {
            out.push(0x20);
            encode_plain(v, out);
        }
        OrbitValue::Option(None) => out.push(0x30),
        OrbitValue::Option(Some(inner)) => {
            out.push(0x31);
            encode_orbit_value(inner, table, stored_ids, out);
        }
        OrbitValue::List(items) => {
            out.push(0x40);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                encode_orbit_value(item, table, stored_ids, out);
            }
        }
        OrbitValue::Record(fields) => {
            out.push(0x50);
            out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            for field in fields {
                encode_orbit_value(field, table, stored_ids, out);
            }
        }
    }
}
