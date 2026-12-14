import { assertBunVersion } from '../web/bun-pin.mjs';
assertBunVersion();
// Holds the engine's `unsafe` to the store. The compiler enforces it: every target of a
// shipping crate that Cargo lists (library, binary, build script, procedural macro),
// and every example listed as a module a page loads, carries `#![forbid(unsafe_code)]`
// at its root, or, in a crate listed under `deny`, `#![deny(unsafe_code)]` with
// `#[allow(unsafe_code)]` on exactly the listed items.
// The compiler does not lint what another crate's macro writes, so an exported macro's
// definition and a procedural macro's source are read here: neither may hold `unsafe` or an
// unsafe attribute unless listed.
//
// Usage: bun scripts/unsafe.mjs [workspace directory, default: this script's workspace]
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';

export const rules = {
  // Crates whose code may hold `unsafe`: the store's is checked under Miri; the other
  // two are measurements that no game links.
  exempt: ['exact-game-store', 'exact-game-bench', 'exact-game-compare'],
  // An allowed item: its file, then its whole attribute list and header, whitespace collapsed.
  deny: {
    'exact-game-core': [
      'core/src/pose.rs: #[allow(unsafe_code)] pub(crate) fn bind_fallback(store: &mut exact_game_store::Store)',
      'core/src/sim.rs: #[doc(hidden)] #[cfg(debug_assertions)] #[allow(unsafe_code)] pub unsafe fn inject_unsound(&self, fault: Fault)',
    ],
    'exact-game-os-text': [
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] fn retain(ptr: CFTypeRef) -> Option<Self>',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] fn drop(&mut self)',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] pub fn new() -> Self',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] pub fn shape_line(&mut self, text: &str, size_px: f32, bold: bool, color_rgba: u32, decorations: u8,) -> ExglLine',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] pub fn rasterize(&mut self, face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap>',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] fn intern_font(&mut self, font_ptr: CFTypeRef, fallback_size: f32) -> (u32, bool, f32)',
      'os-text/src/apple_ffi.rs: #[allow(unsafe_code)] fn postscript_name(font_ptr: CFTypeRef) -> String',
      'os-text/src/wasm_ffi.rs: #[allow(unsafe_code)] fn shape_line(&self, text: &str, size_px: f32, bold: bool) -> Option<Vec<u8>>',
      'os-text/src/wasm_ffi.rs: #[allow(unsafe_code)] fn rasterize_glyph(&self, face_index: u32, gid: u16, size_px: f32) -> Option<Vec<u8>>',
    ],
    'exact-game-vector-swarm-contract-web': [
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn session_new(generation: u32, identity: u64) -> *mut SwarmSession',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub unsafe extern "C" fn session_free(s: *mut SwarmSession)',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn live(s: &mut SwarmSession, now: f64) -> u32',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn frame(s: &mut SwarmSession, id: u32, phase: f32) -> u32',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn rebuild(s: &mut SwarmSession, generation: u32) -> u32',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn replies(s: &mut SwarmSession) -> u32',
      'fixtures/vector-swarm-contract-web/src/lib.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn bridge_new(s: &mut SwarmSession, publications: bool) -> *mut ContractTold',
    ],
    'exact-game-web': [
      'web/src/panic.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn panic_message() -> *const u8',
      'web/src/panic.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn panic_len() -> u32',
    ],
    'exact-game-drift': [
      'fixtures/drift/src/lib.rs: #[cfg(all(target_arch = "wasm32", exact_architecture))] #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn drift_hash(ticks: u32) -> u64',
    ],
    // The library an Android package loads: the window the executor takes, the
    // platform's API level, and the loader's entry.
    'exact-game-android-surface': [
      'android/surface/src/lib.rs: #[unsafe(no_mangle)] #[allow(unsafe_code)] pub unsafe extern "system" fn JNI_OnLoad(vm: *mut RawJavaVm, _: *mut c_void) -> i32',
    ],
    'exact-game-android-surface-ffi': [
      'android/surface-ffi/src/lib.rs: #[allow(unsafe_code)] pub fn android_window(owner: &Owner) -> AndroidWindow',
      'android/surface-ffi/src/lib.rs: #[allow(unsafe_code)] pub fn api_level() -> u32',
      'android/surface-ffi/src/lib.rs: #[allow(unsafe_code)] pub unsafe fn jni_on_load<L: Library>(vm: *mut RawJavaVm) -> i32',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] unsafe extern "C" fn data_callback(_stream: *mut AAudioStream, user_data: *mut c_void, audio_data: *mut c_void, num_frames: i32,) -> AAudioDataCallbackResult',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] unsafe extern "C" fn error_callback(_stream: *mut AAudioStream, user_data: *mut c_void, _error: AAudioResult,)',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] unsafe impl Send for AAudioOutputStream',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] fn request_start(&mut self) -> Result<(), Refusal>',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] fn request_pause(&mut self) -> Result<(), Refusal>',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] fn request_stop(&mut self) -> Result<(), Refusal>',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] fn drop(&mut self)',
      'android/surface-ffi/src/aaudio.rs: #[allow(unsafe_code)] pub fn open_aaudio_stream(pull: Arc<dyn AudioPull>, wake: Arc<dyn Fn() + Send + Sync>,) -> Result<Box<dyn MobileAudioStream>, Refusal>',
    ],
    'exact-game-audio-web': [
      'audio/web/src/exports.rs: #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn $name($($arg: $ty),*) -> $out',
    ],
    'exact-game-lantern-field': [
      'fixtures/lantern-field/src/lib.rs: #[cfg(all(target_arch = "wasm32", exact_architecture))] #[no_mangle] #[allow(unsafe_code)] pub extern "C" fn exact_scenario_drive_alloc(len: u32) -> u32',
      'fixtures/lantern-field/src/lib.rs: #[cfg(all(target_arch = "wasm32", exact_architecture))] #[no_mangle] #[allow(unsafe_code)] pub unsafe extern "C" fn exact_scenario_drive(ptr: u32, len: u32) -> u64',
      'fixtures/lantern-field/src/lib.rs: #[cfg(all(target_arch = "wasm32", exact_architecture))] #[no_mangle] #[allow(unsafe_code)] pub unsafe extern "C" fn exact_scenario_drive_free_bytes(ptr: u32, len: u32)',
      'fixtures/lantern-field/src/lib.rs: #[cfg(all(target_arch = "wasm32", exact_architecture))] #[no_mangle] #[allow(unsafe_code)] pub unsafe extern "C" fn exact_scenario_drive_free_words(ptr: u32, len: u32)',
    ],
  },
  // Macros whose expansion may hold `unsafe` or an unsafe attribute: the web exports,
  // which every game page expands, the sound's, which a page that sounds expands, a
  // hostless game's wasm drive, and the player's, which each mixer module expands.
  // Examples a page loads as a module of its own, by crate: each is held as a library's
  // root is. A crate listed here lists every `cdylib` example it has.
  modules: { 'exact-game-audio-web': ['mixer', 'mixer_plain'] },
  macros: ['web/src/exports.rs: calls', 'web/src/exports.rs: export', 'web/sound/src/lib.rs: sound_calls', 'scenario/src/wasm.rs: drive_exports', 'audio/web/src/exports.rs: exports'],
};

