import {expect, test} from 'bun:test';
import {createHash} from 'node:crypto';
import {brotliCompressSync, constants} from 'node:zlib';

const wasm = Bun.file('target/wasm32-unknown-unknown/web/exact_operation_web.wasm');
const table = Buffer.from(await Bun.file('store/operation/tables/operation.json').arrayBuffer());
const digest = createHash('sha256').update(table).digest().subarray(0, 8);
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', {ignoreBOM: true});
const capacity = 65_536;
const module = await WebAssembly.compile(await wasm.arrayBuffer());

test('the operation module fits its delivered byte ceiling', async () => {
  const raw = Buffer.from(await wasm.arrayBuffer());
  const brotli = brotliCompressSync(raw, {params: {
    [constants.BROTLI_PARAM_QUALITY]: 11,
    [constants.BROTLI_PARAM_LGWIN]: 22,
  }}).byteLength;
  console.log(`operation module: ${raw.byteLength} raw bytes, ${brotli} Brotli bytes`);
  expect(brotli).toBeLessThanOrEqual(5703);
});

const u16 = n => [n & 255, (n >>> 8) & 255];
const u32 = n => [...u16(n), ...u16(n >>> 16)];
const integer = n => [3, ...u32(n), 0, 0, 0, 0];
const param = index => [0, index];
const key = (collection, slot, absent = 0) => [10, ...u16(collection), 1, slot, absent];
const field = (slot, number, type) => [1, slot, ...u32(number), type];
const text = value => {
  const bytes = encoder.encode(value);
  return [2, ...u16(bytes.length), ...bytes];
};
function set(collection, slot, ...fields) {
  const words = fields.flatMap(u32);
  return [12, ...u16(collection), slot, fields.length, ...words];
}
function form(params, codes, ...code) {
  return Uint8Array.from([69, 88, 79, 80, ...digest, params.length, ...params, codes,
    ...u16(code.length), ...code.flat()]);
}

const notes = form([1, 1], 2,
  param(1), [5], integer(64), [6, 3], [11, 0],
  param(0), key(0, 0, 1), param(1), set(0, 0, 2));
const replaceArg = form([1], 1, integer(1), key(7, 0), param(0), set(7, 0, 1));
const replaceLiteral = form([], 1, integer(1), key(7, 0), text('a'), set(7, 0, 1));

async function host() {
  let memory;
  let operationDecide;
  let request;
  let calls;
  let nested;
  const view = pointer => new DataView(memory.buffer, pointer, 16);
  function putText(pointer, offset, length) {
    const data = view(pointer);
    data.setUint32(0, 1, true);
    data.setUint32(4, length, true);
    data.setBigUint64(8, BigInt(offset), true);
  }
  function takeValue(pointer) {
    const data = view(pointer);
    const bits = data.getBigUint64(8, true);
    switch (data.getUint32(0, true)) {
    case 1:
      return decoder.decode(new Uint8Array(memory.buffer, Number(bits), data.getUint32(4, true)));
    case 2:
      return BigInt.asIntN(64, bits);
    default:
      throw new Error('unexpected value tag');
    }
  }
  function reenter(stage) {
    if (request.reenter !== stage) return;
    const saved = request;
    request = {bytes: form([], 0), args: [], textLength: 0, argAt: 16};
    nested = [operationDecide(37, 16, 0, 0), operationDecide(37, 16, 0, 0)];
    request = saved;
  }
  const instance = await WebAssembly.instantiate(module, {operation: {
    input(session, pointer, size) {
      expect(session).toBe(37);
      const {bytes, args, argAt, textLength} = request;
      const poolAt = argAt + 16 * args.length;
      expect(size).toBe(poolAt + textLength);
      const frame = new Uint8Array(memory.buffer, pointer, size);
      frame.set(bytes);
      let offset = 0;
      for (const [i, arg] of args.entries()) {
        putText(pointer + argAt + 16 * i, offset, arg.length);
        frame.set(arg, poolAt + offset);
        offset += arg.length;
      }
      if (request.badArgument) view(pointer + argAt + 16).setUint32(0, 3, true);
      reenter('input');
    },
    key(session, collection, pointer, count) {
      calls.push(['key', session, collection, takeValue(pointer), count]);
      reenter('key');
      return request.token;
    },
    field(session, collection, token, number, result, free, size) {
      calls.push(['field', session, collection, token, number]);
      reenter('field');
      const value = request.stored(number);
      if (value === undefined) return;
      const bytes = encoder.encode(value);
      if (bytes.length <= size) new Uint8Array(memory.buffer, free, bytes.length).set(bytes);
      putText(result, 0, bytes.length);
    },
    record_read(session, collection, pointer, count, token) {
      calls.push(['read', session, collection, takeValue(pointer), count, token]);
      reenter('read');
    },
    record_change(session, collection, token, number, pointer) {
      calls.push(['change', session, collection, token, number, takeValue(pointer)]);
      reenter('change');
    },
  }});
  ({memory, operation_decide: operationDecide} = instance.exports);
  return (bytes, values, options = {}) => {
    calls = [];
    nested = undefined;
    const args = values.map(value => encoder.encode(value));
    const textLength = args.reduce((total, arg) => total + arg.length, 0);
    const argAt = (bytes.length + 7) & ~7;
    request = {bytes, args, textLength, argAt, token: 7, stored: () => 'before', ...options};
    const verdict = operationDecide(37, bytes.length, args.length, textLength);
    return {verdict, calls, nested};
  };
}

