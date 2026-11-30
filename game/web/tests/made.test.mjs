// The page builds from a fresh fixture, and only the missing assets start its maker.
import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';

const trees = ['missing', 'dotfile', 'empty subdirectory', 'hidden imports', 'partial'];
test.each(trees)('the page and baker agree about asset inputs (%s)', state => {
  const dir = mkdtempSync(join(tmpdir(), 'page assets '));
  const fixture = resolve('game/fixtures/easel'), assets = join(dir, 'assets');
  const maker = join(dir, 'maker.mjs'), calls = join(dir, 'calls');
  const command = `bun "${maker}"`;
  const build = () => Bun.spawnSync([process.execPath, 'game/web/build.mjs', '--game', dir, '--development'], {
    stdout: 'pipe', stderr: 'pipe', env: { ...process.env, GAME_WEB_DIST: join(dir, 'dist'), PATH: [dir, process.env.PATH].join(delimiter) },
  });
  try {
    writeFileSync(join(dir, 'bun'), '#!/bin/sh\nexit 41\n', { mode: 0o755 });
    for (const file of ['Cargo.toml', 'web/index.html']) cpSync(join(fixture, file), join(dir, file));
    const page = readFileSync(join(fixture, 'page.mjs'), 'utf8');
    writeFileSync(join(dir, 'page.mjs'), page.replace("assets: 'assets',", `assets: 'assets', made: ${JSON.stringify(command)},`));
    writeFileSync(maker, `
      import { appendFileSync, cpSync } from 'node:fs';
      appendFileSync(${JSON.stringify(calls)}, 'made\\n');
      cpSync(${JSON.stringify(join(fixture, 'assets'))}, ${JSON.stringify(assets)}, { recursive: true });
    `);
    if (state === 'dotfile') {
      mkdirSync(assets);
      writeFileSync(join(assets, '.DS_Store'), '');
    }
    if (state === 'empty subdirectory') mkdirSync(join(assets, 'art'), { recursive: true });
    if (state === 'hidden imports') {
      mkdirSync(join(assets, '.hidden'), { recursive: true });
      writeFileSync(join(assets, '.hidden/orphan.import'), '');
      writeFileSync(join(assets, '.orphan.import'), '');
    }
    if (state === 'partial') {
      cpSync(join(fixture, 'assets/art/tiles.png'), join(assets, 'art/tiles.png'));
      const result = build();
      assert.notEqual(result.exitCode, 0);
      assert.match(result.stderr.toString(), /names `art\/keeper\.png`, and there is no such file/);
      assert.equal(existsSync(calls), false);
      return;
    }
    for (let pass = 0; pass < (state === 'missing' ? 2 : 1); pass++) {
      const result = build();
      assert.equal(result.exitCode, 0, result.stderr.toString());
      assert(existsSync(join(dir, 'dist/assets/catalogue')));
      assert.equal(readFileSync(calls, 'utf8'), 'made\n');
    }
    if (state === 'hidden imports') {
      rmSync(join(assets, 'art'), { recursive: true });
      rmSync(join(assets, 'manifest'));
      renameSync(join(assets, '.hidden'), join(assets, 'visible'));
      const result = build();
      assert.notEqual(result.exitCode, 0);
      assert.match(result.stderr.toString(), /visible\/orphan\.import.*holds settings for/);
      assert.equal(readFileSync(calls, 'utf8'), 'made\n');
    }
    if (state !== 'missing') return;
    rmSync(assets, { recursive: true });
    writeFileSync(maker, 'process.exit(31);');
    const failed = build();
    assert.notEqual(failed.exitCode, 0);
    assert(failed.stderr.toString().includes(command), failed.stderr.toString());
  } finally { rmSync(dir, { recursive: true, force: true }); }
}, 60_000);
