// An app's Rust data source as a standalone logic module (LLP 1029.000,
// ABI 12) for the JS runtime, when the app declares none of its own: a
// generated crate exporting the same DataSource the web build bakes with
// (`contract::bake` or `exact_js_bake::build_mixed_with` in web/build.rs).
// usage: bun host/web-js/module.mjs <app> [--out <dir>] → <dir>/app.module.wasm
//        bun host/web-js/module.mjs --prebuild: what every app's web build
//        shares (the compiler, the leaf modules), compiled and kept for the
//        machine, so no app's first build compiles them.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
// Also for its PATH: the pinned binaryen (and Cargo) as every web build has
// them, so a prebuild optimizes and keeps what an app's build would.
import { WEB_STD, WEB_SIZE, WEB_TOOLCHAIN, wasmRemapFlags, webToolchainEnv } from '../../tools/browser/app.mjs';
import { withHostDeployment } from '../../tools/browser/filesystem.mjs';
import { replaceBuild } from '../web/serve.mjs';
import { keptProducts } from '../../tools/browser/kept.mjs';
import { RustMissing, fromSet, fromSets, fetchedAllowed, launch, rustMissing } from '../../tools/browser/tools.mjs';
import { EXE, tool } from '../../tools/browser/paths.mjs';
export { EXE };
import { BINARYEN_DOWNLOAD } from '../web/stages.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../..');
// The web toolchain's size build (tools/browser/app.mjs WEB_TOOLCHAIN): std built
// for size, panics abort without text, and no path of this machine or
// checkout in the bytes (`wasmRemapFlags`, as every web-profile wasm build).
// Asked of rustc once, when a module is built.
const WEB = WEB_TOOLCHAIN;
let wasmFlags;
const WASM_FLAGS = () => (wasmFlags ??= [...WEB_STD, ...wasmRemapFlags(null, WEB)]);
// A wasm link's flags: the toolchain is checked once first, so a machine that
// cannot link is refused with its install command (tools/browser/cargo-check.mjs).
let linkChecked = false;
const LINK_FLAGS = () => { if (!linkChecked) { webToolchainEnv(process.env, { linksWasm: true }); linkChecked = true; } return WASM_FLAGS(); };
// What those flags say apart from this checkout's path, for a kept module's group.
const WASM_FLAGS_KEY = () => WASM_FLAGS().map(f => f.replaceAll(root, '.'));
// Under this checkout's own target/ (AGENTS.md: never another checkout's):
// a module built from one worktree's sources is never another's.
const TARGET_DIR = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : resolve(root, 'target');
const MODULES = resolve(TARGET_DIR, 'web-js-modules');
const TARGET = resolve(MODULES, 'target');
// A leaf module's own target directory: the leaves build at once, and one
// Cargo holds a target directory's lock for the whole of its build.
const leafTarget = (name) => resolve(MODULES, `target-${name}`);

// A leaf module, and the compiler, hold nothing of an app: one some checkout
// of this machine compiled from these bytes is taken (tools/browser/kept.mjs,
// `~/.cache/exact/web-modules`), and one compiled here is kept. A production
// build takes one too: a leaf is built at the same release profile either way,
// and an entry is taken only for the same bytes of every input.
const kept = keptProducts({ root, cache: 'web-modules', env: process.env, skip: [TARGET_DIR], label: 'web-js' });
// A leaf is kept as `wasm-opt` left it: which one ran is part of what it is.
let wasmOpt;
const WASM_OPT = () => (wasmOpt ??= spawnSync('wasm-opt', ['--version'], { encoding: 'utf8' }).stdout ?? null);
// What a prebuild left in the cache, by product: whether it is kept for these sources.
const held = new Map();

