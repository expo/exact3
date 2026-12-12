// Where a page's build reads and writes (LLP 1183.009 O4): a member's place is the engine's,
// and a game of its own builds with its own manifest, into its own directory, against its own
// records, with the seed its description states.
import { afterAll, setDefaultTimeout, test } from 'bun:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { cargoEnv } from '../line.mjs';
import { appended, placeOf, seedHeld } from '../place.mjs';
import { ENGINE, scratch } from './games.mjs';

setDefaultTimeout(60_000); // a watchdog for a hang, and no bound on work

const root = scratch('place'), ENGINE_RECORD = join(root.dir, 'engine-records.json');
afterAll(root.remove);
writeFileSync(ENGINE_RECORD, '{"drift-nightly":{"total":1,"grow":[]}}');

test('a member builds in the engine\'s place, against the engine\'s records', () => {
  const place = placeOf({ own: false, dir: 'game/fixtures/bridge', looks: {} }, ENGINE_RECORD);
  assert.deepEqual([place.manifest, place.scratch, place.target('game/web/target'), place.target('game/target/web-nightly-x', 'nightly-x'), place.record, place.remap, place.command], ['game/Cargo.toml', 'game/target', 'game/web/target', 'game/target/web-nightly-x', ENGINE_RECORD, [], null]);
  assert.deepEqual(place.records(), { 'drift-nightly': { total: 1, grow: [] } });
});

const pinned = line => dir => cargoEnv({ own: true, dir, line }, [], { CARGO_TARGET_DIR: '/elsewhere' });

test('a standalone page keys native examples and both Wasm builds by pin, keeping its records across moves', () => {
  const dir = join(root.dir, 'skiff'), line = 'a'.repeat(40), target = join(dir, 'target', line);
  const place = placeOf({ own: true, dir }, ENGINE_RECORD, pinned(line));
  assert.deepEqual([place.manifest, place.scratch, place.target('game/web/target'), place.target('game/target/web-nightly-x', 'nightly-x'), place.record, place.remap, place.command], [join(dir, 'Cargo.toml'), target, join(target, 'web'), join(target, 'web-nightly-x'), join(dir, 'page-records.json'), [`--remap-path-prefix=${dir}=/game`], './game ship']);
  assert.equal(place.env.CARGO_TARGET_DIR, target);
  const moved = placeOf({ own: true, dir }, ENGINE_RECORD, pinned('b'.repeat(40)));
  assert.equal(moved.record, place.record);
  assert.notEqual(moved.env.CARGO_TARGET_DIR, target);
  assert.notEqual(moved.target(), place.target());
  assert.notEqual(moved.target('', 'nightly-x'), place.target('', 'nightly-x'));
  assert.deepEqual(place.records(), {}, 'a game that has shipped nothing has no record yet');
  for (const field of ['looks', 'assets']) assert.throws(() => placeOf({ own: true, dir, [field]: {} }, ENGINE_RECORD), new RegExp(`page\\.mjs states ${field}, and a game that is its own workspace does not build the engine's checker yet; fix: make the game a member`));
});

test('a description\'s seed is the schema\'s, and a game of its own states one', () => {
  const schema = 'export const tickRate = 60;\nexport const seed = 7n;\n', own = { own: true, dir: '/game' };
  assert.equal(seedHeld(schema, { ...own, seed: 7 }), schema);
  assert.equal(seedHeld(schema, { ...own, seed: 7n }), schema);
  assert.equal(seedHeld(schema, { own: false, dir: 'game/fixtures/bridge' }), schema, 'a member may leave its seed to its schema');
  assert.throws(() => seedHeld(schema, own), /\/game\/page\.mjs states no seed; fix: add seed: 7$/);
  assert.throws(() => seedHeld(schema, { ...own, seed: 8 }), /states the seed 8, and the game's schema example prints 7; fix: write seed: 7 in page\.mjs, or give exact_game_web::schema::print the seed 8/);
  assert.throws(() => seedHeld(schema, { own: false, dir: 'game/fixtures/bridge', seed: 8 }), /states the seed 8, and the game's schema example prints 7/);
  for (const seed of [-1, 1.5, '7', 2n ** 64n]) assert.throws(() => seedHeld(schema, { ...own, seed }), /seed is not a whole number a world starts from; fix: write seed: 1, or a BigInt up to 64 bits/);
  assert.throws(() => seedHeld('export const tickRate = 60;\n', { ...own, seed: 7 }), /states the seed 7, and the game's schema example prints none/);
});

test('a first record is appended as the file writes a row, and every row before it keeps its bytes', () => {
  const row = { total: 174330, grow: [], tierAllowance: { bytes: 10240, for: 'the prebuilt std, "quoted"' } }, plain = { total: 152000, grow: [] };
  const rows = '{\n  "drift-nightly": {\n    "total": 1,\n    "grow": [\n      {"bytes": 2, "for": "one line an entry"}\n    ]\n  }\n}\n';
  const one = appended(rows, 'skiff-stable', row), two = appended(one, 'skiff-nightly', plain);
  assert.equal(one, `${rows.slice(0, -3)},\n  "skiff-stable": {\n    "total": 174330,\n    "grow": [],\n    "tierAllowance": {"bytes": 10240, "for": "the prebuilt std, \\"quoted\\""}\n  }\n}\n`);
  assert.equal(two, `${one.slice(0, -3)},\n  "skiff-nightly": {\n    "total": 152000,\n    "grow": []\n  }\n}\n`);
  assert.deepEqual(JSON.parse(two), { ...JSON.parse(rows), 'skiff-stable': row, 'skiff-nightly': plain });
  assert.equal(appended('', 'skiff-nightly', plain), '{\n  "skiff-nightly": {\n    "total": 152000,\n    "grow": []\n  }\n}\n', 'a game that has shipped nothing begins its file');
  // The engine's own records: the file as it is, and then the row.
  const engine = readFileSync(join(ENGINE, 'game/web/bytes-recorded.json'), 'utf8'), grown = appended(engine, 'a-first-record', plain);
  assert(grown.startsWith(engine.slice(0, -3)) && grown.length === engine.length + ',\n  "a-first-record": {\n    "total": 152000,\n    "grow": []\n  }'.length);
  // Seeded: the whole file written again from its values moves the rows that were there.
  assert(!JSON.stringify({ ...JSON.parse(engine), 'a-first-record': plain }, null, 2).startsWith(engine.slice(0, -3)));
  assert.throws(() => appended(engine, 'nightly', plain), /already holds a "nightly" row/);
  assert.throws(() => appended('[]\n', 'nightly', plain), /is not rows by name; fix: /);
  const place = placeOf({ own: true, dir: join(root.dir, 'skiff') }, ENGINE_RECORD, pinned('a'.repeat(40)));
  assert.equal(place.appended('skiff-nightly', plain), appended('', 'skiff-nightly', plain));
  assert.equal(placeOf({ own: false, dir: 'game/fixtures/bridge' }, ENGINE_RECORD).appended('bridge-nightly', plain), '{"drift-nightly":{"total":1,"grow":[]},\n  "bridge-nightly": {\n    "total": 152000,\n    "grow": []\n  }\n}\n');
});
