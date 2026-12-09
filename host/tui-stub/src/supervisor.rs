//! Dev live-reload supervisor (`exact-tui-build dev`, `LLP 1211.003` D1, D2, D5, D6, D8).
//!
//! Compiled strictly behind `#[cfg(all(unix, feature = "builder"))]`; zero code or
//! dependencies linked into shipping or dev `exact-tui-stub` binaries.

use crate::ipc::{ControlMsg, ReloadSocket};
use crate::reload::{OverlayMode, ReloadDiagnostic, ReloadPhase};
use exact_plan::Plan;
use ibex_compile::{CompileOptions, compile_source};
use ibex_standalone::bundler::{BundlerMode, StubProfile, compile_entry};
use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingPattern, Declaration, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustix::event::{PollFd, PollFlags, poll};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::IsTerminal;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{Duration, Instant, SystemTime};

const WAIT_MATCH_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_WATCH_FILES: usize = 2000;
const MAX_WATCH_DEPTH: usize = 6;

pub struct DevSupervisorOpts {
    pub contract_path: PathBuf,
    pub ts_entry: PathBuf,
    pub stub_path: PathBuf,
    pub mode: String,
    pub bundler: BundlerMode,
    pub minify: bool,
    pub emit_dts: Option<PathBuf>,
    pub debounce_ms: u64,
    pub auto_reload: bool,
    pub overlay: OverlayMode,
    pub watch: bool,
    pub extra_watch_paths: Vec<PathBuf>,
    pub kernels: Vec<(String, PathBuf)>,
    pub dev_args: Vec<String>,
}

/// Format the ambient `tui` + `tui.hot` TypeScript declarations for `--emit-dts`.
pub fn format_tui_dts(plan: &Plan) -> Result<String, String> {
    let mut dts = contract::typescript(plan)?;
    dts.push_str(
        "\nexport type RasterMode = \"sextant\" | \"halfblock\" | \"quadrant\" | \"braille\" | \"ascii\" | \"shape\" | \"mosaic\";\n\
         export type ScaleFit = \"contain\" | \"cover\" | \"stretch\";\n\
         export interface TerminalCapabilities {\n\
           colors: \"truecolor\" | \"256\" | \"16\" | \"mono\";\n\
           graphics: \"kitty\" | \"iterm\" | \"blocks\";\n\
           cellPxW: number;\n\
           cellPxH: number;\n\
           dark: boolean;\n\
         }\n\
         export interface SurfaceGeometry {\n\
           cols: number;\n\
           rows: number;\n\
           visible: boolean;\n\
           mountGen: number;\n\
         }\n\
         export interface PresentAck {\n\
           submittedGen: number;\n\
           presentedGen: number;\n\
           dropped: boolean;\n\
           lastFlushMs: number;\n\
         }\n\
         export interface TerminalSurfaceHandle {\n\
           geometry(): SurfaceGeometry;\n\
           presentPixels(width: number, height: number, data: Uint8Array, opts?: { format?: \"rgb24\" | \"rgba\"; mode?: RasterMode; fit?: ScaleFit; mountGen?: number }): PresentAck;\n\
           presentCells(cols: number, rows: number, cells: Uint8Array, opts?: { mountGen?: number }): PresentAck;\n\
           clear(): void;\n\
           onResize(cb: (geom: SurfaceGeometry) => void): () => void;\n\
           onFramePresented(cb: (ack: PresentAck) => void): () => void;\n\
         }\n\
         export type ReloadPhase = \"idle\" | \"compiling\" | \"staged\" | \"waiting_for_match\" | \"applying\" | \"error\";\n\
         export type OverlayMode = \"auto\" | \"errors-only\" | \"off\";\n\
         export interface ReloadDiagnostic {\n\
           file?: string;\n\
           line?: number;\n\
           column?: number;\n\
           id: string;\n\
           message: string;\n\
           fix?: string;\n\
         }\n\
         export interface ReloadStatus {\n\
           enabled: boolean;\n\
           generation: number;\n\
           autoReload: boolean;\n\
           overlay: OverlayMode;\n\
           phase: ReloadPhase;\n\
           pendingContract: boolean;\n\
           pendingTs: boolean;\n\
           canRollback: boolean;\n\
           reloadsInVm: number;\n\
           lastError: ReloadDiagnostic[] | null;\n\
         }\n\
         export interface ReloadResult {\n\
           ok: boolean;\n\
           generation: number;\n\
           rolledBack: boolean;\n\
           resetSlots: string[];\n\
           routeReset: boolean;\n\
           durationMs: number;\n\
           diagnostics: ReloadDiagnostic[];\n\
         }\n\
         export interface KernelOverrideStatus {\n\
           name: string;\n\
           mode: \"aot\" | \"vm\";\n\
           generation: number;\n\
           lastMs: number;\n\
           lastError: string | null;\n\
         }\n\
         export interface HotReloadApi {\n\
           readonly enabled: boolean;\n\
           readonly generation: number;\n\
           state<T>(key: string, init: () => T, migrate?: (prev: unknown) => T): T;\n\
           onCommit(cb: () => void): void;\n\
           dispose(cb: () => void): void;\n\
           status(): ReloadStatus;\n\
           onStatus(cb: (s: ReloadStatus) => void): () => void;\n\
           setAutoReload(enabled: boolean): void;\n\
           setOverlay(mode: OverlayMode): void;\n\
           apply(): Promise<ReloadResult>;\n\
           rollback(): Promise<ReloadResult>;\n\
           kernels(): KernelOverrideStatus[];\n\
           resetKernel(name: string): Promise<ReloadResult>;\n\
         }\n\
         export interface TuiServeOptions {\n\
           hostname?: string;\n\
           port?: number;\n\
           allowedOrigins?: string[];\n\
           allowedHosts?: string[];\n\
           allowAnyOrigin?: boolean;\n\
           maxConnections?: number;\n\
           maxRequestBodyBytes?: number;\n\
           maxBufferedBytes?: number;\n\
           onListen?(info: { hostname: string; port: number; url: string }): void;\n\
         }\n\
         export interface TuiUpgradeOptions {\n\
           ingressPolicy?: \"credit\" | \"latest-binary\";\n\
           maxPending?: number;\n\
           maxPayloadLength?: number;\n\
           maxOutboundBytes?: number;\n\
         }\n\
         export interface TuiServerWebSocket {\n\
           readonly readyState: number;\n\
           readonly remoteAddress: string;\n\
           onopen: (() => void) | null;\n\
           onmessage: ((ev: { data: string | Uint8Array }) => void) | null;\n\
           onclose: ((ev: { code: number; reason: string }) => void) | null;\n\
           onerror: ((ev: { message: string }) => void) | null;\n\
           send(data: string | Uint8Array): void;\n\
           close(code?: number, reason?: string): void;\n\
         }\n\
         export interface TuiServer {\n\
           readonly hostname: string;\n\
           readonly port: number;\n\
           readonly url: string;\n\
           stop(): void;\n\
         }\n\
         /** Ambient TUI bridge (LLP 1211.001 / LLP 1211.002 / LLP 1211.003). */\n\
         declare const tui: {\n\
           invalidate(source?: ResourceSource): void;\n\
           capabilities(): TerminalCapabilities;\n\
           onCapabilitiesChange(cb: (caps: TerminalCapabilities) => void): () => void;\n\
           surface(id: string): TerminalSurfaceHandle;\n\
           serve(opts: TuiServeOptions, handler: (req: Request) => Response | Promise<Response>): TuiServer;\n\
           upgradeWebSocket(req: Request, opts?: TuiUpgradeOptions): { socket: TuiServerWebSocket; response: Response };\n\
           hot: HotReloadApi;\n\
         };\n",
    );
    Ok(dts)
}

