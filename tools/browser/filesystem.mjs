import { spawn, spawnSync } from "node:child_process";

import { createHash, randomBytes } from "node:crypto";

import { existsSync, linkSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";

import { basename, dirname, resolve } from "node:path";

import { homedir, tmpdir } from "node:os";

import { fileURLToPath } from "node:url";

import { createInterface } from "node:readline";

import { RustMissing, fromSets, rustMissing } from "./tools.mjs";

// The macOS deployment target every cargo call on a Mac gives what it builds for the Mac
// itself: build scripts, proc macros and the developer tools (the bake tool, the filesystem
// helper). A build script that records MACOSX_DEPLOYMENT_TARGET (ring's, objc2's) is rebuilt
// whenever two calls sharing a target directory differ in it, so one value for all of them:
// an iOS build's host side, the bake tool's build and the helper's, from inside a build
// script or not.
export const HOST_MACOS = '14.0';

// With a deployment target of 12.0 or later, ld-27037.1 (Xcode 27.1) links with chained fixups and can
// write a dylib that dyld on macOS 27.0.1 refuses: "mis-aligned LINKEDIT string pool". rustc then fails
// on the proc macro it cannot load, with that message or as "can't find crate for `zerofrom_derive`".
// A deployment target is not in a proc macro's fingerprint, so a plain cargo call sharing the target
// directory (caps' wasm check, a release build) takes such a dylib too. So the scripts' cargo calls run
// rustc through `tools/browser/rustc/exact-rustc`, which links proc macros with `-no_fixup_chains`. Cargo
// leaves RUSTC_WRAPPER out of its fingerprints, so plain and scripted calls still share every unit; it
// is a name found on PATH so that kept modules' groups, which read it (tools/browser/kept.mjs), are the same
// in every checkout. Remove both when ld is fixed.
const WRAPPER = 'exact-rustc';

/** `env` with the host deployment target when it names none, and the rustc wrapper when it names none (on a Mac). */
export function withHostDeployment(env) {
  if (process.platform !== 'darwin') return env;
  const out = { ...env, MACOSX_DEPLOYMENT_TARGET: env.MACOSX_DEPLOYMENT_TARGET || HOST_MACOS };
  if (!out.RUSTC_WRAPPER) {
    const dir = resolve(root, 'tools/browser/rustc');
    out.RUSTC_WRAPPER = WRAPPER;
    out.PATH = [dir, ...(env.PATH ?? '').split(':').filter((entry) => entry && entry !== dir)].join(':');
  }
  return out;
}

const root = fileURLToPath(new URL('../../', import.meta.url));

/** What an offline Cargo says when a source it needs is not in its cache. */
export const OFFLINE_MISSING = /--offline was specified|attempting to make an HTTP request|in the offline mode|offline mode \(via `--offline`\)/;

let binary;

const HELPER = 'EXACT_FILESYSTEM_HELPER';

// A deploy recreates its capture but keeps its Cargo cache. Separate each
// checkout's bootstrap there, including when that cache holds several apps.
const helperDirectory = () => process.env.CARGO_TARGET_DIR
  ? resolve(process.env.CARGO_TARGET_DIR, 'exact-filesystem-tool', createHash('sha256').update(realpathSync(root)).digest('hex').slice(0, 24))
  : resolve(root, 'target/exact-filesystem-tool');

function executable(fromSet = true) {
  if (binary) return binary;
  const directory = helperDirectory();
  const suffix = process.platform === 'win32' ? '.exe' : '';
  // A caller that checked the helper itself may name its captured copy in `EXACT_FILESYSTEM_HELPER`
  // for the processes it spawns (the bake does, once per process, for its many Bun calls). The copy
  // is taken after confirming it is this checkout's and still has the digest its name gives;
  // anything else is checked here as usual
  const inherited = process.env[HELPER];
  if (inherited && dirname(inherited) === directory) {
    const digest = new RegExp(`^exact-filesystem-([0-9a-f]{64})${suffix.replace('.', '\\.')}$`).exec(basename(inherited))?.[1];
    if (digest && existsSync(inherited) && createHash('sha256').update(readFileSync(inherited)).digest('hex') === digest) return binary = inherited;
  }
  // The host's deployment target always, whether a build script's (an app's macOS minimum) or not: its own target directory.
  const own = { ...process.env };
  delete own.MACOSX_DEPLOYMENT_TARGET;
  const env = withHostDeployment(own);
  for (const name of ['CARGO_BUILD_TARGET', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTFLAGS', 'RUSTDOCFLAGS']) delete env[name];
  for (const name of ['RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_BUILD_RUSTC_WRAPPER', 'CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER']) {
    if (env[name] && basename(env[name]) === 'clippy-driver') delete env[name];
  }
  delete env.CLIPPY_ARGS;
  // A helper another process checked from these same inputs: a record named by the digest of what the build reads
  // (`helperInputs`, never trusted by time), naming a capture whose bytes still have the digest its name gives.
  const checked = helperCapture(directory, suffix, helperInputs(env));
  if (checked) return binary = checked;
  // Else a tool set's whose inputs are this checkout's, and Cargo only after it (LLP 1174 D5).
  if (fromSet) {
    const set = fromSets('exact-filesystem');
    if (set) return binary = set.path;
    if (rustMissing()) throw new RustMissing('exact-filesystem');
  }
  const target = resolve(directory, `debug/exact-filesystem${suffix}`);
  // A separate tooling target also permits calls from an active app Cargo
  // build script: the helper has no compiler/app dependency and never waits
  // on that app build directory lock. Otherwise Cargo checks sources, lockfile
  // and toolchain when no checked capture is available.
  // An mtime-only shortcut can silently reuse an obsolete helper dependency.
  // Cargo protects compilation, but releases its lock before we can exec.
  // Another profile can replace its public binary in that gap. Hold this
  // bootstrap claim through capture, then execute immutable captured bytes.
  // This is not the helper's stream lock; a verifiably dead builder can be replaced.
  mkdirSync(directory, { recursive: true });
  const claim = resolve(directory, '.bootstrap.lock'), owner = `${process.pid}-${randomBytes(12).toString('hex')}`;
  const releaseTicket = buildTicket(resolve(directory, '.bootstrap.claims'), owner);
  try { claimBuild(claim, owner); } catch (error) { releaseTicket(); throw error; }
  let held = true;
  const release = () => {
    if (!held) return;
    held = false;
    process.removeListener('exit', release);
    try { if (existsSync(claim) && readFileSync(claim, 'utf8') === owner) rmSync(claim); }
    finally { releaseTicket(); }
  };
  process.once('exit', release);
  try {
    // A builder ahead of us may have published a capture. Inputs may have changed while we waited.
    const inputs = helperInputs(env), record = inputs && resolve(directory, `checked-${inputs}`);
    const checked = helperCapture(directory, suffix, inputs);
    if (checked) return binary = checked;
    const build = () => spawnSync('cargo', ['build', '--quiet', '--locked', '--offline', '-p', 'exact-filesystem', '--target-dir', directory], { cwd: root, env, encoding: 'utf8' });
    let built = build();
    // Offline Cargo resolves the whole workspace's lock, so one crate missing from Cargo's cache stops even this
    // small build (a clean CI worker's: "no matching package named `wat` found"). Fetch the lock's sources once
    // and build again, as an app's build does (tools/browser/app.mjs buildCommand).
    if (built.status !== 0 && OFFLINE_MISSING.test(built.stderr ?? '')) {
      console.error(`exact2's Cargo sources are not all fetched; fetching the locked ones (cargo fetch --locked --manifest-path ${resolve(root, 'Cargo.toml')}) and building the filesystem helper again`);
      const fetched = spawnSync('cargo', ['fetch', '--locked'], { cwd: root, env, stdio: ['ignore', 'inherit', 'inherit'] });
      if (fetched.status === 0) built = build();
    }
    if (built.error) throw built.error;
    if (built.status !== 0) throw new Error(built.stderr || `could not build exact-filesystem (status ${built.status}, signal ${built.signal ?? 'none'})`);
    const bytes = readFileSync(target), digest = createHash('sha256').update(bytes).digest('hex');
    const captured = resolve(directory, `exact-filesystem-${digest}${suffix}`);
    if (!existsSync(captured)) {
      const temporary = `${captured}.${owner}.tmp`;
      try {
        writeFileSync(temporary, bytes, { flag: 'wx', mode: 0o755 });
        renameSync(temporary, captured);
      } finally { rmSync(temporary, { force: true }); }
    }
    binary = captured;
    // Recorded only when the inputs are what they were before the build: an edit while it ran could be in either.
    if (record && helperInputs(env) === inputs) {
      const temporary = `${record}.${owner}.tmp`;
      try { writeFileSync(temporary, basename(captured)); renameSync(temporary, record); } catch { rmSync(temporary, { force: true }); }
    }
    return captured;
  } finally { release(); }
}

function helperCapture(directory, suffix, inputs) {
  if (inputs) try {
    const named = readFileSync(resolve(directory, `checked-${inputs}`), 'utf8').trim();
    const digest = new RegExp(`^exact-filesystem-([0-9a-f]{64})${suffix.replace('.', '\\.')}$`).exec(named)?.[1];
    const captured = resolve(directory, named);
    if (digest && createHash('sha256').update(readFileSync(captured)).digest('hex') === digest) return captured;
  } catch { /* none checked yet */ }
}

/** The digest of what building the helper with `env` reads: its crate's files, the workspace manifest, lock and
 * toolchain pin, the compiler Cargo runs and Cargo's configuration (the checkout's, its parents', `CARGO_HOME`'s), with
 * the platform it is built for; null where the checkout has no helper crate to read. */
function helperInputs(env) {
  const hash = createHash('sha256').update(`${process.platform} ${process.arch} ${HOST_MACOS}\n`);
  const files = (dir) => readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))
    .flatMap((entry) => entry.isDirectory() ? files(resolve(dir, entry.name)) : [resolve(dir, entry.name)]);
  let crate;
  try { crate = files(resolve(root, 'filesystem')); } catch { return null; }
  hash.update(`${env.RUSTUP_TOOLCHAIN ?? ''}\n${compilerIdentity(env)}\n`);
  const configs = [];
  for (let at = root; ; at = dirname(at)) { configs.push(resolve(at, '.cargo/config.toml'), resolve(at, '.cargo/config')); if (at === dirname(at)) break; }
  const home = process.env.CARGO_HOME ?? resolve(homedir(), '.cargo');
  for (const path of [...crate, ...['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml'].map((f) => resolve(root, f)), ...configs, resolve(home, 'config.toml'), resolve(home, 'config')]) {
    hash.update(`${path}\n`);
    try { hash.update(readFileSync(path)); } catch { hash.update('missing'); }
    hash.update('\n');
  }
  return hash.digest('hex').slice(0, 32);
}

// What `rustc -vV` says of the compiler Cargo would run with `env` from the checkout: by `RUSTC`, or the toolchain
// rustup resolves there, which names its release and commit, so a `stable` that an update moved is another compiler.
// One process asks once (about 20 ms through rustup); `build.rustc` in a Cargo config is hashed as the file only.
let compiler;

function compilerIdentity(env) {
  const rustc = env.RUSTC || env.CARGO_BUILD_RUSTC || 'rustc';
  if (compiler?.rustc !== rustc) {
    const run = spawnSync(rustc, ['-vV'], { cwd: root, env, encoding: 'utf8' });
    compiler = { rustc, identity: `${rustc}\n${run.status ?? run.error?.code}\n${run.stdout ?? ''}` };
  }
  return compiler.identity;
}

/** The wait for the helper's build claim. It ends when the owner releases the claim, and
 * has no duration while that process runs: callers take the claim in turn, some two hundred
 * of them in a cold workspace check, and a fixed bound fails everything still in line
 * together on a loaded Mac. `unowned` bounds only the state with nobody to wait on: a
 * malformed claim that names no process. A claim whose owner has verifiably exited
 * is taken over immediately. `now` is the clock that bound reads; a test advances it. */
export const helperBuildWait = { now: () => Date.now(), unowned: 60_000 };

const readClaim = (path) => {
  try { return readFileSync(path, 'utf8'); } catch (error) { if (error.code === 'ENOENT') return null; throw error; }
};

const pidRuns = (pid) => {
  try { process.kill(pid, 0); return true; } catch (error) { return error.code !== 'ESRCH'; }
};

// A killed builder's pid comes round again: a process that started after the claim was
// written is not its owner. `lstart` has whole seconds. Where `ps` cannot say (Windows),
// or the claim has gone, a running pid is believed. So is the pid of a claim seconds
// old, which no pid has had time to come round to: that spares the line of callers a
// `ps` each at every turn.
function pidRecycled(pid, claim) {
  let written;
  try { written = statSync(claim).mtimeMs; } catch { return false; }
  if (Date.now() - written < 10_000) return false;
  const ps = spawnSync('ps', ['-o', 'lstart=', '-p', String(pid)], { encoding: 'utf8', env: { ...process.env, LC_ALL: 'C' } });
  return Date.parse(ps.stdout?.trim() ?? '') > written + 1000;
}

// Bakery tickets serialize bootstrap acquisition and recovery without removing another
// live caller's claim. Each caller publishes choosing, then its ordered ticket atomically.
function buildTicket(directory, owner) {
  mkdirSync(directory, { recursive: true });
  const mine = resolve(directory, owner), ready = `${mine}.ready`;
  let held = true;
  const release = () => {
    if (!held) return;
    held = false;
    process.removeListener('exit', release);
    rmSync(mine, { force: true }); rmSync(ready, { force: true });
  };
  const owners = () => readdirSync(directory).filter(name => /^\d+-[0-9a-f]{24}$/.test(name));
  const recycled = new Map();
  const live = name => {
    const pid = Number(name.split('-')[0]);
    if (!pidRuns(pid)) return false;
    const now = Date.now(), before = recycled.get(name);
    if (!before || now - before.at > 10_000) recycled.set(name, { at: now, value: pidRecycled(pid, resolve(directory, name)) });
    return !recycled.get(name).value;
  };
  // Empty (including a writer interrupted while publishing) means choosing.
  const ticket = name => Number(readClaim(resolve(directory, name))) || 0;
  writeFileSync(mine, '', { flag: 'wx' });
  process.once('exit', release);
  try {
    const number = owners().filter(live).reduce((max, name) => Math.max(max, ticket(name)), 0) + 1;
    writeFileSync(ready, String(number), { flag: 'wx' }); renameSync(ready, mine);
    const pause = new Int32Array(new SharedArrayBuffer(4));
    for (;;) {
      const waiting = owners().some(name => {
        if (name === owner || !live(name)) return false;
        const value = ticket(name);
        return value === 0 || value < number || (value === number && name < owner);
      });
      if (!waiting) return release;
      helperBuildWait.now();
      Atomics.wait(pause, 0, 0, 25);
    }
  } catch (error) { release(); throw error; }
}

// One condition, the claim is free, and one bound, `unowned`. Nothing notifies, so it polls.
function claimBuild(claim, owner) {
  const pause = new Int32Array(new SharedArrayBuffer(4));
  let seen, since, recycled;
  for (;;) {
    try { writeFileSync(claim, owner, { flag: 'wx' }); return; }
    catch (error) { if (error.code !== 'EEXIST') throw error; }
    const text = readClaim(claim);
    if (text === null) continue; // released between the two calls
    const now = helperBuildWait.now(), pid = Number(/^(\d+)-[0-9a-f]{24}$/.exec(text)?.[1]);
    if (text !== seen) { seen = text; since = now; recycled = pid > 0 && pidRuns(pid) && pidRecycled(pid, claim); }
    const running = pid > 0 && !recycled && pidRuns(pid);
    if (pid > 0 && !running) {
      // Move the observed claim aside, compare its token, and preserve a replacement.
      // Never unlink a path on the strength of an earlier read of it.
      const aside = `${claim}.${owner}.dead`;
      try { renameSync(claim, aside); } catch (error) { if (error.code === 'ENOENT') continue; throw error; }
      if (readClaim(aside) !== text) {
        try { linkSync(aside, claim); } catch (error) { if (error.code !== 'EEXIST') throw error; }
      }
      rmSync(aside, { force: true });
      continue;
    }
    if (!running && now - since >= helperBuildWait.unowned) {
      const why = pid > 0 ? `pid ${pid} ${recycled ? 'is a later process, not its builder' : 'has stopped'}` : `it reads ${JSON.stringify(text)}, which names no process`;
      throw new Error(`filesystem helper: nothing has been building it for ${Math.round((now - since) / 1000)} s, yet its build claim is held (${claim}: ${why}). This is the tooling's own helper, not the code being built. A malformed claim cannot be recovered automatically. Remove it after verifying no builder owns it, or set EXACT_FILESYSTEM_HELPER to this checkout's intact digest-named capture.`);
    }
    Atomics.wait(pause, 0, 0, 25);
  }
}

export function filesystemErrorCode(errno, platform = process.platform) {
  const codes = platform === 'win32'
    ? {2:'ENOENT',3:'ENOENT',4:'EMFILE',5:'EACCES',32:'EBUSY',33:'EBUSY',80:'EEXIST',183:'EEXIST',145:'ENOTEMPTY',206:'ENAMETOOLONG',112:'ENOSPC',1117:'EIO'}
    : {2:'ENOENT',13:'EACCES',1:'EPERM',5:'EIO',24:'EMFILE',23:'ENFILE'};
  return codes[errno] ?? 'EXACT_FS_REFUSED';
}

function decode(response) {
  if (!response.error) return response.value;
  const error = new Error(response.error);
  // Windows reports Win32 error codes; 5 is access denied rather than Unix EIO.
  error.code = filesystemErrorCode(response.errno);
  throw error;
}

const request = (input) => ({ ...input, token: randomBytes(24).toString('hex') });

export function filesystem(input) {
  // A game asset tree includes every GPU texture family; base64 also adds a
  // third to the on-disk size. A 210 MiB native bundle exceeds a 256 MiB reply.
  const result = spawnSync(executable(), [], { input: `${JSON.stringify(request(input))}\n`, encoding: 'utf8', maxBuffer: 512 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`exact-filesystem exited before replying (status ${result.status}, signal ${result.signal ?? 'none'})${result.stderr ? `: ${result.stderr}` : ''}`);
  return decode(JSON.parse(result.stdout));
}

/** Every file under `root` (null when it is absent), read in pages: one reply cannot hold a large tree. */
export function filesystemTree(root, limit = 64 * 1024 * 1024) {
  const files = new Map();
  for (let page = filesystem({ op: 'tree', root, optionalRoot: true, limit }); page; ) {
    const rest = [];
    for (const [name, bytes] of Object.entries(page)) if (bytes === null) rest.push(name); else files.set(name, Buffer.from(bytes, 'base64'));
    if (!rest.length) return files;
    page = filesystem({ op: 'tree', root, limit, paths: rest });
  }
  return null;
}

// HTTP reads share a resident process: per-read exec can stall in macOS
// executable assessment. Idle pipes do not keep Bun alive; pending reads do.
// Parent exit terminates its helper, including one still awaiting OS startup.
let reader, closes = 0;

/** Ends the resident reader now (it would otherwise live until this process exits). */
export function closeFilesystemReader() {
  closes++;
  reader?.close();
  reader = undefined;
}

export function filesystemRead(input) {
  if (input.op !== 'get') return Promise.reject(new Error('read session only accepts get'));
  // A helper that exits with reads pending (killed, or crashed) answered none of them, and a caller would take the
  // failure for a missing file (serve.mjs's 404). A get changes nothing, so each is asked once more of a fresh
  // helper; a second exit is the read's failure. A read a close (`closeFilesystemReader`) came after is not asked
  // again, whichever was seen first, the close or the exit: nothing starts a helper after the close.
  const at = closes;
  return (reader ??= createReader()).send(input).catch((error) => {
    if (error.code !== READER_EXITED || closes !== at) throw error;
    return (reader ??= createReader()).send(input);
  });
}

const READER_EXITED = 'EXACT_FS_READER_EXITED';

function createReader() {
  const child = spawn(executable(), ['--serve-reads'], {stdio:['pipe','pipe','pipe']});
  const lines = createInterface({input:child.stdout});
  const stop = () => child.kill();
  process.once('exit', stop);
  const pending = [];
  let failure, stderr = '', referenced = true;
  const reference = active => {
    // Concurrent reads share one liveness reference. Repeated stderr.ref()
    // calls on Bun can otherwise leave the idle reader keeping its parent alive.
    if (referenced === active) return;
    referenced = active;
    for (const handle of [child, child.stdout, child.stderr]) handle[active ? 'ref' : 'unref']();
  };
  const fail = error => {
    if (failure) return;
    failure = error;
    if (reader === session) reader = undefined;
    for (const item of pending.splice(0)) item.reject(error);
    process.removeListener('exit', stop);
    lines.close(); child.stdin.destroy(); child.kill(); reference(false);
  };
  child.on('error', fail);
  // Its input pipe breaking (EPIPE: it exited before reading) is its exit too, whichever is seen first.
  const gone = error => fail(Object.assign(new Error(`filesystem reader exited (${error.message})`), { code: READER_EXITED, cause: error }));
  child.stdin.on('error', gone);
  child.stderr.on('data', data => { stderr = (stderr + data).slice(-8192); });
  child.on('close', (code, signal) => fail(Object.assign(new Error(`filesystem reader exited (status ${code}, signal ${signal ?? 'none'})${stderr ? `: ${stderr}` : ''}`), { code: READER_EXITED })));
  lines.on('line', line => {
    const item = pending.shift();
    if (!item) { fail(new Error('unexpected filesystem reply')); return; }
    try { item.resolve(decode(JSON.parse(line))); } catch (error) { item.reject(error); }
    if (!pending.length) reference(false);
  });
  const session = {send(input) {
    if (failure) return Promise.reject(failure);
    reference(true);
    return new Promise((resolve, reject) => {
      pending.push({resolve, reject});
      child.stdin.write(`${JSON.stringify(request(input))}\n`, error => { if (error) gone(error); });
    });
  }, close() { fail(new Error('filesystem reader closed')); }};
  reference(false);
  return session;
}

/** `body`'s result, run while holding the install lock `lock`: one process installs into a `node_modules` at a time,
 * and the others wait for as long as it takes. The lock is the OS's on a file that is never removed, released when
 * its holder's descriptor closes, so a slow install keeps it and a killed one gives it up. */
export function withInstallLock(lock, body) {
  // Required when used: the tests' fixtures copy this file without host/.
  const { takeLock } = import.meta.require('../../web/serve/build-lock.mjs');
  const release = takeLock(lock, { waitMs: Infinity });
  try { return body(); } finally { release(); }
}

/** The install lock of the `node_modules` in `dir`. */
export const installLock = (dir) => resolve(tmpdir(), `exact-install-${createHash('sha256').update(dir).digest('hex').slice(0, 16)}.lock`);

/** This checkout's node_modules, installed from its lock when it has none (a new worktree's) or when an
 * install of ours did not finish. The install is complete when node_modules has no `.exact-install` in it:
 * the directory appears with that marker already inside (made aside, then renamed into place), and only a
 * successful `bun install` removes it, so one killed partway leaves it and is installed again, while one made
 * by hand (`bun install`, deploy's capture) has none. One process installs at a time (`withInstallLock`). */
export function installedModules(modules = resolve(root, 'node_modules'), lock = installLock(root)) {
  const marker = resolve(modules, '.exact-install');
  const whole = () => existsSync(modules) && !existsSync(marker);
  if (whole() && !lockMismatches(dirname(modules)).length) return;
  withInstallLock(lock, () => {
    if (!whole()) {
      if (!existsSync(modules)) {
        const made = `${modules}.${process.pid}`;
        rmSync(made, { recursive: true, force: true });
        mkdirSync(made); writeFileSync(resolve(made, '.exact-install'), '');
        renameSync(made, modules);
      }
      console.error(`${resolve(root)}: ${existsSync(resolve(modules, '.bin')) ? 'an install of node_modules did not finish' : 'no node_modules'}; bun install --frozen-lockfile there`);
      if (spawnSync(process.execPath, ['install', '--frozen-lockfile'], { cwd: root, stdio: ['ignore', 2, 2] }).status !== 0) throw new Error(`${resolve(root)}: bun install --frozen-lockfile failed (above); run it there, then this again`);
      rmSync(marker, { force: true });
    }
    // What is installed is what `bun.lock` says (LLP 1133.001 D9): installed again from it when not, and
    // refused by name when that does not mend it.
    if (!lockMismatches(dirname(modules)).length) return;
    console.error(`${resolve(root)}: node_modules differs from bun.lock (${lockMismatches(dirname(modules)).join('; ')}); bun install --frozen-lockfile there`);
    if (spawnSync(process.execPath, ['install', '--frozen-lockfile'], { cwd: dirname(modules), stdio: ['ignore', 2, 2] }).status !== 0) throw new Error(`${dirname(modules)}: bun install --frozen-lockfile failed (above)`);
    const left = lockMismatches(dirname(modules));
    if (left.length) throw new Error(`${dirname(modules)}: node_modules still differs from bun.lock: ${left.join('; ')}`);
  });
}

/** Each package `dir/bun.lock` pins at the top of its `node_modules` that is installed at another version,
 * or not at all: a registry package's `name@version` (a workspace's, `file:`'s and `github:`'s have none to
 * compare). `[]` without a lock. */
export function lockMismatches(dir = root) {
  let lock;
  try { lock = JSON.parse(readFileSync(resolve(dir, 'bun.lock'), 'utf8').replace(/,(\s*[}\]])/g, '$1')); } catch { return []; }
  const out = [];
  for (const [key, entry] of Object.entries(lock.packages ?? {})) {
    // A nested install (`rolldown/@oxc-project/types`) is the package beside its dependent, not at the top.
    if (key.split('/').length > (key.startsWith('@') ? 2 : 1)) continue;
    // A package for one platform (its `os` or `cpu`) is installed only there.
    if (Array.isArray(entry) && entry.some(e => e && typeof e === 'object' && (e.os || e.cpu))) continue;
    const spec = Array.isArray(entry) ? entry[0] : '', at = spec.lastIndexOf('@');
    const version = at > 0 ? spec.slice(at + 1) : '';
    if (!/^\d/.test(version)) continue;
    let installed = null;
    try { installed = JSON.parse(readFileSync(resolve(dir, 'node_modules', key, 'package.json'), 'utf8')).version; } catch { /* absent */ }
    if (installed !== version) out.push(`${key} ${installed ?? 'missing'}, bun.lock ${version}`);
  }
  return out;
}

