import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runtimeAssets } from '../build.mjs';

test('the manifest includes the complete baked asset closure and refuses an omission', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'exact-manifest-'));
  try {
    await mkdir(join(dir, 'assets/records'), { recursive: true });
    const paths = ['assets/catalogue', 'assets/facts', 'assets/records/texture'];
    for (const path of paths) await writeFile(join(dir, path), path);
    const check = listed => assert.deepEqual(listed, paths, 'every runtime asset is listed');
    check(await runtimeAssets(dir));
    assert.throws(() => check((awaited => awaited.slice(1))(paths)), /runtime asset/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('an embedding delivery includes its host once', async () => {
  const bytes = await Bun.file('game/fixtures/bridge/web/dist/bytes.json').json();
  if (!bytes.sourceModules) return;
  const rows = Object.values(bytes.sourceModules).flat();
  const check = entries => assert.equal(entries.filter(row => row.file === 'host.mjs').length, 1, 'one bundled host per embedding delivery');
  check(rows);
  assert.throws(() => check([...rows, { file: 'host.mjs' }]), /one bundled host/);
});
