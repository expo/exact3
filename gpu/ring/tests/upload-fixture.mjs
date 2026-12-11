import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { testSource } from './access.mjs';
import { encodeFrame } from './frame-codec.mjs';
import { hash } from '../ring.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';

export const source = await readFile(new URL('../ring.mjs', import.meta.url), 'utf8');
const built = new URL('../../target/upload-fixes/', import.meta.url);
await mkdir(built, { recursive: true });
export async function implementation(name = 'kept', from, to) {
  if (from) assert(source.includes(from), `mutation target: ${name}`);
  const file = new URL(`${name}.mjs`, built);
  await writeFile(file, testSource((from ? source.replace(from, to) : source).replace('#uploads=new Map();', '#uploadFailures=0;#uploads=new Map();').replace('slot.unavailable=true;', 'this.#uploadFailures++;slot.unavailable=true;')).replaceAll("from './", "from '../../ring/"));
  return import(file.href);
}
export const handle = { index: 1, generation: 1 };
export function live(size = 320000, byte = 17, tail = [], offset = 0n, target = handle) {
  const bytes = encodeFrame({ commands: [{ name: 'WriteBuffer', buffer: target, offset,
    bytes: { offset: 0, length: size } }, ...tail], bytes: new Uint8Array(size).fill(byte) });
  const view = new DataView(bytes.buffer);
  view.setUint32(4, view.getUint32(4, true) + 0x80000000, true);
  view.setBigUint64(bytes.length - 8, hash(bytes.subarray(0, bytes.length - 8 - size)), true);
  return { bytes, arenaLength: size, staging: false };
}
export async function fixture(api) {
  api ??= await implementation();
  let allocations = 0, copies = 0, writes = 0, staleReads = 0, lost;
  const buffers = [], maps = [], scopes = [], errors = [];
  const raw = {
    lost: new Promise(resolve => { lost = resolve; }), limits: { maxBufferSize: 1 << 28, maxTextureDimension2D: 4096 },
    pushErrorScope(kind) { errors.push({ kind, error: null, staging: false }); },
    popErrorScope() {
      const scope = errors.pop();
      return raw.delayScopes || (raw.delayStagingScopes && scope.staging)
        ? new Promise(resolve => scopes.push((error = scope.error) => resolve(error)))
        : Promise.resolve(scope.error);
    },
    report(kind, message) {
      const scope = errors.findLast(scope => scope.kind === kind);
      assert(scope, 'device error has a scope');
      scope.error ??= { message };
    },
    destroy() { for (const buffer of buffers) buffer.destroy(); },
    createBuffer({ size, usage, mappedAtCreation = false }) {
      allocations++;
      if (usage === 6) for (const scope of errors.slice(-3)) scope.staging = true;
      if (usage === 6 && ++raw.stagingAttempts === raw.throwStaging) throw Error('staging memory');
      const invalid = usage === 6 && raw.stagingAttempts === raw.invalidStaging;
      if (invalid) raw.report(raw.stagingError ?? 'validation', 'staging allocation failed');
      if (mappedAtCreation && size % 4) throw Error('mapped size must be a multiple of four');
      const bytes = new Uint8Array(size);
      const buffer = { size, usage, bytes, invalid, mapState: mappedAtCreation ? 'mapped' : 'unmapped', dead: false,
        getMappedRange() { if (buffer.dead) staleReads++; assert(!buffer.dead, 'no destroyed mapping read'); assert.equal(buffer.mapState, 'mapped'); return bytes.buffer; },
        unmap() { buffer.mapState = 'unmapped'; },
        mapAsync() {
          assert(!buffer.dead, 'no destroyed slot remapped');
          assert.notEqual(buffer.mapState, 'pending', 'one mapping request per slot');
          buffer.mapState = 'pending';
          return new Promise((resolve, reject) => maps.push({ buffer,
            resolve() { buffer.mapState = 'mapped'; resolve(); },
            reject() { buffer.mapState = 'unmapped'; reject(Error('map refused')); },
          }));
        },
        destroy() { buffer.mapState = 'unmapped'; buffer.dead = true; if (raw.rejectDestroy) for (const map of maps.filter(m => m.buffer === buffer)) map.reject(); },
      };
      buffers.push(buffer); return buffer;
    },
    stagingAttempts: 0, rejectDestroy: true,
    queue: {
      writeBuffer(buffer, offset, data, start = 0, size = data.byteLength) {
        writes++; assert(!buffer.dead, 'no destroyed destination written');
        buffer.bytes.set(new Uint8Array(data.buffer ?? data, (data.byteOffset ?? 0) + start, size), offset);
      },
      submit(commands) {
        if (raw.loseBeforeSubmit) { raw.lose(); throw Error('device lost before submit'); }
        for (const list of commands) for (const command of list) command();
      },
    },
    createCommandEncoder() {
      const commands = [];
      return {
        copyBufferToBuffer(from, start, to, offset, size) {
          if (raw.throwCopy) throw Error('copy refused');
          assert(!from.dead, 'no destroyed slot copied'); copies++;
          if (from.invalid) { raw.report('validation', 'invalid staging copy source'); return; }
          commands.push(() => to.bytes.set(from.bytes.subarray(start, start + size), offset));
        },
        beginRenderPass() { return { draw(count) { if (count < 0) throw Error('empty draw range'); }, end() {} }; },
        copyTextureToTexture() {}, finish() { return commands; },
      };
    },
    lose() { lost(); for (const map of maps) map.reject(); },
  };
  const device = new api.RingDevice(raw), access = api.testAccess(device);
  const microtasks = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
  const replies = () => decodeReplies(device.poll());
  const deliver = async (reject = false) => {
    for (const map of maps.splice(0)) reject || map.buffer.dead ? map.reject() : map.resolve();
    await microtasks();
  };
  const settle = async () => { await deliver(); await microtasks(); const rows = replies(); assert(!rows.some(r => ['Fault', 'Refused'].includes(r.body.name)), rows.map(r => r.body.reason ?? r.body.refusal?.reason).join('\n')); return rows; };
  const submit = (frame, id = 1n) => { const token = {}; access.encoded.set(token, frame); device.submit_encoded(id, token); };
  const create = async (size = 320000, target = handle) => {
    device.submit_bytes(0n, encodeFrame({ commands: [{ name: 'CreateBuffer', handle: target, desc: { size: BigInt(size), usage: 2 } }], bytes: new Uint8Array() }));
    await settle(); await settle(); return access.objects.get('Buffer').get(target.index).value;
  };
  return { raw, device, access, buffers, maps, scopes, microtasks, replies, deliver, settle, submit, create,
    counts: () => ({ allocations, copies, writes, staleReads }) };
}