// `wasm-opt -Oz` from `input` to `output`, or, when binaryen is missing or
// fails, `input` copied there unoptimized and said so, as host/web/build.mjs
// does: a missing tool is named, never left for a later ENOENT to report.
const unoptimized = new Set();
const OPT = ['-Oz', '--enable-bulk-memory', '--enable-nontrapping-float-to-int', '--enable-sign-ext', '--enable-mutable-globals'];
function optimized(opt, input, output, label) {
  if (opt.status === 0) return output;
  // Not optimized: a leaf is not kept for other checkouts (`buildLeaf`).
  unoptimized.add(output);
  if (input !== output) cpSync(input, output);
  process.stderr.write(`${label}: ${opt.error?.code === 'ENOENT' ? `wasm-opt not on PATH (binaryen: brew install binaryen, or ${BINARYEN_DOWNLOAD})` : `wasm-opt failed: ${(opt.stderr ?? '').trim().split('\n').at(-1)}`}; unoptimized\n`);
  return output;
}
function optimize(input, output, label) {
  return optimized(spawnSync('wasm-opt', [...OPT, input, '-o', output], { stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' }), input, output, label);
}
/** `spawnSync`'s answer, without blocking: `{ status, error, stderr }`. */
function run(cmd, args, options, capture = false) {
  return new Promise(done => {
    const child = spawn(cmd, args, { ...options, stdio: capture ? ['ignore', 'ignore', 'pipe'] : ['ignore', 'inherit', 'inherit'] });
    let stderr = '';
    child.stderr?.on('data', d => { stderr += d; });
    child.on('error', error => done({ status: null, error, stderr }));
    child.on('close', status => done({ status, stderr }));
  });
}
const optimizeAsync = async (input, output, label) => optimized(await run('wasm-opt', [...OPT, input, '-o', output], {}, true), input, output, label);
// Every build of this checkout that uses a module copies it from here, and
// builds run at once (conformance's --jobs), while a module taken from the
// machine's cache is copied here again at each build. So a module is written
// beside its place by `write` and renamed onto it: a reader copies the old
// bytes or the new, never a file still being written (a page got an empty
// motion.wasm, had no motion engine, and its drags did nothing).
function replace(path, write) {
  const temp = `${path}.${process.pid}.tmp`, clean = () => rmSync(temp, { force: true });
  const land = (value) => { try { renameSync(temp, path); return value; } finally { clean(); } };
  let written;
  try { written = write(temp); } catch (error) { clean(); throw error; }
  return written instanceof Promise ? written.then(land, (error) => { clean(); throw error; }) : land(written);
}
const cargoWasmArgs = (manifest) => [`+${WEB}`, 'build', '--release', '--target', 'wasm32-unknown-unknown', '--manifest-path', manifest, ...LINK_FLAGS()];
function cargoWasm(manifest) {
  return spawnSync('cargo', cargoWasmArgs(manifest), { stdio: ['ignore', 'inherit', 'inherit'], env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
}
/** The dep-info Cargo writes beside binary `product`: `<name>.d`, beside
 * `<name>` or `<name>.exe` alike. */
export const depInfoOf = (product) => product.replace(/\.exe$/i, '') + '.d';
/** The package directory of a source a dep-info lists: the path before its
 * last `src` component, by either separator. null outside one. */
export function crateDir(file) {
  const at = Math.max(file.lastIndexOf('/src/'), file.lastIndexOf('\\src\\'));
  return at < 0 ? null : file.slice(0, at);
}
/** The build script directory (`…/build/<package>-<hash>`) of a file a
 * dep-info lists under its `out/`, by either separator. null for others. */
export const buildScriptDir = (file) => /^(.*[\\/]build[\\/][^\\/]+(?:[\\/][0-9a-f]+)?)[\\/]out[\\/]/.exec(file)?.[1] ?? null;
/** Whether `product` is newer than everything Cargo's dep-info `dep` says
 * it was built from, and than what the build scripts behind it declared
 * (`cargo:rerun-if-changed`, beside each `out/` it read). An unchanged
 * module then skips Cargo, whose no-op check under `-Zbuild-std` costs
 * about a second an edit (LLP 1071 §7, the dev loop). */
export function fresh(product, dep, also = []) {
  try {
    const built = statSync(product).mtimeMs, text = readFileSync(dep, 'utf8');
    const files = text.slice(text.indexOf(': ') + 2).trim().split(/(?<!\\)\s+/).map(f => f.replace(/\\ /g, ' '));
    // A build script's relative paths are its package's: the package is
    // found by name among the crate roots the dep-info lists.
    const roots = new Map();
    for (const f of files) {
      const dir = crateDir(f);
      if (dir && !roots.has(dir)) roots.set(dir, /^name\s*=\s*"([^"]+)"/m.exec(readFileSync(resolve(dir, 'Cargo.toml'), 'utf8'))?.[1]);
    }
    const byName = new Map([...roots].map(([dir, name]) => [name, dir]));
    for (const o of new Set(files.map(buildScriptDir).filter(Boolean))) {
      const name = /[\\/]build[\\/](.+?)(?:-|[\\/])[0-9a-f]+$/.exec(o)?.[1];
      const dir = byName.get(name);
      if (!dir) return false;
      const output = existsSync(resolve(o, 'run/stdout')) ? resolve(o, 'run/stdout') : resolve(o, 'output');
      for (const m of readFileSync(output, 'utf8').matchAll(/^cargo:(?::)?rerun-if-changed=(.+)$/gm)) files.push(resolve(dir, m[1]));
    }
    // A directory is watched whole, as Cargo scans one.
    const newer = f => { const st = statSync(f); return st.mtimeMs > built || (st.isDirectory() && readdirSync(f).some(n => newer(resolve(f, n)))); };
    return ![...files, ...also].some(newer);
  } catch { return false; }
}
/** Write `text` to `path` only when it differs: an unchanged generated
 * crate keeps its mtime, so `fresh` holds. */
const keep = (path, text) => { if (!existsSync(path) || readFileSync(path, 'utf8') !== text) writeFileSync(path, text); };
/** A generated crate's `Cargo.lock`: the workspace's, again whenever the
 * workspace's changes, so it builds the versions the workspace pins (and
 * that a kept module's group names). */
function lockFrom(crate) {
  const lock = readFileSync(resolve(root, 'Cargo.lock')), from = resolve(crate, 'Cargo.lock.from'), id = createHash('sha256').update(lock).digest('hex');
  if (existsSync(resolve(crate, 'Cargo.lock')) && existsSync(from) && readFileSync(from, 'utf8') === id) return;
  writeFileSync(resolve(crate, 'Cargo.lock'), lock);
  writeFileSync(from, id);
}
/** Cargo's module at `wasm`, optimized to `<out>/app.module.wasm` unless
 * that is still newer than everything the module was built from. */
function module(manifest, name, out, label) {
  const wasm = resolve(TARGET, 'wasm32-unknown-unknown/release', `${name}.wasm`), done = resolve(out, 'app.module.wasm');
  mkdirSync(out, { recursive: true });
  if (fresh(done, wasm.replace(/\.wasm$/, '.d'), [manifest])) return done;
  if (cargoWasm(manifest).status !== 0) throw new Error(`${label} did not build`);
  replace(done, (temp) => optimize(wasm, temp, 'module'));
  return done;
}

/** Rust's string and character literals, to blank before reading a call's structure (a `,` or `)` in one splits
 * nothing). A lifetime (`'a`) has no closing quote and is left. Raw strings are not read. */
const QUOTED = /"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'/g;
const blank = (text) => text.replace(QUOTED, (s) => ' '.repeat(s.length));

/** The top-level arguments of the call whose `(` ends at `start` in `build`, each as written and trimmed, and the
 * index of its closing `)` (`{ args, end }`), or null when the call is not closed. `code` is `build` with its literals
 * blanked, index for index. A comma before the `)` (rustfmt's, when it breaks a call across lines) ends no argument. */
function callArguments(build, code, start) {
  const args = [];
  let depth = 0, from = start;
  for (const token of code.slice(start).matchAll(/[()[\]{},]/g)) {
    const c = token[0], at = start + token.index;
    if ((c === ',' || c === ')') && depth === 0) {
      const text = build.slice(from, at).trim();
      if (c === ',' || text) args.push(text);
      if (c === ')') return { args, end: at };
      from = at + 1;
    } else if ('([{'.includes(c)) depth++;
    else if (')]}'.includes(c)) depth--;
  }
  return null;
}

/** A Rust literal the generated module can copy: a number (with `_`, a fraction, an exponent, a type suffix), a
 * string, a character or a boolean. */
const LITERAL = /^(?:-?\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d[\d_]*)?(?:[iuf](?:8|16|32|64|128|size))?|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|true|false)$/;

/** A source the generated module can copy, `{ ty, expr }`, or null: a crate path to a type's value (a unit struct),
 * or `Type::new(…)`, `Type::default()` or a tuple struct `Type(…)` whose arguments are literals, since the module
 * has none of build.rs's `use`s and locals. Another function may make a source for the bake alone (one that answers
 * nothing at build), not the one the app runs. `ty`, the type `export!` names, must be crate-qualified and
 * capitalised, not a constant's capitals. The call must be the whole expression: `Type::new(1).with(2)` would lose
 * its `.with(2)`. */
export function copyableSource(text) {
  const m = /^((?:[A-Za-z_]\w*\s*::\s*)+[A-Za-z_]\w*)\s*([\s\S]*)$/.exec(text.trim());
  if (!m) return null;
  const path = m[1].replace(/\s+/g, ''), rest = m[2];
  let args = [];
  if (rest) {
    if (!rest.startsWith('(')) return null;
    const call = callArguments(rest, blank(rest), 1);
    if (!call || call.end !== rest.length - 1 || !call.args.every((a) => LITERAL.test(a))) return null;
    args = call.args;
  }
  const segments = path.split('::'), method = rest && /^[a-z_]/.test(segments.at(-1));
  // Only the constructors that make the source the app runs: a bake's own (`Type::for_bake()`) may answer nothing.
  if (method && !['new', 'default'].includes(segments.at(-1))) return null;
  const ty = method ? segments.slice(0, -1) : segments;
  if (ty.length < 2 || !/^[A-Z]/.test(ty.at(-1)) || /^[A-Z][A-Z0-9_]+$/.test(ty.at(-1))) return null;
  return { ty: ty.join('::'), expr: rest ? `${path}(${args.join(', ')})` : path };
}

/** The Rust source selected by a web bake, before generating its ABI crate: the second argument of
 * `contract::bake(…)`, or the third of `exact_js_bake::build_mixed_with(…)` (written `&<source>`), as
 * `{ call, ty, expr }` with `ty` and `expr` undefined when the module cannot copy it (`copyableSource`). */
export function bakedRustSource(dir) {
  const path = resolve(dir, 'web/build.rs');
  if (!existsSync(path)) return null;
  // Comments blanked; literals kept, a character's quote (`'"'`) opening no string.
  const build = readFileSync(path, 'utf8').replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'/g, m => /^["']/.test(m) ? m : ' '.repeat(m.length));
  const code = blank(build);
  const mixed = /exact_js_bake::build_mixed_with\s*\(/.exec(code), bake = /contract::bake\s*\(/.exec(code);
  const call = mixed ?? bake;
  if (!call) return null;
  const args = callArguments(build, code, call.index + call[0].length)?.args ?? [];
  const written = mixed ? /^&\s*([\s\S]+)$/.exec(args[2] ?? '')?.[1] : args[1];
  const source = written === undefined ? null : copyableSource(written);
  return { call: mixed ? 'exact_js_bake::build_mixed_with' : 'contract::bake', ty: source?.ty, expr: source?.expr };
}

export function buildModule(app, out = resolve(MODULES, app), draw = false, dir = resolve(root, 'apps', app),
  manifest = JSON.parse(readFileSync(resolve(dir, 'app.json'), 'utf8'))) {
  const ownPackage = manifest.rust?.module?.package;
  if (ownPackage) return ownModule(app, out, dir, ownPackage);
  const source = bakedRustSource(dir), expr = source?.expr;
  // The source is copied as written into a generated crate whose one dependency is the data crate, where build.rs's
  // `use`s and locals are not. A call it cannot copy, outside comments and strings, is named rather than taken for none.
  if (!expr && source?.call === 'contract::bake') {
    throw new Error(`${app}: ${resolve(dir, 'web/build.rs')} passes contract::bake a source the web build does not copy into the module it generates. It copies a path to the data crate's source (\`<data crate>::<Type>\`), or its \`::default()\` or \`::new(…)\` whose arguments are literals (\`<data crate>::<Type>::new(true)\`), as the module has none of build.rs's \`use\`s and locals. For anything else, write a crate that exports the source (\`exact_logic_abi::export!(<Type>, <constructor>)\`, as apps/update-lab/logic does) and name it in app.json's rust.module.package`);
  }
  if (!expr && source) throw new Error(`${app}: ${resolve(dir, 'web/build.rs')} passes ${source.call} a Rust source the web build cannot copy. Use a path to a data-crate value, or its ::default() or ::new(…) whose arguments are literals, or export it in app.json's rust.module.package`);
  if (!expr) return ownModule(app, out, dir, ownPackage);
  const ty = source.ty;
  const dataToml = readFileSync(resolve(dir, 'data/Cargo.toml'), 'utf8');
  const pkg = /^name\s*=\s*"([^"]+)"/m.exec(dataToml)[1];
  const crate = resolve(out, 'crate');
  mkdirSync(resolve(crate, 'src'), { recursive: true });
  const ws = readFileSync(resolve(root, 'Cargo.toml'), 'utf8');
  const patchIdx = ws.indexOf('[patch.crates-io]');
  const patch = patchIdx >= 0 ? ws.slice(patchIdx).split('\n[')[0].replace(/path = "vendor/g, `path = "${root}/vendor`) : '';
  keep(resolve(crate, 'Cargo.toml'), `[package]
name = "exact-js-module-${app}"
version = "0.1.0"
edition = "2021"
publish = false
[lib]
crate-type = ["cdylib"]
[dependencies]
${pkg} = { path = "${resolve(dir, 'data')}" }
exact-logic-abi = { path = "${resolve(root, 'logic/abi')}" }
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
[workspace]
${ws.slice(ws.indexOf('[workspace.dependencies]')).split('\n[workspace.package]')[0]}
${patch}
`);
  // Canvas 2D draws only for a plan that has a 2D surface (logic/abi/src/draw.rs).
  keep(resolve(crate, 'src/lib.rs'), `exact_logic_abi::export!(${ty}, ${expr});\n${draw ? `exact_logic_abi::export_draw!(${ty});\n` : ''}`);
  lockFrom(crate);
  return module(resolve(crate, 'Cargo.toml'), `exact_js_module_${app.replaceAll('-', '_')}`, out, `${app}: the module`);
}

/** The app's explicit logic module (`rust.module.package`, LLP 1029.000):
 * its crate already exports the ABI, built as the generated one is. */
function ownModule(app, out, dir, pkg) {
  if (!pkg) throw new Error(`${app}: its web build bakes with no Rust data source, and app.json names no rust.module.package`);
  const manifest = readdirSync(dir).map(d => resolve(dir, d, 'Cargo.toml')).find(f => existsSync(f) && new RegExp(`^name\\s*=\\s*"${pkg}"`, 'm').test(readFileSync(f, 'utf8')));
  if (!manifest) throw new Error(`${app}: no crate in ${dir} is ${pkg}`);
  return module(manifest, pkg.replaceAll('-', '_'), out, `${app}: ${pkg}`);
}

/** A logic module's grants (the seam's first call, `meta`): what its storage
 * requests may name, which decides whether the page ships the storage
 * adapters. */
export async function moduleGrants(path) {
  const { instance } = await WebAssembly.instantiate(readFileSync(path), {}), e = instance.exports;
  const abi = e.exact_logic_abi();
  if (abi !== 12) throw new Error(`${path}: Rust module ABI ${abi} is not 12; rebuild it with this checkout`);
  const session = e.exact_logic_create(), request = new Uint8Array(5), p = e.exact_logic_alloc(request.length);
  new DataView(request.buffer).setUint32(0, abi, true);
  new Uint8Array(e.memory.buffer, p, request.length).set(request);
  if (e.exact_logic_call(session, p, request.length) !== 0) return '';
  const out = new Uint8Array(e.memory.buffer, e.exact_logic_output(session), e.exact_logic_output_len(session)).slice(), d = new DataView(out.buffer);
  let at = 5;
  const str = () => { const n = d.getUint32(at, true), t = new TextDecoder().decode(out.subarray(at + 4, at + 4 + n)); at += 4 + n; return t; };
  str();
  return str();
}


/** Markdown pieces (LLP 1045 D3) as a loaded capability for the runtime:
 * the web host's own `exact_web_capabilities::markdown::pieces`, exported
 * alone from a wasm module the page fetches on its first Markdown node. */
export function buildMarkdown({ own = false, out = resolve(MODULES, 'markdown'), keepFresh = false } = {}) {
  const ws = readFileSync(resolve(root, 'Cargo.toml'), 'utf8');
  const patchIdx = ws.indexOf('[patch.crates-io]');
  const patch = patchIdx >= 0 ? ws.slice(patchIdx).split('\n[')[0].replace(/path = "vendor/g, `path = "${root}/vendor`) : '';
  return buildLeaf('markdown', 'exact-web-capabilities', 'host/web-capabilities', { out, keepFresh, own, patch, lib: `//! Generated: Markdown pieces for the JS runtime.
static mut OUT: Vec<u8> = Vec::new();
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 { let mut v = Vec::<u8>::with_capacity(len); let p = v.as_mut_ptr(); std::mem::forget(v); p }
/// # Safety: \`ptr\` holds \`len\` UTF-8 bytes from \`alloc\`: the source, then
/// \`atoms\` bytes of its \`atoms\` JSON and \`faces\` of its \`atomFaces\`.
#[no_mangle]
pub unsafe extern "C" fn pieces(ptr: *mut u8, len: usize, atoms: usize, faces: usize) -> usize {
    let all = std::slice::from_raw_parts(ptr, len);
    let (source, rest) = all.split_at(len - atoms - faces);
    let (atoms, faces) = rest.split_at(atoms);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (source, atoms, faces) = (text(source), text(atoms), text(faces));
    drop(Vec::from_raw_parts(ptr, len, len));
    OUT = exact_web_capabilities::markdown::pieces(&source, &atoms, &faces).into_bytes();
    #[allow(static_mut_refs)]
    OUT.len()
}
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn output() -> *const u8 { unsafe { OUT.as_ptr() } }
` });
}

/** The motion capability (LLP 1071 §7): `exact-web-js-motion`'s exports,
 * the one `exact_motion` Engine, as a wasm module the page fetches after
 * first paint when its plan uses motion. */
export function buildMotion({ own = false, out = resolve(MODULES, 'motion'), keepFresh = false } = {}) {
  return buildLeaf('motion', 'exact-web-js-motion', 'host/web-js/motion', { out, keepFresh, own });
}

/** The Markdown editor's rules (LLP 1045 D5), the crate the wasm host's
 * build makes its `markup-editor.wasm` from. */
export function buildEditor({ own = false, out = resolve(MODULES, 'editor'), keepFresh = false } = {}) {
  return buildLeaf('markup-editor', 'exact-markdown-editor', 'markdown/editor', { out, keepFresh, own });
}

/** The exclusions walker (LLP 1043.000 §3 D7): `exact-textflow`'s
 * `textflow-web` binary, as the wasm build builds its `textflow.wasm`. */
export async function buildFlow({ out = resolve(MODULES, 'flow'), keepFresh = false, own = false } = {}) {
  mkdirSync(out, { recursive: true });
  const { product, depInfo } = FLOW, wasm = resolve(out, 'textflow.wasm'), target = leafTarget('flow');
  // Its group asks rustc and wasm-opt for their versions: only when it is needed.
  const at = () => kept({ name: 'textflow.wasm', crate: 'exact-textflow', product, depInfo, file: wasm, toolchain: WEB, group: ['textflow-web', 'web', WASM_FLAGS_KEY(), OPT, WASM_OPT()],
    buildDirs: [resolve(target, 'wasm32-unknown-unknown/web/build'), resolve(target, 'web/build')], stamp: resolve(MODULES, 'kept', 'textflow.json') });
  // Built again only when something it was built from changed (`fresh`). A
  // prebuild keeps one built earlier on its receipt, or builds it again.
  // `own` (a tool set's): Cargo's build, whose dep-info the set records, never a copy that is merely newer.
  if (!own && fresh(wasm, depInfo)) {
    if (!keepFresh) return wasm;
    const again = at().keepAgain();
    if (again !== null) { held.set('textflow.wasm', again); return wasm; }
    rmSync(product, { force: true });
  }
  const leaf = own ? null : taken('textflow.wasm', at);
  if (leaf?.path) { replace(wasm, (temp) => cpSync(leaf.path, temp)); held.set('textflow.wasm', leaf.kept); return wasm; }
  const started = Date.now();
  const r = await run('cargo', [`+${WEB}`, 'build', '--profile', 'web', '--target', 'wasm32-unknown-unknown', '-p', 'exact-textflow', '--bin', 'textflow-web', ...LINK_FLAGS()],
    { cwd: root, env: { ...process.env, CARGO_TARGET_DIR: target } });
  if (r.status !== 0) throw new Error('textflow.wasm did not build');
  const optimizedFlow = await replace(wasm, async (temp) => !unoptimized.has(await optimizeAsync(product, temp, 'textflow.wasm')));
  held.set('textflow.wasm', optimizedFlow && at().keep(started));
  return wasm;
}
const FLOW = { product: resolve(leafTarget('flow'), 'wasm32-unknown-unknown/web/textflow-web.wasm'), depInfo: resolve(leafTarget('flow'), 'wasm32-unknown-unknown/web/textflow-web.d') };

/** A leaf from where D5's order takes it, short of Cargo (LLP 1174): a tool set built on this machine, a module kept
 * for the machine (`at()`, which only a Rust toolchain can match), or a fetched set where one may run, as
 * `{ path, kept }` (whether the machine's cache holds it); null where Cargo builds it, which throws `RustMissing`
 * when Rust is missing. */
function taken(name, at) {
  const built = fromSet(name, 'built');
  if (built) return { path: built.path, kept: true };
  const missing = rustMissing();
  const kept = missing ? null : at().find();
  if (kept) return { path: kept, kept: true };
  const fetched = fetchedAllowed() ? fromSet(name, 'fetched') : null;
  if (fetched) return { path: fetched.path, kept: true };
  if (missing) throw new RustMissing(name);
  return null;
}
/** Whether the leaf `flag` names (host/web-js/build.mjs's `<flag>.flag`) is built and fresh here, or a tool set
 * holds it: then the web build needs no web toolchain for it. */
export function leafTaken(flag) {
  const [name, wasm, depInfo] = { markdown: ['markdown.wasm', ...leafAt('markdown')], motion: ['motion.wasm', ...leafAt('motion')], editor: ['markup-editor.wasm', ...leafAt('markup-editor')],
    flow: ['textflow.wasm', resolve(MODULES, 'flow/textflow.wasm'), FLOW.depInfo] }[flag];
  return fresh(wasm, depInfo) || !!fromSets(name);
}
/** A `buildLeaf` module's output and the dep-info Cargo writes for it. */
function leafAt(name) {
  const dir = name === 'markup-editor' ? 'editor' : name;
  return [resolve(MODULES, dir, `${name}.wasm`), resolve(leafTarget(name), 'wasm32-unknown-unknown/release', `exact_js_${name.replaceAll('-', '_')}.d`)];
}

/** Each leaf built here by Cargo, never taken (`tools.mjs keep`), with what its tool set's manifest records: where
 * its dep-info and build scripts are, and what else decides its bytes. */
export async function leafRecipes() {
  const flags = WASM_FLAGS_KEY(), wasmOpt = WASM_OPT()?.trim() ?? null;
  const leaves = [['markdown.wasm', 'exact-web-capabilities', buildMarkdown, 'markdown'], ['motion.wasm', 'exact-web-js-motion', buildMotion, 'motion'], ['markup-editor.wasm', 'exact-markdown-editor', buildEditor, 'markup-editor']];
  const recipes = await Promise.all(leaves.map(async ([name, crate, build, dir]) => {
    const wasm = await build({ own: true });
    if (unoptimized.has(wasm)) throw new Error(`${name} is not optimized (wasm-opt), and a tool set's leaves are`);
    const release = resolve(leafTarget(dir), 'wasm32-unknown-unknown/release');
    return { name, crate, wasm, profile: 'release', toolchain: WEB, flags, wasmOpt, depInfo: leafAt(dir)[1], buildDirs: [resolve(release, 'build'), resolve(leafTarget(dir), 'release/build')] };
  }));
  const wasm = await buildFlow({ own: true }), target = leafTarget('flow');
  if (unoptimized.has(wasm)) throw new Error('textflow.wasm is not optimized (wasm-opt), and a tool set\'s leaves are');
  return [...recipes, { name: 'textflow.wasm', crate: 'exact-textflow', wasm, profile: 'web', toolchain: WEB, flags, wasmOpt, depInfo: FLOW.depInfo,
    buildDirs: [resolve(target, 'wasm32-unknown-unknown/web/build'), resolve(target, 'web/build')] }];
}

// A workspace crate's exports as a size-built wasm module: `<name>.wasm`,
// in its own target directory, so the leaves an app uses build at once.
async function buildLeaf(name, pkg, dir, { out, keepFresh, own = false, patch = '', lib }) {
  const crate = resolve(out, 'crate');
  mkdirSync(resolve(crate, 'src'), { recursive: true });
  const ws = readFileSync(resolve(root, 'Cargo.toml'), 'utf8');
  const toml = `[package]
name = "exact-js-${name}"
version = "0.1.0"
edition = "2021"
publish = false
[lib]
crate-type = ["cdylib"]
[dependencies]
${pkg} = { path = "${resolve(root, dir)}" }
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
[workspace]
${ws.slice(ws.indexOf('[workspace.dependencies]')).split('\n[workspace.package]')[0]}
${patch}`;
  const source = lib ?? `//! Generated: ${name}.wasm for the JS runtime.\npub use ${pkg.replaceAll('-', '_')}::*;\n`;
  keep(resolve(crate, 'Cargo.toml'), toml);
  keep(resolve(crate, 'src/lib.rs'), source);
  lockFrom(crate);
  const target = leafTarget(name), release = resolve(target, 'wasm32-unknown-unknown/release');
  const product = resolve(release, `exact_js_${name.replaceAll('-', '_')}.wasm`), depInfo = product.replace(/\.wasm$/, '.d'), wasm = resolve(out, `${name}.wasm`);
  // The generated crate names this checkout's paths; what it says otherwise is the group's.
  const at = () => kept({ name: `${name}.wasm`, crate: pkg, product, depInfo, file: wasm, toolchain: WEB, group: ['leaf', name, toml.replaceAll(root, '.'), source, WASM_FLAGS_KEY(), OPT, WASM_OPT()],
    buildDirs: [resolve(release, 'build'), resolve(target, 'release/build')], stamp: resolve(MODULES, 'kept', `${name}.json`) });
  // Built again only when something it was built from changed (`fresh`). A
  // prebuild keeps one built earlier on its receipt, or builds it again.
  if (!own && fresh(wasm, depInfo, [resolve(crate, 'Cargo.toml')])) {
    if (!keepFresh) return wasm;
    const again = at().keepAgain();
    if (again !== null) { held.set(`${name}.wasm`, again); return wasm; }
    rmSync(product, { force: true });
  }
  const leaf = own ? null : taken(`${name}.wasm`, at);
  if (leaf?.path) { replace(wasm, (temp) => cpSync(leaf.path, temp)); held.set(`${name}.wasm`, leaf.kept); return wasm; }
  const started = Date.now();
  const r = await run('cargo', cargoWasmArgs(resolve(crate, 'Cargo.toml')), { env: { ...process.env, CARGO_TARGET_DIR: target } });
  if (r.status !== 0) throw new Error(`${name}.wasm did not build`);
  const optimizedLeaf = await replace(wasm, async (temp) => !unoptimized.has(await optimizeAsync(product, temp, `${name}.wasm`)));
  held.set(`${name}.wasm`, optimizedLeaf && at().keep(started));
  return wasm;
}

/** `text` without its `// dev-only {` … `// dev-only }` regions: what a
 * build that is not the dev loop's copies of a runtime file (modes.js's
 * live table, LLP 1121), so no release page carries it. */
/** The runtime files a development build copies with inspect mode's hooks
 * (LLP 1122 T2b; inspect-dev.js), so the files themselves, and every other
 * build's copy, have none: an element's view id (`$exactViewId`, tree.js),
 * and every `each` region with its rows and key function (`$exactEaches`,
 * mount.js), which a development build's emitter names (regions.rs passes
 * the region id) and which leaves with its scope. */
const INSPECT_HOOKS = {
  'tree.js': [/^export function viewId\(e\) \{\n[\s\S]*?^\}\n/m, (fn) => `${fn}globalThis.$exactViewId = viewId;\n`],
  'mount.js': [/^  let rows = new Map\(\),\n    single = false,\n    order = null;\n/m, (line) => `${line}  if (arguments[5] !== undefined) { const e = { region: arguments[5], rows: () => order ?? [], key, live: () => a.isConnected }; (globalThis.$exactEaches ??= new Set()).add(e); onEnd(() => globalThis.$exactEaches.delete(e)); }\n`],
};
export const inspectHooked = Object.keys(INSPECT_HOOKS);
/** `text`, runtime file `file`'s source, with its inspect hook. Throws when
 * the file no longer has the lines the hook hangs on. */
export function withInspectHooks(file, text) {
  const [at, hook] = INSPECT_HOOKS[file];
  if (!at.test(text)) throw new Error(`${file}: inspect mode's hook has no line to hang on (${at})`);
  return text.replace(at, hook);
}
/** B5 (lower.js `RUNTIME`): the arms sheet's host stamp, a digest of the runtime files the build copies first (`files`:
 * `{ path, text }`, lower.js's unstamped source among them), so a runtime whose helpers or rule builder changed under a
 * kept document starts its sheet over, where the arm names (the recipe, its literals, its constants) did not change. */
export const withRuntimeStamp = (text, files) => text.replace('"exact-runtime-unstamped"', JSON.stringify(createHash('sha256').update(files.map(f => `${f.path}\0${f.text}`).join('\0')).digest('hex').slice(0, 24)));
export const withoutDev = (text) => text.replace(/^[ \t]*\/\/ dev-only \{.*\n[\s\S]*?^[ \t]*\/\/ dev-only \}.*\n/gm, '');

/** The plan-to-JavaScript compiler (`exact-web-js`) to `launch`, in LLP 1174
 * D5's order: its binary when nothing it was built from changed, a tool set's
 * built on this machine, one kept for the machine, a fetched set's where one
 * may run, or `cargo run`, whose binary `done()` keeps. Throws `RustMissing`
 * where only Cargo could answer and Rust is missing. */
const COMPILER = resolve(TARGET_DIR, `debug/exact-web-js${EXE}`);
const compilerKept = () => kept({ crate: 'exact-web-js', product: COMPILER, depInfo: depInfoOf(COMPILER), group: ['debug'], buildDirs: [resolve(TARGET_DIR, 'debug/build')], stamp: resolve(MODULES, 'kept', 'exact-web-js.json') });
/** `fresh`, for a compiler binary: also stale after an edit to the lockfile
 * or to the manifest of the workspace or of any crate it was built from. */
export function freshCompiler(product) {
  try {
    const dep = depInfoOf(product), text = readFileSync(dep, 'utf8');
    const files = text.slice(text.indexOf(': ') + 2).trim().split(/(?<!\\)\s+/).map(f => f.replace(/\\ /g, ' '));
    const crates = new Set(files.map(crateDir).filter(Boolean).map(dir => resolve(dir, 'Cargo.toml')));
    return fresh(product, dep, [resolve(root, 'Cargo.lock'), resolve(root, 'Cargo.toml'), ...crates]);
  } catch { return false; }
}
export function webCompiler() {
  if (process.env.EXACT_TEST_TOOLS !== undefined) return launch(tool(root, 'exact-web-js'));
  // The optimised compiler (`host-dev`) the JS dev loop built for its design
  // reader: a copy it makes for one build while that build is done and
  // fresh (dev.mjs), the same output, about ten times faster on a large app
  // (the feed app: 1.2 s, not 11.8).
  const fast = process.env.EXACT_WEB_COMPILER;
  if (fast && freshCompiler(fast)) return launch(fast);
  if (freshCompiler(COMPILER)) return launch(tool(root, 'exact-web-js'));
  const built = fromSet('exact-web-js', 'built');
  if (built) return launch(built.path);
  const missing = rustMissing(), at = compilerKept();
  const taken = missing ? null : at.find();
  if (taken) return launch(taken);
  const fetched = fetchedAllowed() ? fromSet('exact-web-js', 'fetched') : null;
  if (fetched) return launch(fetched.path);
  if (missing) throw new RustMissing('exact-web-js');
  const started = Date.now();
  return launch('cargo', ['run', '-q', '-p', 'exact-web-js', '--'], () => at.keep(started));
}
/** The tool set `webCompiler` takes the compiler from, when it would take it from one (null when this checkout's
 * own build is fresh, or no set matches): the web build then reads the set's record in place of Cargo's (LLP 1174 D5). */
export function compilerSet() {
  if (process.env.EXACT_TEST_TOOLS !== undefined) {
    tool(root, 'exact-web-js');
    return null;
  }
  const fast = process.env.EXACT_WEB_COMPILER;
  if ((fast && freshCompiler(fast)) || freshCompiler(COMPILER)) return null;
  return fromSets('exact-web-js')?.set ?? null;
}

/** Everything an app's web build shares, compiled where it is not yet and
 * kept for the machine: after it, no app's first web build on this machine
 * compiles them at this checkout's sources. A product already built is kept
 * on the receipt its compile left (`keepAgain`); one without is built again. */
async function prebuild() {
  if (spawnSync('git', ['-C', root, 'status', '--porcelain'], { encoding: 'utf8' }).stdout) console.warn('web-js: this checkout has uncommitted changes; what they touch is built but not kept');
  const compiler = compilerKept();
  const compiling = (async () => {
    const again = freshCompiler(COMPILER) ? compiler.keepAgain() : null;
    if (again !== null) return held.set('exact-web-js', again);
    rmSync(COMPILER, { force: true });
    // Already kept from these sources (this checkout took it): nothing to do.
    if (compiler.find()) return held.set('exact-web-js', true);
    const started = Date.now();
    if ((await run('cargo', ['build', '-q', '-p', 'exact-web-js'], { cwd: root })).status !== 0) throw new Error('exact-web-js did not build');
    held.set('exact-web-js', compiler.keep(started));
  })();
  await Promise.all([buildMarkdown, buildMotion, buildEditor, buildFlow].map(build => build({ keepFresh: true })));
  await compiling;
  const names = (kept) => [...held].filter(([, k]) => k === kept).map(([name]) => name).join(', ');
  console.log(`web-js: kept for this machine (~/.cache/exact/web-modules): ${names(true) || 'nothing'}`);
  if (names(false)) console.warn(`web-js: built, not kept (uncommitted or changed while compiling): ${names(false)}`);
}

// A game's resident producer and its proof share completed development web
// products locally. The snapshot supplies its own inputs; the live world is never read.
export function warmGameEnvironment(env) {
  // The bake's own environment, which every cargo call's host deployment target is in (tools/browser/filesystem.mjs).
  return {...withHostDeployment(env), EXACT_UPDATE_TRUST:env.EXACT_UPDATE_TRUST ?? 'development',
    EXACT_GAME_PARANOID:env.EXACT_GAME_PARANOID ?? '0', EXACT_WEB_LINK:env.EXACT_WEB_LINK ?? 'all',
    RUSTUP_TOOLCHAIN:WEB_TOOLCHAIN, EXACT_WEB_SIZE:WEB_SIZE};
}
// Cargo-provided paths and package metadata follow the captured sources. Other
// compiler env-deps must match the caller or a recorded build-script output;
// the script's own watched environment must match the caller in either case.
function warmConfigurationMatches(app, configuration, environment) {
  if (!configuration || configuration.target !== 'wasm32-unknown-unknown'
      || !Array.isArray(configuration.units) || !Array.isArray(configuration.builders)
      || !configuration.units.length || !configuration.rustc || !configuration.flags) return false;
  const env = warmGameEnvironment(environment);
  const hash = value => value == null ? null : createHash('sha256').update(value).digest('hex');
  for (const [key,value] of Object.entries(configuration.flags)) if ((env[key] ?? null) !== value) return false;
  for (const builder of configuration.builders) {
    if (!Array.isArray(builder.environment) || !Array.isArray(builder.env)) return false;
    for (const [key,value] of builder.environment) if (hash(env[key]) !== value) return false;
  }
  for (const unit of configuration.units) {
    if (!Array.isArray(unit.environment)) return false;
    for (const [key,value] of unit.environment) {
      if (key === 'OUT_DIR' && value === `generated:${unit.package}:${unit.role}/`) continue;
      if (key === 'CARGO_MANIFEST_DIR' && /^crate:[^/]+\/$/.test(value ?? '')) continue;
      if (/^CARGO_PKG_(VERSION(?:_MAJOR|_MINOR|_PATCH|_PRE)?|NAME|AUTHORS|DESCRIPTION|HOMEPAGE|REPOSITORY|LICENSE|LICENSE_FILE|RUST_VERSION|README)$/.test(key)) continue;
      const generated = configuration.builders.filter(b => b.package === unit.package && b.role === unit.role)
        .flatMap(b => b.env).filter(([name]) => name === key);
      if (generated.length) { if (generated.some(([,v]) => v !== value)) return false; }
      else if (hash(env[key]) !== value) return false;
    }
  }
  const compiler = spawnSync('rustc', ['-vV'], {cwd:app.workspace ?? root, env, encoding:'utf8'});
  return compiler.status === 0 && compiler.stdout === configuration.rustc;
}