/// Atomically write the generated `.d.ts` file (write temp + rename) so editors/typecheckers
/// never observe a truncated file.
pub fn emit_dts_atomic(plan: &Plan, path: &Path) -> Result<(), String> {
    let dts = format_tui_dts(plan)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("d.ts.tmp.{}", process::id()));
    fs::write(&tmp, &dts).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!(
            "failed to rename {} -> {}: {e}",
            tmp.display(),
            path.display()
        )
    })
}

fn collect_binding_names(pat: &BindingPattern<'_>, out: &mut HashSet<String>) {
    match pat {
        BindingPattern::BindingIdentifier(id) => {
            out.insert(id.name.to_string());
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_binding_names(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => {
            collect_binding_names(&a.left, out);
        }
    }
}

fn resolve_relative_ts(base_dir: &Path, spec: &str) -> Option<PathBuf> {
    if !spec.starts_with('.') {
        return None;
    }
    let raw = base_dir.join(spec);
    if raw.is_file() {
        return Some(raw);
    }
    for ext in ["ts", "tsx", "js", "mjs", "cjs"] {
        let mut s = raw.as_os_str().to_os_string();
        s.push(".");
        s.push(ext);
        let cand = PathBuf::from(s);
        if cand.is_file() {
            return Some(cand);
        }
    }
    for idx in ["index.ts", "index.tsx", "index.js", "index.mjs"] {
        let cand = raw.join(idx);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn extract_ts_exports_rec(
    path: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    out: &mut HashSet<String>,
) -> bool {
    if depth > 4 {
        return true;
    }
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canon) {
        return true;
    }
    let Ok(src) = fs::read_to_string(path) else {
        return false;
    };
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &src, source_type).parse();
    if !parsed.diagnostics.is_empty() {
        return false;
    }
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ExportDeclaration(decl) => match &decl.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        out.insert(id.name.to_string());
                    }
                }
                Declaration::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        out.insert(id.name.to_string());
                    }
                }
                Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        collect_binding_names(&d.id, out);
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(decl) => {
                if !decl.export_kind.is_type() {
                    for spec in &decl.specifiers {
                        if !spec.export_kind.is_type() {
                            out.insert(spec.exported.name().to_string());
                        }
                    }
                }
            }
            Statement::ExportFromDeclaration(decl) => {
                if !decl.export_kind.is_type() {
                    for spec in &decl.specifiers {
                        if !spec.export_kind.is_type() {
                            out.insert(spec.exported.name().to_string());
                        }
                    }
                }
            }
            Statement::ExportAllDeclaration(decl) => {
                if let Some(exported) = &decl.exported {
                    out.insert(exported.name().to_string());
                } else if let Some(spec) = decl.source.value.as_str()
                    && let Some(target) = resolve_relative_ts(base_dir, spec)
                {
                    let _ = extract_ts_exports_rec(&target, depth + 1, visited, out);
                }
            }
            _ => {}
        }
    }
    true
}

