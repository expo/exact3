// Seeds for the census's holds on its inputs.
import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { LINUX_ART, classify, engine, notGames, places, heldToPin } from './places.mjs';

const root = '/repo';
// The metadata the table names: each place as its package's target.
function metadata(extra = []) {
  const packages = new Map();
  for (const place of Object.keys(places).concat(notGames)) {
    const [dir, kind] = place.split(' ');
    const p = packages.get(dir) ?? { manifest_path: join(root, 'game', dir, 'Cargo.toml'), targets: [] };
    const [k, name] = kind.split(':');
    p.targets.push(k === 'cdylib' ? { kind: ['cdylib'], crate_types: ['cdylib'], name: dir }
      : k === 'lib' ? { kind: ['lib'], crate_types: ['lib'], name: dir }
      : { kind: [k], crate_types: ['bin'], name });
    packages.set(dir, p);
  }
  for (const dir of engine) packages.set(dir, { manifest_path: join(root, 'game', dir, 'Cargo.toml'), targets: [] });
  for (const [dir, target] of extra) {
    const p = packages.get(dir) ?? { manifest_path: join(root, 'game', dir, 'Cargo.toml'), targets: [] };
    p.targets.push(target);
    packages.set(dir, p);
  }
  return { packages: [...packages.values()] };
}

test('every place is classified and games come from the table', () => {
  const cases = classify(metadata(), root);
  expect(cases.belfry.sort()).toEqual(['belfry', 'belfry-migration', 'native-belfry']);
  expect(cases[''].sort()).toEqual(['cells', 'compare-simulation', 'forest-simulation']);
  expect(cases['look-rows-fixture'].sort()).toEqual(['look-rows', 'native-look-rows']);
  expect(cases['look-rows-literal']).toEqual(['look-literals']);
});

test('a new example in a game package is refused', () => {
  const extra = [['fixtures/drift', { kind: ['example'], crate_types: ['bin'], name: 'glow' }]];
  expect(() => classify(metadata(extra), root)).toThrow('unnamed fixtures/drift example:glow');
});

test('a new package is refused', () => {
  const extra = [['fixtures/orchard', { kind: ['cdylib'], crate_types: ['cdylib'], name: 'orchard' }]];
  expect(() => classify(metadata(extra), root)).toThrow('classify game/fixtures/orchard');
});

test('art is held to its pin, and to the recorded corpus only on Linux', () => {
  const pinned = 'a'.repeat(64);
  heldToPin(pinned, pinned, 'darwin');
  heldToPin(LINUX_ART, pinned, 'linux');
  expect(() => heldToPin(LINUX_ART, pinned, 'darwin')).toThrow('its pin is');
  expect(() => heldToPin('b'.repeat(64), pinned, 'linux')).toThrow('its pin is');
});
