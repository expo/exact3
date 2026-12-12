// What ships a copy of a starter (LLP 1183.009 O4, O5): with no file edited, one copy passes
// `ship` twice and moves its engine line, another proves and builds a development page, and a
// copy made a member of the engine's workspace passes `test`. Each builds the engine in the
// copy's own directory and the delivery pages besides, which takes minutes, so this runs
// hourly, with `GAME_COPIES=ship`; the laws of a copy are checked in `game/dev/tests`. The member
// copy is made in a directory this check makes, and no other directory is removed.
import { afterAll, describe, test } from 'bun:test';
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { BODIES, main } from '../dev/tool.mjs';
import { scaffold } from '../dev/new.mjs';
import { ship, stableAllowance } from '../dev/ship.mjs';
import { ENGINE, git, scratch, stateOf, withMember } from '../dev/tests/games.mjs';

const read = (...path) => readFileSync(join(...path), 'utf8'), status = () => git(ENGINE, 'status', '--porcelain', '--untracked-files=all');
const root = scratch('ship'), state = stateOf(), commands = { ...BODIES, ship }, { commit } = state(ENGINE);
afterAll(root.remove);

test.serial('a 3D copy takes the stable allowance for each quality', async () => {
  const starter = (await import('./3d/page.mjs')).default;
  const records = JSON.parse(read(ENGINE, 'game/web/bytes-recorded.json'));
  const before = process.env.EXACT_3D_QUALITY;
  try {
    for (const [quality, key] of [['high', 'starter-3d-stable'], ['low', 'starter-3d-low-stable']]) {
      process.env.EXACT_3D_QUALITY = quality;
      const expected = records[key].tierAllowance;
      assert.deepEqual(await stableAllowance(ENGINE, starter.tier), ['--record-allowance', String(expected.bytes), expected.for]);
    }
  } finally {
    if (before === undefined) delete process.env.EXACT_3D_QUALITY;
    else process.env.EXACT_3D_QUALITY = before;
  }
});

describe.skipIf(process.env.GAME_COPIES !== 'ship')('a copy of each starter ships with no file edited', () => {
  for (const kind of readdirSync(import.meta.dir).filter(kind => existsSync(join(import.meta.dir, kind, 'page.mjs'))).sort()) {
    const starter = join(import.meta.dir, kind);

    test(`${kind}: one copy ships twice and moves its line, and another proves and builds a development page`, async () => {
      const before = status(), [skiff, heron] = ['skiff', 'night-heron'].map(name => scaffold({ engine: ENGINE, dir: join(root.dir, kind, name), kind, state }).dir);
      // A toolchain the environment names is not built in place of the pinned nightly.
      await main(['--dir', skiff, 'ship'], { state, commands, env: { ...process.env, EXACT_GAME_WEB_TOOLCHAIN: 'stable' } });
      const records = JSON.parse(read(skiff, 'page-records.json'));
      const suffix = kind === '3d' && process.env.EXACT_3D_QUALITY === 'low' ? '-low' : '';
      const name = `skiff${suffix}`;
      assert.deepEqual(Object.keys(records).sort(), [`${name}-nightly`, `${name}-stable`]);
      const source = (await import(join(starter, 'page.mjs'))).default;
      const expected = JSON.parse(read(ENGINE, 'game/web/bytes-recorded.json'))[`${source.name}${suffix}-stable`];
      assert.deepEqual(records[`${name}-stable`].tierAllowance, expected.tierAllowance);
      assert(existsSync(join(skiff, 'web/dist/index.html')), 'the directory to publish holds the page');
      await main(['--dir', skiff, 'ship'], { state, commands });
      assert.deepEqual(JSON.parse(read(skiff, 'page-records.json')), records, 'a second delivery is held to the first record and records nothing');
      const manifest = read(skiff, 'Cargo.toml'), lock = read(skiff, 'Cargo.lock');
      await main(['--dir', skiff, 'engine', commit], { state, commands });
      assert.deepEqual([read(skiff, 'Cargo.toml'), read(skiff, 'Cargo.lock')], [manifest, lock], 'a move to the commit a game is at writes what `new` wrote');
      await main(['--dir', heron, 'prove'], { state, commands });
      const page = Bun.spawn([process.execPath, 'game/web/build.mjs', '--game', heron, '--development'], { cwd: ENGINE, stdout: 'inherit', stderr: 'inherit' });
      assert.equal(await page.exited, 0, 'the development page of a copy builds');
      assert(existsSync(join(heron, 'web/dist/index.html')));
      assert.equal(status(), before, 'no file of the engine changed');
    }, 7_200_000);

    test(`${kind}: a member copy passes its tests, and the members list is put back`, async () => {
      const before = status();
      await withMember(ENGINE, kind, async (copy, dir) => {
        assert.equal(copy.member, 'game/Cargo.toml');
        assert(Bun.TOML.parse(read(ENGINE, 'game/Cargo.toml')).workspace.members.includes(basename(dir)) && !existsSync(join(dir, 'Cargo.lock')) && !existsSync(join(dir, 'engine')));
        assert.match(read(dir, 'Cargo.toml'), /^exact-game-core\.workspace = true$/m, 'a member inherits as a fixture does');
        await main(['--dir', dir, 'test'], { state, commands });
      });
      assert.equal(status(), before, 'no file of the engine changed');
    }, 3_600_000);
  }
});