const SHIPPED = new Set(['lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro', 'bin', 'custom-build']);
const UNSAFE = /\bunsafe\b|\bno_mangle\b|\bexport_name\b|\blink_section\b/;

/** Blanks comments, and string and character literals unless `keepStrings`, keeping every offset. */
export function strip(src, keepStrings = false) {
  let out = '';
  let i = 0;
  const n = src.length;
  const blank = (s) => s.replace(/[^\n]/g, ' ');
  const ident = (c) => /[A-Za-z0-9_]/.test(c || '');
  while (i < n) {
    const c = src[i], d = src[i + 1];
    let end = i + 1;
    let literal = false;
    if (c === '/' && d === '/') {
      end = src.indexOf('\n', i); if (end < 0) end = n;
    } else if (c === '/' && d === '*') {
      let depth = 1; end = i + 2;
      while (end < n && depth > 0) {
        if (src[end] === '/' && src[end + 1] === '*') { depth++; end += 2; } else if (src[end] === '*' && src[end + 1] === '/') { depth--; end += 2; } else end++;
      }
    } else if ((c === 'r' || ((c === 'b' || c === 'c') && d === 'r')) && !ident(src[i - 1]) && /^r#*"/.test(src.slice(c === 'r' ? i : i + 1))) {
      const m = /^r(#*)"/.exec(src.slice(c === 'r' ? i : i + 1));
      const close = '"' + m[1];
      const start = (c === 'r' ? i : i + 1) + m[0].length;
      const at = src.indexOf(close, start);
      end = at < 0 ? n : at + close.length; literal = true;
    } else if (c === '"') {
      end = i + 1;
      while (end < n && src[end] !== '"') end += src[end] === '\\' ? 2 : 1;
      end++; literal = true;
    } else if (c === "'") {
      const m = /^'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]{1,6}\}|.)|[^\\'\n])'/u.exec(src.slice(i));
      if (m) { end = i + m[0].length; literal = true; }
    }
    const piece = src.slice(i, end);
    out += end === i + 1 && !literal ? piece : (literal && keepStrings ? piece : blank(piece));
    i = end;
  }
  return out;
}

