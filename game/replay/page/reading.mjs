import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// What the replay crate's reader and a replay from tick zero add to the first game's page:
// the check page (this directory's crate) and the page's own wasm, each built as a delivery
// is built (the pinned nightly, the standard library rebuilt for size, panics that abort at
// once), compared under brotli and by function from the ledger, largest first.
//
//     bun game/replay/page/reading.mjs [count of functions, 40]
//
// Run from the repository's root. The page's JavaScript is the same with or without the
// check page's calls, so what the wasm adds is what the page adds.
//
// It then holds a capsule's input contract across builds with the first game's kept capsule
// (`lantern-field.capsule.hex`, recorded natively): the check page, a delivery build with no
// declared names, replays it to its pinned hash and refuses the text form (E0938); it records
// the same session, and a native build opens that capsule and replays it to the same hash
// (`tests/contract.rs`, run here).
import { cargoArtifact } from '../../scripts/artifact.mjs';
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { resolve } from 'node:path';
import { brotliCompressSync } from 'node:zlib';
import { NIGHTLY, NIGHTLY_CARGO, NIGHTLY_RUSTC, toolchainEnv, functionKind, refusalSources, refusalTable } from '../../web/build.mjs';
import { stripNames, ledger } from '../../web/build-ledger.mjs';

const shown = Number(process.argv[2] ?? 40);
const { wasm: base } = toolchainEnv({ name: NIGHTLY, nightly: true }, process.env);
const output = (args, env) => {
  const child = Bun.spawnSync(args, { env, stderr: 'inherit' });
  assert.equal(child.exitCode, 0, args.join(' '));
  return child.stdout.toString().trim();
};
const sysroot = output(['rustc', '--print', 'sysroot'], base);
const remaps = [[homedir(), '/home'], [resolve('.'), '/src'], [sysroot, '/rust/sysroot']];
const target = resolve(`game/target/web-${NIGHTLY}`);
const env = {
  ...base, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? '4', CARGO_TARGET_DIR: target,
  CARGO_ENCODED_RUSTFLAGS: [...remaps.map(([a, b]) => `--remap-path-prefix=${a}=${b}`), ...NIGHTLY_RUSTC].join('\x1f'),
  CARGO_PROFILE_RELEASE_STRIP: 'debuginfo', CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z',
};
async function built(pkg, extra = []) {
  const path = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', pkg, '--target', 'wasm32-unknown-unknown', '--release', '--locked', ...NIGHTLY_CARGO, ...extra],
    { name: pkg.replaceAll('-', '_'), kind: 'cdylib', extension: 'wasm' }, { env });
  const named = await readFile(path);
  const counted = ledger(named), stripped = stripNames(named);
  return { raw: stripped.length, brotli: brotliCompressSync(stripped).length, counted, stripped, exports: (await WebAssembly.compile(stripped)) };
}
const page = await built('exact-game-lantern-field'), check = await built('exact-game-replay-page');
const exported = m => WebAssembly.Module.exports(m.exports).map(e => e.name).sort();
const missing = exported(page).filter(name => !exported(check).includes(name));
assert.deepEqual(missing, [], `the check page lacks the page's exports: ${missing.join(', ')}`);
assert(exported(check).includes('replay'), 'the check page exports no replay');
// A delivery carries each refusal as its code: no sentence of the replay's table is in the wasm.
const [, count] = refusalSources({}).find(([path]) => path === 'game/replay/src/refusal.rs');
const table = refusalTable(await readFile('game/replay/src/refusal.rs', 'utf8'), count);
const words = Object.values(table).flatMap(({ template }) => template.split(/\{[^}]*\}/)).filter(piece => piece.length >= 16);
const held = words.filter(piece => check.stripped.includes(Buffer.from(piece)));
assert.deepEqual(held, [], `the check page holds replay refusal sentences: ${held.join(' | ')}`);
// The kept capsule's world hash at its end, as `tests/contract.rs` pins it.
const END = 0x4b80f37851f1ae71n;
const { instance } = await WebAssembly.instantiate(check.stripped, {});
const x = instance.exports, session = x.session_new(0, 0n);
const call = (name, bytes = []) => {
  const at = x.allocate(session, bytes.length);
  new Uint8Array(x.memory.buffer, at, bytes.length).set(bytes);
  return x[name](session);
};
const receipt = () => Buffer.from(new Uint8Array(x.memory.buffer, x.output(session), x.output_len(session)));
const kept = Buffer.from((await readFile('game/replay/page/lantern-field.capsule.hex', 'utf8')).replace(/\s/g, ''), 'hex');
assert.equal(BigInt.asUintN(64, call('replay', kept)), END, 'the check page replays the natively recorded capsule to its pin');
assert.equal(call('replay', Buffer.from('exact3-capsule-4\n')), 0n, 'the check page refuses the text form');
assert(receipt().includes(Buffer.from('E0938')), `the text form's refusal is E0938: ${receipt()}`);
assert.equal(call('record'), 0, "the check page records the kept capsule's session");
const recorded = receipt(), path = resolve('game/target/replay-page/delivery.capsule');
assert.notDeepEqual(recorded, kept, 'a delivery records no names');
await mkdir(resolve('game/target/replay-page'), { recursive: true });
await writeFile(path, recorded);
const native = Bun.spawnSync(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-replay-page', '--test', 'contract', '--',
  '--ignored', '--exact', 'a_capsule_a_delivery_recorded_opens_natively'], { env: { ...process.env, REPLAY_DELIVERY_CAPSULE: path }, stderr: 'inherit' });
