import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { assertContentExports, currentAssets, runtimeAssets, selectGame, verifyByteTable } from '../build.mjs';
import { placeOf } from '../../dev/place.mjs';
import { instrument, probing } from './inject.mjs';

test('a look override reaches the same directory through a symlink to the game', async () => {
  const root = await mkdtemp(join(await realpath(tmpdir()), 'exact-looks-'));
  try {
    const game = join(root, 'nested/game'), link = join(root, 'link'), looks = join(root, 'rows');
    await mkdir(game, { recursive: true });
    await symlink(game, link, 'dir');
    await writeFile(join(game, 'Cargo.toml'), '[package]\nname = "painted"\n[workspace]\n');
    await writeFile(join(game, 'page.mjs'), "export default { name: 'painted', package: 'painted', title: 'Painted', tier: 'simple', keys: {}, start: options => ({}) };");
    const page = await selectGame(['--game', link, '--looks', looks]);
    const place = placeOf(page, undefined, dir => ({ CARGO_TARGET_DIR: join(dir, 'target') }));
    assert.equal(join(dirname(place.manifest), page.looks), looks);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test('both check workers select the requested probe and fetch the main look part', async () => {
  const worker = (await Bun.file('game/web/worker.mjs').text()).replace('PAGE_START', "{ path: './looks' }");
  const host = await Bun.file('game/web/host.mjs').text(), html = await Bun.file('game/fixtures/look-rows/web/index.html').text();
  for (const check of [instrument(host, worker, '', html), probing(host, worker, html)]) {
    const start = check.worker.indexOf('const { canvas, facts, options } = data;');
    assert(start > 0 && check.worker.indexOf('options.wasm') > start, 'only the start message can select the probe module');
    const prepare = check.host.slice(check.host.indexOf('workerOptions.origin ='), check.host.indexOf('/* PAGE_STORE_OPTIONS */'));
    const select = check.worker.match(/fetch\(new URL\((options\.wasm .*?), import.meta.url\)/)[1];
    const choose = new Function('location', 'workerOptions', `${prepare} const options = workerOptions; return ${select}`);
    assert.equal(choose({ search: '?wasm=probe.wasm' }, {}), './probe.wasm');
    assert.equal(choose({ search: '' }, {}), '../fixture.wasm');
    assert(check.worker.includes("{ path: './looks' }"));
    const url = check.worker.match(/new URL\('([^']*\/looks)', import.meta.url\)/)?.[1];
    assert.equal(new URL(url, 'https://page.invalid/game/check/worker.mjs').pathname, '/game/looks');
  }
});

test('content pages require the exports the worker uses at startup', () => {
  const game = { name: 'painted', assets: 'pictures', looks: 'styles' };
  const pictures = ['content', 'pictures_facts', 'shelve', 'record', 'absent', 'upload', 'arrived'];
  assertContentExports(game, pictures, false);
  assertContentExports(game, [...pictures, 'looks'], true);
  assertContentExports({ looks: 'styles' }, ['looks'], true);
  assertContentExports({}, [], true);
  assert.throws(() => assertContentExports({ name: game.name }, ['looks'], true), /looks.*directory.*fix:/);
  for (const development of [false, true]) {
    assert.throws(() => assertContentExports({ name: game.name }, pictures, development), /pictures.*assets.*fix:/);
    assert.throws(() => assertContentExports({ name: game.name, looks: 'styles' }, ['content', 'looks'], development), /supplied.*exact_game_web::export!\(TheGame\)/);
  }
  assert.throws(() => assertContentExports(game, pictures, true), /looks.*export_looks!/);
  for (const missing of pictures) {
    const macro = missing === 'content' ? 'exact_game_web::export!' : 'exact_game_web_pictures::export!';
    assert.throws(() => assertContentExports(game, pictures.filter(name => name !== missing), false), new RegExp(`${missing}.*${macro}`));
  }
});

test('the manifest includes the complete baked asset closure and refuses an omission', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'exact-manifest-'));
  try {
    await mkdir(join(dir, 'assets/records'), { recursive: true });
    const paths = ['assets/catalogue', 'assets/facts', 'assets/records/texture'];
    for (const path of paths) await writeFile(join(dir, path), path);
    const check = listed => assert.deepEqual(listed, paths, 'every runtime asset is listed');
    check(await runtimeAssets(dir));
    assert.throws(() => check((awaited => awaited.slice(1))(paths)), /runtime asset/);
    const files = paths.map(file => ({ file, raw: file.length })), raw = files.reduce((n, f) => n + f.raw, 0);
    const verify = assets => verifyByteTable(dir, { files: [], total: { raw: 0, gzip: 0, brotli: 0 }, assets });
    await verify({ files, raw });
    for (const bad of [{ files, raw: raw + 1 }, { files: files.slice(1), raw }, { files: [...files, { file: 'assets/ghost', raw: 127 }], raw: raw + 127 }]) {
      await assert.rejects(verify(bad), /asset/);
    }
    await writeFile(join(dir, paths[0]), 'truncated');
    await assert.rejects(verify({ files, raw }), /asset/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('only records named by this bake leave the cache', async () => {
  const cache = await mkdtemp(join(tmpdir(), 'asset-cache-'));
  try {
    const list = join(cache, 'runtime-files');
    const files = ['catalogue', 'catalogue.paths', 'facts', 'model-clips', 'records/000000000000002a'];
    await mkdir(join(cache, 'records'));
    for (const name of [...files, '.lock', 'memo', 'records/000000000000002b']) await writeFile(join(cache, name), name);
    await writeFile(list, files.join('\n'));
    assert.deepEqual(await currentAssets(cache), files);
    for (const invalid of [files.slice(1), [...files, files.at(-1)], files.toReversed()]) {
      await writeFile(list, invalid.join('\n'));
      await assert.rejects(currentAssets(cache), /runtime-files/);
    }
    for (const invalid of ['../memo', 'records/../facts', '/abs', 'memo', '.lock', 'records/not-a-digest']) {
      await writeFile(list, [...files, invalid].join('\n'));
      await assert.rejects(currentAssets(cache), /runtime-files/);
    }
  } finally { await rm(cache, { recursive: true, force: true }); }
});

test('an embedding delivery includes its host once', async () => {
  const bytes = await Bun.file('game/fixtures/bridge/web/dist/bytes.json').json();
  if (!bytes.sourceModules) return;
  const rows = Object.values(bytes.sourceModules).flat();
  const check = entries => assert.equal(entries.filter(row => row.file === 'host.mjs').length, 1, 'one bundled host per embedding delivery');
  check(rows);
  assert.throws(() => check([...rows, { file: 'host.mjs' }]), /one bundled host/);
});
