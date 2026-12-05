import assert from 'node:assert/strict';
import test from 'node:test';
import {fileSystem} from '../file-layer.mjs';

function privateWindowScope(errorName = 'SecurityError') {
  return {
    navigator: {
      storage: {
        async getDirectory() {
          const err = new Error('private window OPFS blocked');
          err.name = errorName;
          throw err;
        },
      },
    },
    FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
  };
}

function opfsScope({alreadyPersisted = false, grantPersist = true} = {}) {
  let persistCalls = 0;
  const files = new Map();
  const makeHandle = name => ({
    kind: 'file',
    async createSyncAccessHandle() {
      let bytes = files.get(name) ?? new Uint8Array(0);
      return {
        getSize: () => bytes.length,
        read: (out, {at}) => {
          const slice = bytes.subarray(at, at + out.length);
          out.set(slice);
          return slice.length;
        },
        write: (buf, {at}) => {
          const next = new Uint8Array(Math.max(bytes.length, at + buf.length));
          next.set(bytes);
          next.set(buf, at);
          bytes = next;
          files.set(name, bytes);
          return buf.length;
        },
        truncate: len => {
          bytes = bytes.subarray(0, len);
          files.set(name, bytes);
        },
        flush() {},
        close() {},
      };
    },
  });
  const dir = {
    async getDirectoryHandle(_name, _opts) { return dir; },
    async getFileHandle(name, opts) {
      if (!files.has(name)) {
        if (!opts?.create) {
          const err = new Error('not found');
          err.name = 'NotFoundError';
          throw err;
        }
        files.set(name, new Uint8Array(0));
      }
      return makeHandle(name);
    },
    async *entries() {
      for (const name of files.keys()) yield [name, makeHandle(name)];
    },
  };
  return {
    persistCalls: () => persistCalls,
    scope: {
      navigator: {
        storage: {
          async getDirectory() { return dir; },
          async persisted() { return alreadyPersisted; },
          async persist() { persistCalls++; return grantPersist; },
          async estimate() { return {quota: 1024 * 1024, usage: 0}; },
        },
      },
      FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
    },
  };
}

test('sole-copy collection refuses volatile fallback by default when OPFS is unavailable (LLP 1209.000 D1)', async () => {
  const dir = fileSystem(privateWindowScope('SecurityError'));
  await assert.rejects(
    () => dir('notes-drafts', Promise.resolve(2), {soleCopy: true}),
    err => err?.kind === 'HostFailure' && /sole-copy/.test(err.reason),
  );
});

test('sole-copy collection succeeds on memory only when allowVolatileFallback is explicitly set', async () => {
  const dir = fileSystem(privateWindowScope('UnknownError'));
  const files = await dir('notes-drafts', Promise.resolve(2), {soleCopy: true, allowVolatileFallback: true});
  assert.equal(files.info.storage, 'memory');
  assert.equal(files.info.soleCopy, true);
  assert.equal(files.info.volatileFallback, true);
});

test('synced collection retains memory fallback in private windows when soleCopy is false', async () => {
  const dir = fileSystem(privateWindowScope('SecurityError'));
  const files = await dir('synced-notes', Promise.resolve(2), {soleCopy: false});
  assert.equal(files.info.storage, 'memory');
  assert.equal(files.info.soleCopy, undefined);
});

test('OPFS open actively requests navigator.storage.persist() when not yet persisted', async () => {
  const env = opfsScope({alreadyPersisted: false, grantPersist: true});
  const dir = fileSystem(env.scope);
  const files = await dir('notes', Promise.resolve(0), {soleCopy: true});
  await files.load(Promise.resolve(0));
  assert.equal(env.persistCalls(), 1);
  assert.equal(files.info.storage, 'opfs');
  assert.equal(files.info.persisted, true);
  assert.equal(files.info.volatileFallback, false);
  files.release();
});