process.stderr.write(native.stdout);
assert.equal(native.exitCode, 0, 'a native build opens the capsule the check page recorded');
const byName = counted => counted.functions.reduce((m, f) => m.set(f.name, (m.get(f.name) ?? 0) + f.bytes), new Map());
const [before, after] = [byName(page.counted), byName(check.counted)];
const functions = [...new Set([...before.keys(), ...after.keys()])]
  .map(name => ({ name, kind: functionKind(name), bytes: (after.get(name) ?? 0) - (before.get(name) ?? 0) }))
  .filter(f => f.bytes).sort((a, b) => b.bytes - a.bytes || a.name.localeCompare(b.name));
const rows = Object.fromEntries([...new Set([...Object.keys(page.counted.rows), ...Object.keys(check.counted.rows)])].sort()
  .map(row => [row, (check.counted.rows[row] ?? 0) - (page.counted.rows[row] ?? 0)]).filter(([, n]) => n));
const kinds = functions.reduce((m, f) => ({ ...m, [f.kind]: (m[f.kind] ?? 0) + f.bytes }), {});
// What a recording under `history` and under `rolling` adds to the check page, which links a
// recorder already: the check page built again with one call more, which records the kept
// session through a history or a rolling recorder (`src/script.rs`), its flag given to the
// check page alone, so nothing else is built again. Each capsule it makes is replayed by the
// same page's reader to the kept session's hash; the seed `drop`, a history that drops the
// last press, must replay elsewhere.
const recordUnder = async (kind, flags = []) => {
  const cfg = ['--cfg', `replay_page="${kind}"`, ...flags].map(f => JSON.stringify(f)).join(', ');
  const flag = `profile.release.package.exact-game-replay-page.rustflags=[${cfg}]`;
  const read = await built('exact-game-replay-page', ['-Zprofile-rustflags', '--config', flag]);
  const { instance: { exports: y } } = await WebAssembly.instantiate(read.stripped, {});
  const s = y.session_new(0, 0n);
  assert.equal(y.under(s), 0, `the check page records the kept session under ${kind}`);
  const made = Buffer.from(new Uint8Array(y.memory.buffer, y.output(s), y.output_len(s)));
  const at = y.allocate(s, made.length);
  new Uint8Array(y.memory.buffer, at, made.length).set(made);
  return { read, hash: BigInt.asUintN(64, y.replay(s)) };
};
const under = {};
for (const kind of ['history', 'rolling']) {
  const { read, hash } = await recordUnder(kind);
  assert.equal(hash, END, `the check page's ${kind} capsule replays to the kept session's hash`);
  under[kind] = { raw: read.raw - check.raw, brotli: read.brotli - check.brotli };
}
const dropped = await recordUnder('history', ['--cfg', 'replay_page_drop']);
assert.notEqual(dropped.hash, END, 'the seed that drops a press is refused: its capsule replays to the kept hash');
console.log(JSON.stringify({
  toolchain: NIGHTLY, under, contract: { end: '0x' + END.toString(16), recorded: recorded.length, kept: kept.length }, page: { raw: page.raw, brotli: page.brotli }, check: { raw: check.raw, brotli: check.brotli },
  adds: { raw: check.raw - page.raw, brotli: check.brotli - page.brotli }, kinds, rows,
  functions: functions.slice(0, shown), removed: functions.filter(f => f.bytes < 0).slice(-shown),
}, null, 1));