test('the Notes form crosses the snapshot interface with ordered effects', async () => {
  expect(WebAssembly.Module.exports(module).map(({name}) => name).sort())
    .toEqual(['memory', 'operation_decide']);
  const decide = await host();
  expect(decide(notes, ['note', '界'.repeat(22)], {token: 0})).toMatchObject({verdict: 2n, calls: []});
  expect(decide(notes, ['note', 'after'], {token: 0})).toMatchObject({
    verdict: (1n << 32n) | 2n,
    calls: [['key', 37, 0, 'note', 1], ['read', 37, 0, 'note', 1, 0]],
  });
  const gap = decide(notes, ['note', 'after'], {token: -1});
  expect(gap.verdict).toBe(3n);
  expect(gap.calls.at(-1)).toEqual(['read', 37, 0, 'note', 1, -1]);
  const unchanged = decide(notes, ['note', 'before']);
  expect(unchanged.verdict).toBe(1n);
  expect(unchanged.calls.map(call => call[0])).toEqual(['key', 'field', 'read']);
  expect(decide(notes, ['note', 'after'], {badArgument: true})).toMatchObject({verdict: 4n, calls: []});
  const badField = decide(notes, ['note', 'after'], {stored: () => undefined});
  expect(badField.verdict).toBe((2n << 32n) | 5n);
  expect(badField.calls.map(call => call[0])).toEqual(['key', 'field', 'read']);
  expect(decide(notes, ['note', 'after'])).toMatchObject({
    verdict: 0n,
    calls: [
      ['key', 37, 0, 'note', 1],
      ['field', 37, 0, 7, 2],
      ['read', 37, 0, 'note', 1, 7],
      ['change', 37, 0, 7, 2, 'after'],
    ],
  });
});

test('the host preserves a leading U+FEFF in a key and a changed value', async () => {
  const decide = await host();
  const result = decide(notes, ['\uFEFFnote', '\uFEFFafter'], {token: 0});
  expect(result.calls).toEqual([
    ['key', 37, 0, '\uFEFFnote', 1],
    ['read', 37, 0, '\uFEFFnote', 1, 0],
  ]);
  const changed = decide(notes, ['note', '\uFEFFafter'], {stored: () => ''});
  expect(changed.verdict).toBe(0n);
  expect(changed.calls.at(-1)).toEqual(['change', 37, 0, 7, 2, '\uFEFFafter']);
});

test('stored text is appended on demand and stays live through the decision', async () => {
  const decide = await host();
  const copy = form([], 1, integer(1), key(7, 0), field(0, 2, 1), field(0, 3, 1), set(7, 0, 4, 5));
  const result = decide(copy, [], {stored: number => ({2: 'source', 3: 'second', 4: 'old', 5: 'old'})[number]});
  expect(result.verdict).toBe(0n);
  expect(result.calls.slice(-2)).toEqual([
    ['change', 37, 7, 7, 4, 'source'],
    ['change', 37, 7, 7, 5, 'second'],
  ]);
});

test('a full argument frame cannot predict when the stored text needs one byte', async () => {
  const decide = await host();
  const count = capacity - ((replaceArg.length + 7) & ~7) - 16;
  const args = ['a'.repeat(count)];
  const result = decide(replaceArg, args, {stored: () => 'b'});
  expect(result.verdict).toBe(8n);
  expect(result.calls.map(call => call[0])).toEqual(['key', 'field', 'read']);
  expect(decide(replaceArg, args, {stored: () => ''}).verdict).toBe(0n);
});

test('stored text alone can fill the frame and one more byte cannot predict', async () => {
  const decide = await host();
  const count = capacity - ((replaceLiteral.length + 7) & ~7);
  const result = decide(replaceLiteral, [], {stored: () => 'b'.repeat(count + 1)});
  expect(result.verdict).toBe(8n);
  expect(result.calls.map(call => call[0])).toEqual(['key', 'field', 'read']);
  expect(decide(replaceLiteral, [], {stored: () => 'b'.repeat(count)}).verdict).toBe(0n);
});

test('reentry is refused from every import and the instance remains usable', async () => {
  const decide = await host();
  for (const reenter of ['input', 'key', 'field', 'read', 'change']) {
    const result = decide(notes, ['note', 'after'], {reenter});
    expect(result.nested).toEqual([6n, 6n]);
    expect(result.verdict).toBe(0n);
  }
  expect(decide(notes, ['note', 'after']).verdict).toBe(0n);
});

test('a stored-field verdict includes the slot and the unsigned field', async () => {
  const decide = await host();
  const number = 0x80000000;
  const bytes = form([], 1, integer(1), key(7, 0), integer(1), key(8, 1), text('a'), set(8, 1, number));
  const result = decide(bytes, [], {stored: () => undefined});
  expect(BigInt.asUintN(64, result.verdict)).toBe((BigInt(number) << 32n) | (1n << 8n) | 5n);
});
