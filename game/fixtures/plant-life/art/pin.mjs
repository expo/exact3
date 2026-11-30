// Plant Life pins decoded pictures, model content and group files by name.
// macOS also holds the original encoding of every model to its published pin.
import { assertBunVersion } from '../../../web/bun-pin.mjs';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { decodePng } from '../../../../tools/browser/png.mjs';

// The corpus pinned: each crop's soil mound its own model, and each stage
// below mature at its rule's fraction of the mature plant, the seedling the
// first stage's plant, smaller; no gold fruit, which is the ripe fruit with
// its skin's metal overridden (`src/look.rs`).
export const PINNED = '98337dd8c8237a9775eab9865e7e215831520fe82992991ae4347b9a9dcb1f37';

const PINNED_CONTENT = '6cc98d0195106414caf0163d0d6d8ba93772b954ff7f51a4979763de73178806';

/** The files under `out`, in name order. */
export function files(out) {
  return readdirSync(out, { recursive: true }).map(String).filter(f => !f.endsWith('textures')).sort();
}

// The common pin covers names, groups, decoded pixel sizes and values, GLB binary chunks and the JSON structure.
// JSON numbers contribute their f64 bits. Only float32 POSITION bounds are rounded to vertex precision.
function modelContent(bytes, hash) {
  if (bytes.readUInt32LE(0) !== 0x46546c67 || bytes.readUInt32LE(4) !== 2 ||
      bytes.readUInt32LE(8) !== bytes.length || bytes.readUInt32LE(16) !== 0x4e4f534a) {
    throw Error('invalid model header; fix: write a complete binary glTF 2 model');
  }
  const end = 20 + bytes.readUInt32LE(12), model = JSON.parse(bytes.toString('utf8', 20, end));
  for (const mesh of model.meshes) for (const part of mesh.primitives) {
    const position = model.accessors[part.attributes.POSITION];
    if (position.componentType !== 5126) continue;
    position.min = position.min.map(Math.fround);
    position.max = position.max.map(Math.fround);
  }
  const word = Buffer.alloc(8);
  const structure = JSON.stringify(model, (_, value) => {
    if (typeof value !== 'number') return value;
    word.writeDoubleLE(value);
    hash.update(word);
    return 0;
  });
  hash.update(structure).update('\0').update(bytes.subarray(end));
}

/** Hashes names and contents in order, always decoding pictures. The encoding check retains the complete GLB. */
export function digest(out, { vertexPrecision = false } = {}) {
  const h = createHash('sha256');
  for (const f of files(out)) {
    const bytes = readFileSync(join(out, f));
    h.update(f).update('\0');
    if (f.endsWith('.png')) {
      const picture = decodePng(bytes);
      h.update(`${picture.width}x${picture.height}\0`).update(picture.data);
    } else if (vertexPrecision && f.endsWith('.glb')) modelContent(bytes, h);
    else h.update(bytes);
  }
  return h.digest('hex');
}

/** Refuses changed content on every host and changed model encodings on macOS. */
export function verify(out) {
  const check = (actual, expected) => {
    if (actual !== expected) throw Error(`the art written reads ${actual}, and its pin is ${expected}; fix: check the generated models, pictures and groups with bun test game/fixtures/plant-life/art`);
  };
  check(digest(out, { vertexPrecision: true }), PINNED_CONTENT);
  if (process.platform === 'darwin') check(digest(out), PINNED);
}

/** Writes the art into `dir` afresh. Refused: a Bun older than the pin, a generator that fails, and a corpus that is not the pinned one. */
export function make(dir) {
  assertBunVersion();
  rmSync(dir, { recursive: true, force: true });
  try {
    const run = Bun.spawnSync([process.execPath, join(import.meta.dir, 'art.mjs'), dir], { stdout: 'inherit', stderr: 'inherit' });
    if (run.exitCode !== 0) throw new Error(`the art's generator exited ${run.exitCode}`);
    verify(dir);
  } catch (error) {
    rmSync(dir, { recursive: true, force: true });
    throw error;
  }
}

if (import.meta.main) make(process.argv[2]);