export async function filesystemLock(root, path, fn) {
  const child = spawn(executable(), [], { stdio: ['pipe', 'pipe', 'pipe'] });
  const closed = new Promise((resolve) => child.once('close', resolve));
  const lines = createInterface({ input: child.stdout });
  const pending = [];
  let failure = null, stderr = '';
  child.stderr.on('data', (data) => { stderr += data; });
  const rejectAll = (error) => { failure = error; for (const item of pending.splice(0)) item.reject(error); };
  child.on('error', rejectAll);
  child.stdin.on('error', rejectAll);
  // Fail what is pending only once its output is read: a reply written just before exiting (a held lock's refusal)
  // answers its request, as the reader's does
  child.on('close', (code, signal) => { rejectAll(new Error(`filesystem lock holder exited (status ${code}, signal ${signal ?? 'none'})${stderr ? `: ${stderr}` : ''}`)); });
  lines.on('line', (line) => {
    const item = pending.shift();
    if (!item) return;
    try { item.resolve(decode(JSON.parse(line))); } catch (error) { item.reject(error); }
  });
  const send = (input) => new Promise((resolve, reject) => {
    if (failure) return reject(failure);
    pending.push({ resolve, reject });
    child.stdin.write(`${JSON.stringify(request(input))}\n`, (error) => { if (error) rejectAll(error); });
  });
  try {
    await send({ root, op: 'lock', path });
    return await fn(send);
  } finally {
    child.stdin.end();
    await closed;
    lines.close();
  }
}
