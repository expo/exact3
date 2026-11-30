import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { readFileSync, readdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dir, '../../..');
const units = join(root, 'loop/tables/units');
const lantern = 'engine-game-lantern-field-digest.toml';
const probe = 'arch -x86_64 /usr/bin/true';

test('rows using the architecture driver leave its optional x86-64 leg optional', () => {
  const optional = [];
  for (const name of readdirSync(units).filter(n => /^engine-game-.*\.toml$/.test(n))) {
    const row = Bun.TOML.parse(readFileSync(join(units, name), 'utf8'));
    if (!/^game\/[\w/-]+$/.test(row.check)) continue;
    const wrapper = readFileSync(join(root, row.check), 'utf8');
    const call = wrapper.match(/^exec "\$root\/scripts\/architectures" (.+)$/m);
    if (call && !call[1].startsWith('--require x86_64 ')) optional.push({ name, ...row });
  }
  assert(optional.some(row => row.name === lantern), lantern + ' must compare the legs that ran');
  const skipped = rows => rows.filter(row => row.requires?.some(cmd => cmd.includes('x86_64'))).map(row => row.name);
  assert.deepEqual(skipped(optional), []);
  for (const cmd of [probe, 'rustup target list --installed | grep -Fxq x86_64-apple-darwin']) {
    const seeded = optional.map(row => row.name === lantern ? { ...row, requires: [...row.requires, cmd] } : row);
    assert.deepEqual(skipped(seeded), [lantern]);
  }
});