/** The offset just past the bracket that closes the one at `open`. */
function close(text, open) {
  const pairs = { '(': ')', '[': ']', '{': '}' };
  const stack = [];
  for (let i = open; i < text.length; i++) {
    if (pairs[text[i]]) stack.push(pairs[text[i]]);
    else if (text[i] === stack[stack.length - 1]) { stack.pop(); if (stack.length === 0) return i + 1; }
  }
  return text.length;
}

const squash = (s) => s.replace(/\s+/g, ' ').replace(/\[ /g, '[').replace(/ \]/g, ']').replace(/\( /g, '(').replace(/ \)/g, ')').trim();
const lineOf = (text, at) => text.slice(0, at).split('\n').length;

/** The inner attributes a file opens with, whitespace collapsed. */
function innerAttributes(text) {
  const found = [];
  let i = 0;
  for (;;) {
    while (/\s/.test(text[i] || '')) i++;
    const m = /^#\s*!\s*\[/.exec(text.slice(i));
    if (!m) return found;
    const end = close(text, i + m[0].length - 1);
    found.push(squash(text.slice(i, end)).replace(/^# ?! ?\[/, '#![')); i = end;
  }
}

/** An outer attribute's item: its whole attribute list and its header up to the body, read
 * from `shown` (comments blanked) at the offsets `text` (literals blanked too) gives. */
function itemAt(text, at, shown = text) {
  let start = at;
  for (;;) {
    const before = text.slice(0, start).replace(/\s+$/, '');
    if (!before.endsWith(']')) break;
    let depth = 0, j = before.length - 1;
    for (; j >= 0; j--) { if (text[j] === ']') depth++; else if (text[j] === '[' && --depth === 0) break; }
    const hash = text.slice(0, j).replace(/\s+$/, '');
    if (!hash.endsWith('#')) break;
    start = hash.length - 1;
  }
  let end = at;
  for (let depth = 0; end < text.length; end++) {
    const c = text[end];
    if (c === '[' || c === '(') depth++;
    else if (c === ']' || c === ')') depth--;
    else if (depth === 0 && (c === '{' || c === ';')) break;
  }
  return squash(shown.slice(start, end));
}

/** The `.rs` files under a package, outside its tests, examples, benches and nested packages. */
function sources(dir, packageDirs, found = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (['tests', 'examples', 'benches', 'target'].includes(entry.name) || packageDirs.has(full)) continue;
      sources(full, packageDirs, found);
    } else if (entry.name.endsWith('.rs')) found.push(full);
  }
  return found;
}

/** Adds the files a source brings in by a literal `#[path]` or `include!`, wherever they are. */
function included(files) {
  const seen = new Set(files);
  for (let k = 0; k < files.length; k++) {
    const raw = readFileSync(files[k], 'utf8');
    const code = strip(raw);
    for (const m of code.matchAll(/#\s*\[\s*path\s*=\s*|\binclude\s*!\s*\(\s*/g)) {
      const lit = /^"((?:[^"\\]|\\.)*)"/.exec(raw.slice(m.index + m[0].length));
      if (!lit) continue;
      const target = resolve(dirname(files[k]), lit[1]);
      if (target.endsWith('.rs') && existsSync(target) && !seen.has(target)) { seen.add(target); files.push(target); }
    }
  }
  return files;
}

