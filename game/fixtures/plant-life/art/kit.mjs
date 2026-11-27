// Plant Life's binary glTF writer, which art.mjs writes each model through:
// one node and one mesh of a primitive per material, linear vertex colours,
// and pictures named relative to the model.
import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

let ART = null;
/** Where `writeGlb` writes: a directory that exists. */
export const setOut = dir => { ART = dir; };

// ------------------------------------------------------------ binary glTF
// Linear vertex colours: unsigned bytes for the art pass's, unsigned shorts
// for a look's (squared dark tones need the precision), floats where a
// painted highlight goes past one.
const COLOR = {
  u8: { type: 'VEC4', component: 5121, width: 4, make: c => quantize(c, Uint8Array, 255) },
  u16: { type: 'VEC4', component: 5123, width: 4, make: c => quantize(c, Uint16Array, 65535) },
  f32: { type: 'VEC3', component: 5126, width: 3, make: c => new Float32Array(c) },
};
function quantize(c, Typed, max) {
  const out = new Typed((c.length / 3) * 4);
  for (let i = 0, o = 0; i < c.length; i += 3, o += 4) {
    for (let k = 0; k < 3; k++) out[o + k] = Math.round(Math.max(0, Math.min(1, c[i + k])) * max);
    out[o + 3] = max;
  }
  return out;
}
/** Write `art/<name>.glb`: one node, one mesh, a primitive per part, in
 * order, each with its material (`spec`: color, metal, rough, tex, double,
 * emissive, strength, colors 'u8' | 'u16' | 'f32' (float when unset and a
 * colour exceeds one)). Material `i` is part `i`. `instances` adds meshes
 * placed many times, each `{part, at: [[position, yaw], …]}` drawn with the
 * first part's material: a meadow of tufts is a few tufts and their places,
 * which the renderer merges into one mesh when the model loads. */
export function writeGlb(name, parts, instances = []) {
  const json = { asset: { version: '2.0', generator: 'garden art.mjs' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0, name }], meshes: [{ primitives: [] }], materials: [], accessors: [], bufferViews: [], buffers: [] };
  const chunks = []; let length = 0;
  const view = (bytes, target) => {
    const pad = (4 - (length % 4)) % 4;
    if (pad) { chunks.push(new Uint8Array(pad)); length += pad; }
    json.bufferViews.push({ buffer: 0, byteOffset: length, byteLength: bytes.byteLength, target });
    chunks.push(new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)); length += bytes.byteLength;
    return json.bufferViews.length - 1;
  };
  const accessor = (typed, type, componentType, target, extra = {}) => {
    const width = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 }[type];
    json.accessors.push({ bufferView: view(typed, target), componentType, count: typed.length / width, type, ...extra });
    return json.accessors.length - 1;
  };
  const images = new Map();
  const tex = key => {
    if (!images.has(key)) {
      json.images ??= []; json.textures ??= []; json.samplers ??= [{ magFilter: 9729, minFilter: 9987, wrapS: 10497, wrapT: 10497 }];
      json.images.push({ uri: `textures/${key}.png` });
      json.textures.push({ source: json.images.length - 1, sampler: 0 });
      images.set(key, json.textures.length - 1);
    }
    return images.get(key);
  };
  const used = new Set();
  for (const [matName, P] of parts) {
    if (!P.i.length) continue;
    const m = P.spec, color = m.color ?? [1, 1, 1];
    const mat = { name: matName, pbrMetallicRoughness: { baseColorFactor: [...color.slice(0, 3), color[3] ?? 1], metallicFactor: m.metal ?? 0, roughnessFactor: m.rough ?? 0.5 } };
    if (m.tex) mat.pbrMetallicRoughness.baseColorTexture = { index: tex(m.tex) };
    if (m.emissive) {
      mat.emissiveFactor = m.emissive;
      if (m.strength && m.strength !== 1) { mat.extensions = { KHR_materials_emissive_strength: { emissiveStrength: m.strength } }; used.add('KHR_materials_emissive_strength'); }
    }
    if (m.double) mat.doubleSided = true;
    json.materials.push(mat);
    json.meshes[0].primitives.push(primitive(P, json.materials.length - 1));
  }
  function primitive(P, material) {
    const m = P.spec, count = P.p.length / 3, min = [Infinity, Infinity, Infinity], max = [-Infinity, -Infinity, -Infinity];
    for (let i = 0; i < P.p.length; i++) { min[i % 3] = Math.min(min[i % 3], P.p[i]); max[i % 3] = Math.max(max[i % 3], P.p[i]); }
    const colors = COLOR[m.colors ?? (P.c.some(v => v > 1) ? 'f32' : 'u16')];
    const attributes = {
      POSITION: accessor(new Float32Array(P.p), 'VEC3', 5126, 34962, { min, max }),
      NORMAL: accessor(new Float32Array(P.n), 'VEC3', 5126, 34962),
      COLOR_0: accessor(colors.make(P.c), colors.type, colors.component, 34962, colors.component === 5126 ? {} : { normalized: true }),
    };
    if (m.tex) attributes.TEXCOORD_0 = accessor(new Float32Array(P.t), 'VEC2', 5126, 34962);
    const indices = count < 65536 ? accessor(new Uint16Array(P.i), 'SCALAR', 5123, 34963) : accessor(new Uint32Array(P.i), 'SCALAR', 5125, 34963);
    return { attributes, indices, material };
  }
  for (const { part, at } of instances) {
    json.meshes.push({ primitives: [primitive(part, 0)] });
    const mesh = json.meshes.length - 1;
    for (const [translation, yaw] of at) {
      json.nodes.push({ mesh, translation, rotation: [0, Math.sin(yaw / 2), 0, Math.cos(yaw / 2)] });
      json.scenes[0].nodes.push(json.nodes.length - 1);
    }
  }
  if (used.size) json.extensionsUsed = [...used];
  const pad4 = (b, fill) => Buffer.concat([b, Buffer.alloc((4 - (b.length % 4)) % 4, fill)]);
  const bin = pad4(Buffer.concat(chunks.map(c => Buffer.from(c))), 0);
  json.buffers.push({ byteLength: bin.length });
  const text = pad4(Buffer.from(JSON.stringify(json)), 0x20);
  const header = Buffer.alloc(12), jh = Buffer.alloc(8), bh = Buffer.alloc(8);
  header.writeUInt32LE(0x46546c67, 0); header.writeUInt32LE(2, 4); header.writeUInt32LE(12 + 8 + text.length + 8 + bin.length, 8);
  jh.writeUInt32LE(text.length, 0); jh.writeUInt32LE(0x4e4f534a, 4);
  bh.writeUInt32LE(bin.length, 0); bh.writeUInt32LE(0x004e4942, 4);
  const out = Buffer.concat([header, jh, text, bh, bin]);
  writeFileSync(resolve(ART, `${name}.glb`), out);
  let triangles = 0;
  for (const [, P] of parts) triangles += P.i.length / 3;
  for (const { part, at } of instances) triangles += part.i.length / 3 * at.length;
  return { bytes: out.length, triangles };
}