/// Statically extract exported value names from a TS entry module via `oxc_parser`
/// so the supervisor can detect paired Contract+TS edits before sending a bundle.
pub fn extract_ts_exports(ts_entry: &Path) -> Option<HashSet<String>> {
    let mut visited = HashSet::new();
    let mut out = HashSet::new();
    extract_ts_exports_rec(ts_entry, 0, &mut visited, &mut out).then_some(out)
}

/// Return any non-runner-owned Contract source names missing from `ts_exports`.
pub fn missing_exports_for_plan(plan: &Plan, ts_exports: &HashSet<String>) -> Vec<String> {
    let mut missing = Vec::new();
    for src in &plan.sources {
        let name = plan.str(src.name);
        if exact_plan::runner_owned_source(name) {
            continue;
        }
        if !ts_exports.contains(name) {
            missing.push(name.to_string());
        }
    }
    missing
}

/// Statistically-cached SHA-256 file digester: checks `(mtime, len)` before reading or
/// hashing a file so steady-state idle scans perform zero file reads.
#[derive(Default)]
pub struct DigestCache {
    entries: HashMap<PathBuf, (Option<SystemTime>, u64, [u8; 32])>,
    hashes_computed: usize,
}

impl DigestCache {
    pub fn hashes_computed(&self) -> usize {
        self.hashes_computed
    }

    pub fn digest(&mut self, path: &Path) -> Option<[u8; 32]> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().ok();
        let len = meta.len();
        if let Some((prev_mtime, prev_len, prev_dig)) = self.entries.get(path)
            && *prev_mtime == mtime
            && *prev_len == len
        {
            return Some(*prev_dig);
        }
        let bytes = fs::read(path).ok()?;
        let mut h = Sha256::new();
        h.update(&bytes);
        let dig = h.finalize();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&dig);
        self.hashes_computed += 1;
        self.entries.insert(path.to_path_buf(), (mtime, len, arr));
        Some(arr)
    }
}

fn collect_ts_imports_rec(path: &Path, depth: usize, visited: &mut HashSet<PathBuf>) {
    if depth > 8 {
        return;
    }
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canon) {
        return;
    }
    let Ok(src) = fs::read_to_string(path) else {
        return;
    };
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &src, source_type).parse();
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    for stmt in &parsed.program.body {
        let spec: Option<&str> = match stmt {
            Statement::ImportDeclaration(d) => d.source.value.as_str(),
            Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
            Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
            _ => None,
        };
        if let Some(s) = spec
            && let Some(target) = resolve_relative_ts(base_dir, s)
        {
            collect_ts_imports_rec(&target, depth + 1, visited);
        }
    }
}

/// Discover transitive relative imports reachable from `ts_entry` (including sibling/parent
/// directories like `../shared/...`) so edits outside `ts_entry.parent()` trigger reloads.
pub fn collect_ts_import_files(ts_entry: &Path) -> Vec<PathBuf> {
    let mut visited = HashSet::new();
    collect_ts_imports_rec(ts_entry, 0, &mut visited);
    visited.into_iter().collect()
}

/// Hash the entry Contract file and every `.contract` file in its directory tree (up to depth 4).
pub fn scan_contract_digests(
    contract_path: &Path,
    extra_paths: &[PathBuf],
    cache: &mut DigestCache,
) -> BTreeMap<PathBuf, [u8; 32]> {
    let mut out = BTreeMap::new();
    if let Some(dig) = cache.digest(contract_path) {
        out.insert(contract_path.to_path_buf(), dig);
    }
    if let Some(dir) = contract_path.parent() {
        walk_contract_dir(dir, 0, cache, &mut out);
    }
    for p in extra_paths {
        if p.is_dir() {
            walk_contract_dir(p, 0, cache, &mut out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("contract")
            && let Some(dig) = cache.digest(p)
        {
            out.insert(p.clone(), dig);
        }
    }
    out
}

fn walk_contract_dir(
    dir: &Path,
    depth: usize,
    cache: &mut DigestCache,
    out: &mut BTreeMap<PathBuf, [u8; 32]>,
) {
    if depth > 4 || out.len() >= MAX_WATCH_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_WATCH_FILES {
            break;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if let Some(s) = entry.file_name().to_str()
                && should_skip_dir_name(s)
            {
                continue;
            }
            walk_contract_dir(&path, depth + 1, cache, out);
        } else if ft.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("contract")
            && let Some(dig) = cache.digest(&path)
        {
            out.insert(path, dig);
        }
    }
}

fn should_skip_dir_name(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "node_modules" | "dist" | "build" | ".next" | ".turbo"
    )
}