/** Every refusal for the workspace at `root` under `rules`; empty when it holds. */
export function checkUnsafe(root, given = rules) {
  const errors = [];
  const meta = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1', '--manifest-path', join(root, 'Cargo.toml')], { encoding: 'utf8', maxBuffer: 1 << 26 }));
  const rel = (file) => relative(root, file).split(sep).join('/');
  const names = new Set(meta.packages.map((p) => p.name));
  for (const name of [...given.exempt, ...Object.keys(given.deny), ...Object.keys(given.modules ?? {})]) {
    if (!names.has(name)) errors.push(`${name}: listed in scripts/unsafe.mjs but not a workspace member; remove it from the list`);
  }
  const packageDirs = new Set(meta.packages.map((p) => dirname(p.manifest_path)));
  const remaining = new Map(Object.entries(given.deny).map(([pkg, items]) => [pkg, new Set(items)]));
  const macros = new Set(given.macros);
  const seenMacros = new Set();
  for (const pkg of meta.packages) {
    if (given.exempt.includes(pkg.name)) continue;
    const allowed = remaining.get(pkg.name);
    const want = allowed ? '#![deny(unsafe_code)]' : '#![forbid(unsafe_code)]';
    const roots = new Set(), modules = given.modules?.[pkg.name];
    const loaded = pkg.targets.filter((t) => t.kind.includes('example') && t.crate_types.includes('cdylib'));
    for (const name of modules ?? []) {
      if (!loaded.some((t) => t.name === name)) errors.push(`${pkg.name}: the listed module \`${name}\` is no cdylib example of it; remove it from the list`);
    }
    for (const target of pkg.targets) {
      const module = modules && loaded.includes(target);
      if (module && !modules.includes(target.name)) errors.push(`${rel(target.src_path)}: the cdylib example \`${target.name}\` of ${pkg.name} is not among its listed modules; list it in scripts/unsafe.mjs`);
      if (!module && !target.kind.some((k) => SHIPPED.has(k))) continue;
      roots.add(target.src_path);
      if (!innerAttributes(strip(readFileSync(target.src_path, 'utf8'))).includes(want)) {
        errors.push(`${rel(target.src_path)}: the ${target.kind.join(', ')} target \`${target.name}\` of ${pkg.name} does not open with ${want}; add it to the root's attributes`);
      }
    }
    const procMacro = pkg.targets.some((t) => t.kind.includes('proc-macro'));
    const files = included([...new Set([...sources(dirname(pkg.manifest_path), packageDirs), ...roots])]);
    for (const file of files) {
      const raw = readFileSync(file, 'utf8');
      const code = strip(raw);
      const kept = strip(raw, true);
      for (const m of code.matchAll(/#\s*!?\s*\[/g)) {
        const attribute = squash(code.slice(m.index, close(code, m.index + m[0].length - 1)));
        if (!/\bunsafe_code\b/.test(attribute) || /^#!?\[(forbid|deny)\(unsafe_code\)\]$/.test(attribute)) continue;
        const item = `${rel(file)}: ${itemAt(code, m.index, kept)}`;
        if (attribute === '#[allow(unsafe_code)]' && allowed?.delete(item)) continue;
        errors.push(`${rel(file)}:${lineOf(code, m.index)}: ${attribute} is not a listed allowance of ${pkg.name}: ${item}`);
      }
      for (const m of code.matchAll(/\bmacro_rules\s*!\s*((?:r#)?[_\p{XID_Start}][_\p{XID_Continue}]*)\s*[({[]/gu)) {
        const body = code.slice(m.index, close(code, m.index + m[0].length - 1));
        const name = `${rel(file)}: ${m[1]}`;
        if (!/\bmacro_export\b/.test(itemAt(code, m.index)) || !UNSAFE.test(body)) continue;
        if (macros.has(name)) { seenMacros.add(name); continue; }
        errors.push(`${rel(file)}:${lineOf(code, m.index)}: macro \`${m[1]}\` expands to \`${UNSAFE.exec(body)[0]}\`, which the compiler does not lint where another crate expands it; write it in the crate's own code, or list the macro`);
      }
      if (procMacro) {
        const hit = UNSAFE.exec(kept);
        if (hit) errors.push(`${rel(file)}:${lineOf(kept, hit.index)}: procedural macro ${pkg.name} holds \`${hit[0]}\`, which no crate that expands it lints; emit no unsafe code`);
      }
    }
  }
  for (const [pkg, items] of remaining) {
    for (const item of items) errors.push(`${item.split(': ')[0]}: the listed allowance is gone from ${pkg}: ${item}; restore it or remove it from the list`);
  }
  for (const name of macros) if (!seenMacros.has(name)) errors.push(`${name.split(': ')[0]}: the listed macro \`${name.split(': ')[1]}\` holds no unsafe code; remove it from the list`);
  return errors;
}

if (import.meta.main) {
  const errors = checkUnsafe(resolve(process.argv[2] ?? join(import.meta.dir, '..')));
  for (const error of errors) console.error(error);
  process.exit(errors.length ? 1 : 0);
}
