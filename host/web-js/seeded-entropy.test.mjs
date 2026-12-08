import { test, expect, spyOn } from 'bun:test';
import { cpSync, mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

test('a crypto draw requires a pending turn and refuses before consuming entropy', async () => {
  const root = resolve(import.meta.dir, '../..'), dir = mkdtempSync(resolve(root, 'target/entropy-lifetime-test-'));
  cpSync(resolve(root, 'host/web-js/ts-fetch.js'), resolve(dir, 'ts-fetch.js'));
  writeFileSync(resolve(dir, 'admission-data.js'), 'export const tsGrantSet = {};');
  writeFileSync(resolve(dir, 'admission.js'), `export const overlaying = { on: false };
export const inOverlay = api => new Error(api + ' in an overlay');
export class FetchError extends Error {}
export const socketProtocols = null, fetchTarget = null, fetchWith = null, ownWithout = null, redirectOf = null, signalDeadline = {};
`);
  const values = spyOn(globalThis.crypto, 'getRandomValues'), uuid = spyOn(globalThis.crypto, 'randomUUID');
  const ordinary = Object.getOwnPropertyDescriptor(globalThis, '__exact_ordinary');
  try {
    const { crypto, answering, ordinary, Promise: LocalPromise, Response: LocalResponse } = await import(pathToFileURL(resolve(dir, 'ts-fetch.js')).href);
    const draws = [], journal = [];
    answering.entropy = n => { draws.push(n); return new Uint8Array(n); };
    const refuse = phase => {
      const before = { draws: draws.slice(), journal: journal.slice(), values: values.mock.calls.length, uuid: uuid.mock.calls.length };
      const view = new Uint8Array([42]);
      for (const [api, draw] of [
        ['getRandomValues', () => crypto.getRandomValues(view)],
        ['randomUUID', () => crypto.randomUUID()],
      ]) expect(draw).toThrow(`crypto.${api}() is unavailable ${phase}; call it inside an answer`);
      expect(view[0]).toBe(42);
      expect(values).toHaveBeenCalledTimes(before.values);
      expect(uuid).toHaveBeenCalledTimes(before.uuid);
      expect(draws).toEqual(before.draws);
      expect(journal).toEqual(before.journal);
    };
    refuse('during module initialization');
    // ts-data.js sets the page once the app's module has run.
    answering.page = { journal };
    refuse('outside an answer');
    answering.call = { settled: true };
    refuse('outside an answer');
    answering.call = { ticket: { owner: { ticket: null } } };
    expect(crypto.getRandomValues(new Uint8Array(4))).toHaveLength(4);
    expect(crypto.randomUUID()).toMatch(/^[0-9a-f-]{36}$/);
    expect(draws).toEqual([4, 16]);
    const pair = () => [crypto.randomUUID(), crypto.getRandomValues(new Uint8Array(4)).length];
    const pending = LocalPromise.resolve().then(() => refuse('outside an answer'));
    answering.call = null;
    await pending;
    answering.call = {};
    const cached = LocalPromise.resolve();
    answering.call.settled = true;
    answering.call = {};
    const reused = cached.then(pair);
    answering.call = null;
    expect((await reused)[1]).toBe(4);
    const call = answering.call = {};
    const ended = LocalPromise.resolve().then(() => refuse('outside an answer'));
    answering.call = null; call.settled = true;
    await ended;
    // Storage not awaited by an answer resumes as background work after its value is given.
    const saving = Promise.withResolvers(), owner = answering.call = {};
    const saved = ordinary(() => saving.promise, true).then(pair).then(pair);
    answering.call = null; owner.settled = true; saving.resolve();
    expect((await saved)[1]).toBe(4);
    expect(answering.call).toBeNull();
    // So does what follows storage through a combinator or a rejection's handler.
    for (const combine of [w => LocalPromise.all([w]), w => LocalPromise.allSettled([w]), w => LocalPromise.race([w]), w => LocalPromise.any([w]),
      w => new LocalPromise(resolve => w.then(resolve)), w => w.catch(() => {}).then(() => {})]) {
      const saving = Promise.withResolvers(), owner = answering.call = {};
      const saved = combine(ordinary(() => saving.promise, true)).then(pair);
      answering.call = null; owner.settled = true; saving.resolve();
      expect((await saved)[1]).toBe(4);
    }
    // A combinator over an ended answer's own work is still refused.
    const late = Promise.withResolvers(), lateOwner = answering.call = {};
    const lateAll = LocalPromise.all([ordinary(() => late.promise)]).then(() => refuse('outside an answer'));
    answering.call = null; lateOwner.settled = true; late.resolve();
    await lateAll;
    // A body the module made is read in its answer's turn, as a fetch's is.
    for (const read of [() => new LocalResponse('{}').json(), () => LocalResponse.json({}).clone().text(), () => new LocalResponse('x').arrayBuffer()]) {
      const reader = answering.call = {};
      const body = read().then(pair);
      answering.call = null;
      expect((await body)[1]).toBe(4);
      reader.settled = true;
    }
    expect(new LocalResponse('') instanceof Response).toBe(true);
    expect(() => new LocalPromise(42)).toThrow(TypeError);
    answering.call = {};
    answering.mapperCall = { settled: true };
    refuse('outside an answer');
    answering.mapperCall = null;
    const keys = spyOn(globalThis.crypto.subtle, 'generateKey'), signs = spyOn(globalThis.crypto.subtle, 'sign');
    try {
      answering.call = null; answering.page = null;
      await expect(crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']))
        .rejects.toThrow('crypto.subtle.generateKey() is unavailable during module initialization');
      expect(keys).not.toHaveBeenCalled();
      await expect(crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, null, new Uint8Array()))
        .rejects.toThrow('crypto.subtle.sign() is unavailable during module initialization');
      expect(signs).not.toHaveBeenCalled();
      expect((await crypto.subtle.digest('SHA-256', new Uint8Array())).byteLength).toBe(32);
    } finally { keys.mockRestore(); signs.mockRestore(); }
  } finally {
    if (ordinary) Object.defineProperty(globalThis, '__exact_ordinary', ordinary);
    else delete globalThis.__exact_ordinary;
    values.mockRestore(); uuid.mockRestore(); rmSync(dir, { recursive: true, force: true });
  }
});

// LLP 1069.005 D2b on the JS target: under the driver a TypeScript source draws the launch seed's stream, from its
// first answer at boot. Seed 1's first id is the one a native module draws (js/tests/it/entropy.rs).