fn is_watched_ts_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with('.')
        || name.starts_with('#')
        || name.ends_with('~')
        || name.ends_with(".swp")
        || name.ends_with(".tmp")
        || name.ends_with(".d.ts")
    {
        return false;
    }
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "tsx" | "js" | "mjs" | "cjs" | "json")
    )
}

fn walk_ts_dir(
    dir: &Path,
    depth: usize,
    ignore: Option<&Path>,
    cache: &mut DigestCache,
    out: &mut BTreeMap<PathBuf, [u8; 32]>,
) {
    if depth > MAX_WATCH_DEPTH || out.len() >= MAX_WATCH_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_WATCH_FILES {
            break;
        }
        let path = entry.path();
        if let Some(ig) = ignore
            && path == ig
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            let name = entry.file_name();
            if let Some(s) = name.to_str()
                && should_skip_dir_name(s)
            {
                continue;
            }
            walk_ts_dir(&path, depth + 1, ignore, cache, out);
        } else if ft.is_file()
            && is_watched_ts_file(&path)
            && let Some(dig) = cache.digest(&path)
        {
            out.insert(path, dig);
        }
    }
}

/// Hash the TypeScript entry, transitive relative imports (including `../` siblings),
/// nearby source files, and any explicit `--watch` paths using `(mtime, len)` caching.
pub fn scan_ts_digests(
    ts_entry: &Path,
    import_files: &[PathBuf],
    extra_paths: &[PathBuf],
    ignore_dts: Option<&Path>,
    cache: &mut DigestCache,
) -> BTreeMap<PathBuf, [u8; 32]> {
    let mut out = BTreeMap::new();
    if let Some(dig) = cache.digest(ts_entry) {
        out.insert(ts_entry.to_path_buf(), dig);
    }
    for p in import_files {
        if ignore_dts.is_some_and(|ig| p == ig) {
            continue;
        }
        if let Some(dig) = cache.digest(p) {
            out.insert(p.clone(), dig);
        }
    }
    if let Some(dir) = ts_entry.parent() {
        walk_ts_dir(dir, 0, ignore_dts, cache, &mut out);
    }
    for p in extra_paths {
        if p.is_dir() {
            walk_ts_dir(p, 0, ignore_dts, cache, &mut out);
        } else if is_watched_ts_file(p)
            && ignore_dts.is_none_or(|ig| p != ig)
            && let Some(dig) = cache.digest(p)
        {
            out.insert(p.clone(), dig);
        }
    }
    out
}

fn compile_contract_diags(path: &Path) -> Result<(Plan, Vec<u8>), Vec<ReloadDiagnostic>> {
    match contract::compile_path_terminal(path) {
        Ok(plan) => {
            let bytes = plan.encode();
            Ok((plan, bytes))
        }
        Err(errs) => Err(errs
            .into_iter()
            .map(|e| {
                let file_path = e.file.as_deref().unwrap_or(path);
                ReloadDiagnostic {
                    file: Some(file_path.display().to_string()),
                    line: (e.span.line > 0).then_some(e.span.line),
                    column: (e.span.col > 0).then_some(e.span.col),
                    id: e.id,
                    message: e.message,
                    fix: None,
                }
            })
            .collect()),
    }
}

struct CompiledTs {
    ibc_bytes: Vec<u8>,
    required_profile: StubProfile,
    exports: Option<HashSet<String>>,
}

/// Compile an unmodified `.ibx.ts` kernel file directly to `.ibc` bytecode for live VM
/// override (`LLP 1211.004` D3). Does NOT prepend `declare function` (so `i32`/`u32`/`f64`/`idiv`
/// resolve to the checked `globalThis` prelude with exact 1-based line numbers).
pub fn compile_ibx_kernel(path: &Path) -> Result<Vec<u8>, Vec<ReloadDiagnostic>> {
    let src = fs::read_to_string(path).map_err(|e| {
        vec![ReloadDiagnostic {
            file: Some(path.display().to_string()),
            line: None,
            column: None,
            id: "kernel-read".into(),
            message: format!("failed to read {}: {e}", path.display()),
            fix: None,
        }]
    })?;
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &src, source_type).parse();
    for stmt in &parsed.program.body {
        if matches!(
            stmt,
            Statement::ImportDeclaration(_)
                | Statement::ExportAllDeclaration(_)
                | Statement::ExportFromDeclaration(_)
        ) {
            return Err(vec![ReloadDiagnostic {
                file: Some(path.display().to_string()),
                line: None,
                column: None,
                id: "kernel-import-unsupported".into(),
                message: "live `.ibx.ts` kernel overrides must be self-contained single files (no import/re-export statements)".into(),
                fix: Some("inline helper functions inside the `.ibx.ts` kernel file".into()),
            }]);
        }
    }
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "kernel.ibx.ts".to_string());
    compile_source(
        &src,
        &CompileOptions {
            filename,
            is_typescript: true,
            return_module_namespace: true,
            ..CompileOptions::default()
        },
    )
    .map_err(|e| {
        vec![ReloadDiagnostic {
            file: Some(path.display().to_string()),
            line: None,
            column: None,
            id: "kernel-compile".into(),
            message: format!("{e}"),
            fix: None,
        }]
    })
}

