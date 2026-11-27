// Plant Life's art generator: the corpus it writes is pinned by digest, the
// same script writes the same bytes, the meadow faces up, and each model's
// group is what the opening garden waits for or its crop's own. Each seed is a
// change to the generator's source, run the same way, that a check refuses.
// `bun test game/fixtures/plant-life/art`.
import { expect, test } from 'bun:test';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { digest, files, PINNED } from './pin.mjs';

const HERE = import.meta.dir;
const PNG = resolve(HERE, '../../../../tools/browser/png.mjs');

/** Runs the generator, its source changed by `seed` (a `[from, to]` text replacement), into a fresh directory. */
function generate(seed) {
  const dir = mkdtempSync(join(tmpdir(), 'plant-life-art-'));
  for (const file of ['art.mjs', 'kit.mjs', 'crops.json']) cpSync(join(HERE, file), join(dir, file));
  let source = readFileSync(join(dir, 'art.mjs'), 'utf8').replace('../../../../tools/browser/png.mjs', PNG);
  if (seed) {
    expect(source.includes(seed[0])).toBe(true);
    source = source.replace(seed[0], seed[1]);
  }
  writeFileSync(join(dir, 'art.mjs'), source);
  const run = Bun.spawnSync(['bun', join(dir, 'art.mjs'), join(dir, 'out')], { stderr: 'pipe' });
  expect(run.exitCode, run.stderr.toString()).toBe(0);
  return join(dir, 'out');
}

/** Each triangle's normal's height in a model's first primitive, by its winding. */
function rises(out, name) {
  const b = readFileSync(join(out, `${name}.glb`));
  const length = b.readUInt32LE(12), gltf = JSON.parse(b.subarray(20, 20 + length).toString());
  const bin = b.subarray(20 + length + 8);
  const read = (i, width, kind) => {
    const a = gltf.accessors[i], v = gltf.bufferViews[a.bufferView];
    return new kind(bin.buffer.slice(bin.byteOffset + v.byteOffset, bin.byteOffset + v.byteOffset + a.count * width * kind.BYTES_PER_ELEMENT));
  };
  const p = gltf.meshes[0].primitives[0], at = read(p.attributes.POSITION, 3, Float32Array), ix = read(p.indices, 1, Uint16Array);
  const out_ = [];
  for (let t = 0; t < ix.length; t += 3) {
    const [a, b2, c] = [0, 1, 2].map(k => [0, 1, 2].map(i => at[ix[t + k] * 3 + i]));
    const u = b2.map((x, i) => x - a[i]), v = c.map((x, i) => x - a[i]);
    out_.push(u[2] * v[0] - u[0] * v[2]);
  }
  return out_;
}

const groups = out => Object.fromEntries(files(out).filter(f => f.endsWith('.import'))
  .map(f => [f.slice(0, -'.glb.import'.length), /^group "(.*)"\n$/.exec(readFileSync(join(out, f), 'utf8'))?.[1]]));

/** The checks a corpus fails, by name: none for the pinned one. */
function fails(out) {
  const failed = [];
  if (digest(out) !== PINNED) failed.push('digest');
  if (!rises(out, 'meadow').every(y => y > 0)) failed.push('meadow');
  const g = groups(out), crops = JSON.parse(readFileSync(join(HERE, 'crops.json'), 'utf8')).map(c => c.id);
  const opening = ['meadow', 'stall', 'barrel', 'farmer-body', 'keeper-body', 'fence-post', 'lantern', 'plant-apple-4'];
  const own = crops.flatMap(id => [`plant-${id}-0`, `fruit-${id}`, `fruit-${id}-gold`].map(n => [n, `crop-${id}`]));
  const named = Object.values(g).every(v => v === 'start' || crops.some(id => v === `crop-${id}`));
  if (!named || opening.some(n => g[n] !== 'start') || own.some(([n, want]) => g[n] !== want)) failed.push('groups');
  return failed;
}

const runs = [];
const once = seed => { const out = generate(seed); runs.push(resolve(out, '..')); return out; };

test('the generated corpus is the pinned one, written alike twice, its meadow facing up, its groups as the garden opens', () => {
  const a = once(), b = once();
  expect(digest(a)).toBe(digest(b));
  expect(fails(a)).toEqual([]);
});

// Seeds: each must be refused.
// Seeds: each must be refused by the check it names.
const SEEDS = {
  'meadow-down': [['0, (v - 0.5) * L]', '0, (0.5 - v) * L]'], ['digest', 'meadow']],
  'leaf-paler': [['const leafC = sq(leaf0)', 'const leafC = sq(leaf0.map(c => c * 1.01))'], ['digest']],
  'carrot-opens': [["return crop && !ORCHARD.includes(name)", "return crop && crop !== 'carrot' && !ORCHARD.includes(name)"], ['digest', 'groups']],
};
for (const [name, [seed, refused]] of Object.entries(SEEDS)) {
  test(`seeded ${name} is refused`, () => {
    expect(fails(once(seed))).toEqual(refused);
  });
}

test('seeded draws-by-chance is refused: two runs differ', () => {
  const seed = ['const m = new Model(), R = rng(id.length * 131 + stage * 7 + 1);', 'const m = new Model(), R = Math.random;'];
  expect(digest(once(seed))).not.toBe(digest(once(seed)));
});

process.on('exit', () => runs.forEach(dir => rmSync(dir, { recursive: true, force: true })));
