// Plant Life's art generator: the corpus it writes is pinned by digest, the
// same script writes the same bytes, the meadow faces up, and each model's
// group is what the opening garden waits for or its crop's own. Each seed is a
// change to the generator's source, run the same way, that a check refuses.
// `bun test game/fixtures/plant-life/art`.
import { expect, test } from 'bun:test';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { encodePng } from '../../../../tools/browser/png.mjs';
import { digest, files, verify } from './pin.mjs';

const HERE = import.meta.dir;
const PNG = resolve(HERE, '../../../../tools/browser/png.mjs');
const runs = [];

/** Runs the generator, its source changed by `seed` (a `[from, to]` text replacement), into a fresh directory. */
function generate(seed, png = PNG) {
  const dir = mkdtempSync(join(tmpdir(), 'plant-life-art-'));
  runs.push(dir);
  try {
    for (const file of ['art.mjs', 'kit.mjs', 'crops.json']) cpSync(join(HERE, file), join(dir, file));
    let source = readFileSync(join(dir, 'art.mjs'), 'utf8')
      .replace('../../../../tools/browser/png.mjs', png)
      .replace("from '../../../web/bun-pin.mjs'", `from '${resolve(HERE, '../../../web/bun-pin.mjs')}'`);
    if (seed) {
      expect(source.includes(seed[0])).toBe(true);
      source = source.replace(seed[0], seed[1]);
    }
    writeFileSync(join(dir, 'art.mjs'), source);
    const run = Bun.spawnSync([process.execPath, join(dir, 'art.mjs'), join(dir, 'out')], { stderr: 'pipe' });
    expect(run.exitCode, run.stderr.toString()).toBe(0);
    return join(dir, 'out');
  } catch (error) {
    rmSync(dir, { recursive: true, force: true });
    throw error;
  }
}

test('the copied generator resolves the shared guard independently of its working directory', () => {
  const before = runs.length;
  expect(() => generate(undefined, '../../../../tools/browser/png.mjs')).toThrow(/Cannot find module/);
  expect(runs.length).toBe(before + 1);
  expect(existsSync(runs.at(-1))).toBe(false);
});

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
  try { verify(out); } catch { failed.push('digest'); }
  if (!rises(out, 'meadow').every(y => y > 0)) failed.push('meadow');
  const g = groups(out), crops = JSON.parse(readFileSync(join(HERE, 'crops.json'), 'utf8')).map(c => c.id);
  const opening = ['meadow', 'stall', 'barrel', 'farmer-body', 'keeper-body', 'fence-post', 'lantern', 'plant-apple-4'];
  const own = crops.flatMap(id => [`plant-${id}-0`, `fruit-${id}`].map(n => [n, `crop-${id}`]));
  const named = Object.values(g).every(v => v === 'start' || crops.some(id => v === `crop-${id}`));
  if (!named || opening.some(n => g[n] !== 'start') || own.some(([n, want]) => g[n] !== want)) failed.push('groups');
  return failed;
}

const once = seed => generate(seed);

test('the generated corpus is the pinned one, written alike twice, its meadow facing up, its groups as the garden opens', () => {
  const a = once(), b = once();
  expect(digest(a)).toBe(digest(b));
  expect(fails(a)).toEqual([]);
});

function writeModel(file, bytes, text) {
  const json = Buffer.from(text);
  const padded = Buffer.concat([json, Buffer.alloc((4 - json.length % 4) % 4, 32)]);
  const changed = Buffer.concat([bytes.subarray(0, 20), padded, bytes.subarray(20 + bytes.readUInt32LE(12))]);
  changed.writeUInt32LE(changed.length, 8);
  changed.writeUInt32LE(padded.length, 12);
  writeFileSync(file, changed);
}

test('the common pin keeps signed zero in material values and array elements', () => {
  const dir = once(), file = join(dir, 'fruit-apple.glb'), bytes = readFileSync(file);
  const text = bytes.toString('utf8', 20, 20 + bytes.readUInt32LE(12)).trimEnd();
  const common = () => digest(dir, { vertexPrecision: true }), original = common();
  for (const [before, after] of [['"metallicFactor":0', '"metallicFactor":-0'], ['"nodes":[0]', '"nodes":[-0]']]) {
    const changed = text.replace(before, after);
    expect(changed).not.toBe(text);
    writeModel(file, bytes, changed);
    expect(common()).not.toBe(original);
    expect(() => verify(dir)).toThrow(/the art written reads/);
  }
  writeModel(file, bytes, text.replace('"metallicFactor":0', '"metallicFactor":0.0'));
  expect(common()).toBe(original);
});

test('position bounds at the same vertex precision agree, and a changed bound, vertex or scene does not', () => {
  const dir = once(), file = join(dir, 'fruit-apple.glb'), bytes = readFileSync(file);
  const jsonEnd = 20 + bytes.readUInt32LE(12), model = JSON.parse(bytes.toString('utf8', 20, jsonEnd));
  const at = model.meshes[0].primitives[1].attributes.POSITION, min = model.accessors[at].min, originalMin = min[0];
  const rewrite = () => writeModel(file, bytes, JSON.stringify(model));
  const original = digest(dir, { vertexPrecision: true }), encoded = digest(dir);
  min[0] = Math.fround(min[0]);
  rewrite();
  expect(digest(dir)).not.toBe(encoded);
  expect(digest(dir, { vertexPrecision: true })).toBe(original);
  min[0] -= 0.01;
  rewrite();
  expect(digest(dir, { vertexPrecision: true })).not.toBe(original);
  const vertex = bytes.length - bytes.readUInt32LE(jsonEnd) + model.bufferViews[model.accessors[at].bufferView].byteOffset;
  bytes[vertex] ^= 1;
  writeFileSync(file, bytes);
  expect(digest(dir, { vertexPrecision: true })).not.toBe(original);
  bytes[vertex] ^= 1;
  min[0] = originalMin;
  model.scenes[0].nodes = [];
  rewrite();
  expect(digest(dir, { vertexPrecision: true })).not.toBe(original);
});

test('the pin reads a picture by its decoded pixels, not its compression', () => {
  const a = mkdtempSync(join(tmpdir(), 'plant-life-pin-a-')), b = mkdtempSync(join(tmpdir(), 'plant-life-pin-b-'));
  runs.push(a, b); mkdirSync(join(a, 'textures')); mkdirSync(join(b, 'textures'));
  const image = { width: 1, height: 1, data: Uint8Array.of(1, 2, 3, 255) }, png = encodePng(image);
  const raw = Uint8Array.of(0, ...image.data), compressed = deflateSync(raw, { level: 0 });
  const body = Buffer.concat([Buffer.from('IDAT'), compressed]), chunk = Buffer.alloc(body.length + 8);
  chunk.writeUInt32BE(compressed.length); body.copy(chunk, 4); chunk.writeUInt32BE(crc32(body), chunk.length - 4);
  const other = Buffer.concat([png.subarray(0, 33), chunk, png.subarray(png.length - 12)]);
  writeFileSync(join(a, 'model.glb'), 'same'); writeFileSync(join(b, 'model.glb'), 'same');
  writeFileSync(join(a, 'textures/picture.png'), png); writeFileSync(join(b, 'textures/picture.png'), other);
  expect(digest(a)).toBe(digest(b));
  image.data[0] ^= 1;
  writeFileSync(join(b, 'textures/picture.png'), encodePng(image));
  expect(digest(a)).not.toBe(digest(b));
});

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