fn compile_ts_diags(
    ts_entry: &Path,
    minify: bool,
    bundler: BundlerMode,
) -> Result<CompiledTs, Vec<ReloadDiagnostic>> {
    match compile_entry(ts_entry, minify, bundler, true) {
        Ok(c) => {
            let exports = extract_ts_exports(ts_entry);
            Ok(CompiledTs {
                ibc_bytes: c.ibc_bytes,
                required_profile: c.required_profile,
                exports,
            })
        }
        Err(e) => Err(vec![ReloadDiagnostic {
            file: Some(ts_entry.display().to_string()),
            line: None,
            column: None,
            id: "ts-compile".into(),
            message: e,
            fix: None,
        }]),
    }
}

fn profile_str(p: StubProfile) -> &'static str {
    match p {
        StubProfile::Sqlite => "sqlite",
        StubProfile::Net => "net",
        _ => "crypto",
    }
}

fn profile_rank(p: &str) -> u8 {
    match p {
        "sqlite" => 3,
        "net" => 2,
        _ => 1,
    }
}

fn print_initial_errors(diags: &[ReloadDiagnostic]) {
    eprintln!("exact-tui-build dev: initial compile failed:");
    for d in diags {
        eprintln!("  {}", d.format_one_line());
    }
}

/// Run the live-reloading dev supervisor until the child `exact-tui-stub` exits.
pub fn run_dev_supervisor(opts: DevSupervisorOpts) -> i32 {
    let is_tty = std::io::stdout().is_terminal();
    let ignore_dts = opts.emit_dts.as_deref();

    // 1. Initial compile (wait in cooked mode on TTY if initial source has errors).
    let mut digest_cache = DigestCache::default();
    let mut ts_import_files = collect_ts_import_files(&opts.ts_entry);
    let kernel_path_set: HashSet<PathBuf> = opts
        .kernels
        .iter()
        .map(|(_, p)| fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
        .collect();
    let mut last_kernel_digests: HashMap<String, Option<[u8; 32]>> = opts
        .kernels
        .iter()
        .map(|(name, p)| (name.clone(), digest_cache.digest(p)))
        .collect();
    let mut kernel_dirty_since: HashMap<String, Instant> = HashMap::new();
    let mut last_contract_digests = scan_contract_digests(
        &opts.contract_path,
        &opts.extra_watch_paths,
        &mut digest_cache,
    );
    let mut last_ts_digests = scan_ts_digests(
        &opts.ts_entry,
        &ts_import_files,
        &opts.extra_watch_paths,
        ignore_dts,
        &mut digest_cache,
    );
    last_ts_digests.retain(|p, _| {
        let canon = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        !kernel_path_set.contains(&canon)
    });

    let (mut active_plan, initial_plan_bytes, mut active_exports, initial_ibc_bytes) = loop {
        let mut errs = Vec::new();
        let c_res = compile_contract_diags(&opts.contract_path);
        let t_res = compile_ts_diags(&opts.ts_entry, opts.minify, opts.bundler);
        match (c_res, t_res) {
            (Ok((plan, p_bytes)), Ok(ts)) => {
                ts_import_files = collect_ts_import_files(&opts.ts_entry);
                if let Some(ref dts_path) = opts.emit_dts {
                    let _ = emit_dts_atomic(&plan, dts_path);
                }
                break (plan, p_bytes, ts.exports, ts.ibc_bytes);
            }
            (c, t) => {
                if let Err(e) = c {
                    errs.extend(e);
                }
                if let Err(e) = t {
                    errs.extend(e);
                }
                print_initial_errors(&errs);
                if !is_tty || !opts.watch {
                    return 1;
                }
                eprintln!("exact-tui-build dev: watching for fixes (Ctrl-C to exit)...");
                loop {
                    std::thread::sleep(Duration::from_millis(opts.debounce_ms.max(40)));
                    let nc = scan_contract_digests(
                        &opts.contract_path,
                        &opts.extra_watch_paths,
                        &mut digest_cache,
                    );
                    let nt = scan_ts_digests(
                        &opts.ts_entry,
                        &ts_import_files,
                        &opts.extra_watch_paths,
                        ignore_dts,
                        &mut digest_cache,
                    );
                    if nc != last_contract_digests || nt != last_ts_digests {
                        last_contract_digests = nc;
                        last_ts_digests = nt;
                        break;
                    }
                }
            }
        }
    };

    // 2. Write initial boot artifacts to a per-session temp directory.
    let tmp_dir = env::temp_dir().join(format!("exact-tui-dev-{}", process::id()));
    let _ = fs::create_dir_all(&tmp_dir);
    let tmp_plan = tmp_dir.join("terminal.plan");
    let tmp_ibc = tmp_dir.join("app.ibc");
    if let Err(e) = fs::write(&tmp_plan, &initial_plan_bytes)
        .and_then(|()| fs::write(&tmp_ibc, &initial_ibc_bytes))
    {
        eprintln!("exact-tui-build dev: failed to write temp artifacts: {e}");
        let _ = fs::remove_dir_all(&tmp_dir);
        return 1;
    }

    // 3. If `--no-watch` was passed, run stub directly with no control socket.
    if !opts.watch {
        let status = Command::new(&opts.stub_path)
            .arg("--mode")
            .arg(&opts.mode)
            .arg(&tmp_plan)
            .arg(&tmp_ibc)
            .args(&opts.dev_args)
            .status();
        let _ = fs::remove_dir_all(&tmp_dir);
        return match status {
            Ok(s) => s.code().unwrap_or(1),
            Err(e) => {
                eprintln!(
                    "exact-tui-build dev: failed to launch {}: {e}",
                    opts.stub_path.display()
                );
                1
            }
        };
    }

    // 4. Create inherited Unix `socketpair` (portable macOS/Linux: clear FD_CLOEXEC only on child fd).
    let (parent_stream, child_stream) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("exact-tui-build dev: socketpair failed: {e}");
            let _ = fs::remove_dir_all(&tmp_dir);
            return 1;
        }
    };
    let mut sock = match ReloadSocket::from_stream(parent_stream) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("exact-tui-build dev: configure control socket failed: {e}");
            let _ = fs::remove_dir_all(&tmp_dir);
            return 1;
        }
    };
    let child_fd = child_stream.as_raw_fd();

    let mut cmd = Command::new(&opts.stub_path);
    cmd.arg("--mode")
        .arg(&opts.mode)
        .arg("--reload-fd")
        .arg(child_fd.to_string())
        .arg("--reload")
        .arg(if opts.auto_reload { "auto" } else { "manual" })
        .arg("--overlay")
        .arg(opts.overlay.as_str())
        .arg(&tmp_plan)
        .arg(&tmp_ibc)
        .args(&opts.dev_args);

    unsafe {
        cmd.pre_exec(move || {
            let flags = libc::fcntl(child_fd, libc::F_GETFD);
            if flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(child_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "exact-tui-build dev: failed to launch {}: {e}",
                opts.stub_path.display()
            );
            let _ = fs::remove_dir_all(&tmp_dir);
            return 1;
        }
    };
    // Close our copy of the child's end immediately so EOF is observed if child exits.
    drop(child_stream);

    // Supervisor owns zero TTY output from here until child exits!
    let mut stub_profile = "crypto".to_string();
    let mut auto_reload = opts.auto_reload;
    let mut seq: u64 = 0;

    let mut contract_dirty_since: Option<Instant> = None;
    let mut ts_dirty_since: Option<Instant> = None;
    let mut staged_plan: Option<(Plan, Vec<u8>)> = None;
    let mut staged_ibc: Option<(Vec<u8>, StubProfile, Option<HashSet<String>>)> = None;
    let mut contract_errors: Vec<ReloadDiagnostic> = Vec::new();
    let mut ts_errors: Vec<ReloadDiagnostic> = Vec::new();
    let mut waiting_match_since: Option<Instant> = None;
    let mut waiting_promoted_error = false;
    let mut last_sent_staged_status = false;

    let debounce = Duration::from_millis(opts.debounce_ms.max(20));

    let exit_code = loop {
        // Check child exit first.
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(0),
            Ok(None) => {}
            Err(_) => break 1,
        }

        // Poll control socket with short timeout so watcher scans stay responsive.
        if !sock.is_closed() {
            let raw = sock.raw_fd();
            let fd = unsafe { BorrowedFd::borrow_raw(raw) };
            let flags = if sock.has_pending_write() {
                PollFlags::IN | PollFlags::OUT
            } else {
                PollFlags::IN
            };
            let mut pfds = [PollFd::new(&fd, flags)];
            let ts = rustix::event::Timespec {
                tv_sec: 0,
                tv_nsec: 35_000_000,
            };
            if let Ok(n) = poll(&mut pfds, Some(&ts))
                && n > 0
            {
                let rev = pfds[0].revents();
                if rev.contains(PollFlags::OUT) {
                    let _ = sock.flush_writes();
                }
                if rev.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR) {
                    for msg in sock.poll_read() {
                        match msg {
                            ControlMsg::Hello {
                                profile,
                                auto_reload: ar,
                                ..
                            } => {
                                stub_profile = profile;
                                auto_reload = ar;
                            }
                            ControlMsg::SetAutoReload { enabled } => {
                                auto_reload = enabled;
                                last_sent_staged_status = false;
                            }
                            ControlMsg::RequestReload { .. } => {
                                // Force immediate apply of any staged bundle, or settle immediately.
                                let has_staged = staged_plan.is_some() || staged_ibc.is_some();
                                let mut all_errs = contract_errors.clone();
                                all_errs.extend(ts_errors.clone());
                                if !all_errs.is_empty() {
                                    sock.send(&ControlMsg::Status {
                                        phase: ReloadPhase::Error,
                                        pending_contract: staged_plan.is_some(),
                                        pending_ts: staged_ibc.is_some(),
                                        diagnostics: all_errs,
                                    });
                                } else if has_staged {
                                    seq += 1;
                                    let p_bytes = staged_plan.take().map(|(p, b)| {
                                        active_plan = p;
                                        b
                                    });
                                    let (i_bytes, req_prof) = match staged_ibc.take() {
                                        Some((ib, prof, exps)) => {
                                            active_exports = exps;
                                            (Some(ib), profile_str(prof).to_string())
                                        }
                                        None => (None, "crypto".to_string()),
                                    };
                                    waiting_match_since = None;
                                    waiting_promoted_error = false;
                                    last_sent_staged_status = false;
                                    sock.send(&ControlMsg::ReloadBundle {
                                        seq,
                                        required_profile: req_prof,
                                        plan_bytes: p_bytes,
                                        ibc_bytes: i_bytes,
                                    });
                                } else {
                                    sock.send(&ControlMsg::Status {
                                        phase: ReloadPhase::Idle,
                                        pending_contract: false,
                                        pending_ts: false,
                                        diagnostics: Vec::new(),
                                    });
                                }
                            }
                            ControlMsg::ReloadAck { .. } => {}
                            _ => {}
                        }
                    }
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(30));
        }

        // Scan workspace digests for Contract & TS changes (stat-cached: 0 file reads at idle).
        let now = Instant::now();
        let cur_contract = scan_contract_digests(
            &opts.contract_path,
            &opts.extra_watch_paths,
            &mut digest_cache,
        );
        if cur_contract != last_contract_digests {
            last_contract_digests = cur_contract;
            contract_dirty_since = Some(now);
        }
        let mut cur_ts = scan_ts_digests(
            &opts.ts_entry,
            &ts_import_files,
            &opts.extra_watch_paths,
            ignore_dts,
            &mut digest_cache,
        );
        if !kernel_path_set.is_empty() {
            cur_ts.retain(|p, _| {
                let canon = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                !kernel_path_set.contains(&canon)
            });
        }
        if cur_ts != last_ts_digests {
            last_ts_digests = cur_ts;
            ts_dirty_since = Some(now);
        }

        // Independent stat-cached watcher for `--kernel <name>=<path.ibx.ts>` overrides
        // (compile errors in a kernel never block Contract/TS reloads, `LLP 1211.004` D3).
        for (kname, kpath) in &opts.kernels {
            let cur_dig = digest_cache.digest(kpath);
            if last_kernel_digests.get(kname).copied().flatten() != cur_dig {
                last_kernel_digests.insert(kname.clone(), cur_dig);
                kernel_dirty_since.insert(kname.clone(), now);
            }
            if kernel_dirty_since
                .get(kname)
                .is_some_and(|t| now.duration_since(*t) >= debounce)
            {
                kernel_dirty_since.remove(kname);
                match compile_ibx_kernel(kpath) {
                    Ok(ibc_bytes) => {
                        seq += 1;
                        sock.send(&ControlMsg::KernelOverride {
                            seq,
                            name: kname.clone(),
                            ibc_bytes,
                        });
                    }
                    Err(diagnostics) => {
                        sock.send(&ControlMsg::KernelStatus {
                            name: kname.clone(),
                            diagnostics,
                        });
                    }
                }
            }
        }

        let contract_ready =
            contract_dirty_since.is_some_and(|t| now.duration_since(t) >= debounce);
        let ts_ready = ts_dirty_since.is_some_and(|t| now.duration_since(t) >= debounce);

        if contract_ready || ts_ready {
            sock.send(&ControlMsg::Status {
                phase: ReloadPhase::Compiling,
                pending_contract: staged_plan.is_some() || contract_ready,
                pending_ts: staged_ibc.is_some() || ts_ready,
                diagnostics: Vec::new(),
            });
            last_sent_staged_status = false;
        }

        if contract_ready {
            contract_dirty_since = None;
            match compile_contract_diags(&opts.contract_path) {
                Ok((plan, bytes)) => {
                    contract_errors.clear();
                    if let Some(ref dts_path) = opts.emit_dts
                        && emit_dts_atomic(&plan, dts_path).is_ok()
                    {
                        sock.send(&ControlMsg::DtsUpdated {
                            path: dts_path.display().to_string(),
                        });
                    }
                    staged_plan = Some((plan, bytes));
                    waiting_match_since = None;
                    waiting_promoted_error = false;
                }
                Err(errs) => {
                    contract_errors = errs;
                }
            }
        }

        if ts_ready {
            ts_dirty_since = None;
            ts_import_files = collect_ts_import_files(&opts.ts_entry);
            match compile_ts_diags(&opts.ts_entry, opts.minify, opts.bundler) {
                Ok(compiled) => {
                    let req = profile_str(compiled.required_profile);
                    if profile_rank(&stub_profile) < profile_rank(req) {
                        ts_errors = vec![ReloadDiagnostic {
                            file: Some(opts.ts_entry.display().to_string()),
                            line: None,
                            column: None,
                            id: "profile-mismatch".into(),
                            message: format!(
                                "new import requires `{req}` profile, but running stub has `{stub_profile}`"
                            ),
                            fix: Some("restart dev session with `--profile net`".into()),
                        }];
                    } else {
                        ts_errors.clear();
                        staged_ibc = Some((
                            compiled.ibc_bytes,
                            compiled.required_profile,
                            compiled.exports,
                        ));
                        waiting_match_since = None;
                        waiting_promoted_error = false;
                    }
                }
                Err(errs) => {
                    ts_errors = errs;
                }
            }
        }

        // Report compile errors if any occurred in this cycle.
        if (contract_ready || ts_ready) && (!contract_errors.is_empty() || !ts_errors.is_empty()) {
            let mut diags = contract_errors.clone();
            diags.extend(ts_errors.clone());
            sock.send(&ControlMsg::Status {
                phase: ReloadPhase::Error,
                pending_contract: staged_plan.is_some(),
                pending_ts: staged_ibc.is_some(),
                diagnostics: diags,
            });
            continue;
        }

        // Decide whether staged artifacts can be dispatched as a ReloadBundle.
        let has_staged = staged_plan.is_some() || staged_ibc.is_some();
        if has_staged && contract_errors.is_empty() && ts_errors.is_empty() {
            let eff_plan = staged_plan.as_ref().map(|(p, _)| p).unwrap_or(&active_plan);
            let eff_exports = staged_ibc
                .as_ref()
                .map(|(_, _, exps)| exps.as_ref())
                .unwrap_or(active_exports.as_ref());

            let missing = eff_exports
                .map(|exps| missing_exports_for_plan(eff_plan, exps))
                .unwrap_or_default();

            if !missing.is_empty() {
                if waiting_match_since.is_none() {
                    waiting_match_since = Some(now);
                    waiting_promoted_error = false;
                    sock.send(&ControlMsg::Status {
                        phase: ReloadPhase::WaitingForMatch,
                        pending_contract: staged_plan.is_some(),
                        pending_ts: staged_ibc.is_some(),
                        diagnostics: Vec::new(),
                    });
                } else if !waiting_promoted_error
                    && waiting_match_since
                        .is_some_and(|t| now.duration_since(t) >= WAIT_MATCH_TIMEOUT)
                {
                    waiting_promoted_error = true;
                    let diags = missing
                        .into_iter()
                        .map(|name| ReloadDiagnostic {
                            file: Some(opts.ts_entry.display().to_string()),
                            line: None,
                            column: None,
                            id: "missing-export".into(),
                            message: format!(
                                "Contract expects TS export `{name}`, which is missing after 5s"
                            ),
                            fix: Some(format!(
                                "export function {name}(...) in {}",
                                opts.ts_entry.display()
                            )),
                        })
                        .collect();
                    sock.send(&ControlMsg::Status {
                        phase: ReloadPhase::Error,
                        pending_contract: staged_plan.is_some(),
                        pending_ts: staged_ibc.is_some(),
                        diagnostics: diags,
                    });
                }
            } else if !auto_reload {
                if !last_sent_staged_status {
                    last_sent_staged_status = true;
                    sock.send(&ControlMsg::Status {
                        phase: ReloadPhase::Staged,
                        pending_contract: staged_plan.is_some(),
                        pending_ts: staged_ibc.is_some(),
                        diagnostics: Vec::new(),
                    });
                }
            } else {
                seq += 1;
                let p_bytes = staged_plan.take().map(|(p, b)| {
                    active_plan = p;
                    b
                });
                let (i_bytes, req_prof) = match staged_ibc.take() {
                    Some((ib, prof, exps)) => {
                        active_exports = exps;
                        (Some(ib), profile_str(prof).to_string())
                    }
                    None => (None, "crypto".to_string()),
                };
                waiting_match_since = None;
                waiting_promoted_error = false;
                last_sent_staged_status = false;
                sock.send(&ControlMsg::ReloadBundle {
                    seq,
                    required_profile: req_prof,
                    plan_bytes: p_bytes,
                    ibc_bytes: i_bytes,
                });
            }
        }
    };

    let _ = fs::remove_dir_all(&tmp_dir);
    exit_code
}
