const AWAY = /* PAGE_AWAY_ENABLED */ true;
const NAME = /^(?!\.)[A-Za-z0-9._-]{1,64}$/;

export function refusal(kind, size = 0) {
  const text = {
    name: 'E0740: blob name is not allowed; fix: use 1 to 64 ASCII letters, digits, `-`, `_` or `.`, without a leading `.`',
    unavailable: 'E0741: storage is unavailable; fix: enable storage or choose another store',
    quota: `E0742: storage quota refused a ${size}-byte blob; fix: free storage or write a smaller blob`,
    fault: 'E0743: stored data or a storage operation failed; fix: reset bad data or reopen the store',
  }[kind];
  return Object.assign(Error(text), { code: text.slice(0, 5) });
}

export function validName(name) {
  if (typeof name !== 'string' || !NAME.test(name)) throw refusal('name');
  return name;
}

const plain = value => Object.prototype.toString.call(value) === '[object Object]';
const named = text => typeof text === 'string' && /^[\w-]+$/.test(text);
const audible = level => Number.isInteger(level) && level >= 0 && level <= 1000;
// One rule for what a setter accepts and what a load installs: a host can use only these.
const settingsValid = value => plain(value) && plain(value.keys) && plain(value.volumes)
  && Object.entries(value.keys).every(([code, action]) => /^\w+$/.test(code) && named(action))
  && Object.entries(value.volumes).every(([name, level]) => named(name) && audible(level));

export function pack(save, resume) {
  const tail = new TextEncoder().encode(JSON.stringify(resume));
  const bytes = new Uint8Array(4 + save.length + tail.length);
  new DataView(bytes.buffer).setUint32(0, save.length, true);
  bytes.set(save, 4); bytes.set(tail, 4 + save.length);
  return bytes;
}

// The identity a save was written under: its logic and content words, after its magic and version.
function identityOf(save) {
  if (save.length < 28 || new TextDecoder().decode(save.subarray(0, 8)) !== 'EXACT3GS') return null;
  const view = new DataView(save.buffer, save.byteOffset), word = at => `0x${view.getBigUint64(at, true).toString(16).padStart(16, '0')}`;
  return { logic: word(12), content: word(20) };
}

export function unpack(bytes) {
  if (bytes.length < 4) throw refusal('fault');
  const n = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  if (n > bytes.length - 4) throw refusal('fault');
  try {
    const resume = JSON.parse(new TextDecoder().decode(bytes.slice(4 + n)));
    if (AWAY && resume?.wall !== undefined && (!Number.isSafeInteger(resume.wall) || resume.wall < 0)) throw refusal('fault');
    if (resume?.settings === undefined || settingsValid(resume.settings)) return { save: bytes.slice(4, 4 + n), resume };
  } catch {}
  throw refusal('fault');
}

/** Restores a page's settings and save before its worker starts. */
export async function page(keys, config, supplied) {
  if (config.save === config.settings) {
    throw Error('save and settings names are distinct; fix: rename one');
  }
  const storage = supplied ?? await open(config);
  keys = { ...keys };
  const storedSettings = await storage.get(config.settings);
  const volumes = {};
  let surfaced = null;
  if (storedSettings) {
    let value;
    try { value = JSON.parse(new TextDecoder().decode(storedSettings)); } catch {}
    if (!settingsValid(value)) {
      surfaced = refusal('fault');
      await storage.drop(config.settings);
    } else {
      keys = { ...value.keys };
      Object.assign(volumes, value.volumes);
    }
  }
  const storedBlob = await storage.get(config.save);
  let stored;
  try { stored = storedBlob ? unpack(storedBlob) : null; }
  catch { surfaced ??= refusal('fault'); await storage.drop(config.save); stored = null; }
  if (stored?.resume?.settings) {
    keys = { ...stored.resume.settings.keys };
    for (const name of Object.keys(volumes)) delete volumes[name];
    Object.assign(volumes, stored.resume.settings.volumes);
  }
  const settings = () => ({ keys: { ...keys }, volumes: { ...volumes } });
  const snapshot = (held, contacts) => ({
    actions: [...new Set([...held].map(code => keys[code]).filter(Boolean))],
    contacts: structuredClone([...contacts.values()]),
    settings: settings(),
  });
  if (stored && stored.save.length === 0) stored = null;
  let tail = Promise.resolve();
  const enqueue = operation => {
    const done = tail.then(operation);
    tail = done.catch(() => {});
    return done;
  };
  let holding = null; // while a refused save holds its place, why the store writes nothing
  const write = async (world, next, name = config.save, reset = false) => {
    if (holding && !reset) throw Error(holding);
    const resume = { ...world?.resume, settings: next };
    await storage.put(name, pack(world?.save ?? [], resume));
    if (name === config.save) { stored = world; holding = null; }
  };
  const forget = () => enqueue(() => write(null, settings(), config.save, true));
  return {
    keys,
    get stored() { return stored; },
    error: surfaced,
    // A refused save is kept aside, never over an earlier one, before a fresh world replaces it.
    reject: report => enqueue(async () => {
      try {
        if (await storage.refused(config.save)) throw Error('one is kept already');
        await storage.putRefused(config.save, identityOf(stored.save), storedBlob);
        await write(null, settings());
      } catch (error) {
        holding = `the refused save was not kept aside (${error.message}): it stays where it is, and nothing is kept until a reset; reset permanently discards this save; fix: free storage or forgetRefused(), then reload; or reset`;
        report(holding);
      }
    }),
    controls({ request, release, held, contacts, stop }) {
      return {
        storage: () => storage.status,
        keep: (name = config.save, record, text = JSON.stringify(record ?? null), page = record === undefined ? undefined : JSON.parse(text)) => enqueue(async () => { // the record as it is when asked: a later change to the caller's object stores nothing
          if (name === config.settings) {
            throw Error('save and settings names are distinct; fix: rename one');
          }
          if (text.length > 256) throw Error('record over 256 characters; fix: keep less');
          const resume = { ...snapshot(held, contacts), page };
          const captured = await request('save');
          if (AWAY && captured.wall !== undefined) resume.wall = captured.wall;
          const save = Uint8Array.from(AWAY ? captured.bytes ?? captured : captured);
          await write({ save, resume }, settings(), name);
        }),
        stopDuringKeep: () => enqueue(async () => {
          const resume = snapshot(held, contacts);
          const captured = await request('save'), save = AWAY ? captured.bytes ?? captured : captured;
          if (AWAY && captured.wall !== undefined) resume.wall = captured.wall;
          const put = storage.interruptedPut(config.save, pack(save, resume));
          stop();
          await put;
        }),
        forget,
        refused: () => enqueue(() => storage.refused(config.save)),
        forgetRefused: () => enqueue(() => storage.dropRefused(config.save)),
        rebind: (value, nextKeys = plain(value) ? { ...value } : null) => enqueue(async () => {
          const next = { ...settings(), keys: nextKeys };
          if (!settingsValid(next)) throw Error('invalid bindings; fix: map codes to actions');
          await write(stored, next);
          release();
          for (const code of Object.keys(keys)) delete keys[code];
          Object.assign(keys, next.keys);
        }),
        volume: (name, level) => enqueue(async () => {
          if (!named(name) || !audible(level)) {
            throw Error('invalid volume; fix: name it, 0 through 1000');
          }
          const next = settings();
          next.volumes[name] = level;
          await write(stored, next);
          volumes[name] = level;
        }),
        settings,
      };
    },
    close: () => storage.close(),
  };
}

/** Installs a kept whole save and releases controls that were held in it. */
export function restore(stored, { put, invoke }) {
  if (!stored) return;
  put(Uint8Array.from(stored.save));
  try { invoke('load'); invoke('resume_live'); } catch (error) { return error; }
}

/** One dynamic-import surface keeps the optional chunk identical for both page threads. */
export default function use(kind, ...args) {
  if (kind === 'page') return page(...args);
  if (kind === 'restore') return restore(...args);
  throw Error('unknown store use; fix: choose page or restore');
}

const wait = request => new Promise((resolve, reject) => {
  request.onsuccess = () => resolve(request.result);
  request.onerror = () => reject(request.error);
});

export const opened = (name, factory = indexedDB) => new Promise((resolve, reject) => {
  const request = factory.open(name, 1);
  let finished = false;
  request.onupgradeneeded = () => {
    request.result.createObjectStore('blobs');
    request.result.createObjectStore('meta');
  };
  request.onsuccess = () => {
    if (finished) { request.result.close(); return; }
    finished = true;
    request.result.onversionchange = () => request.result.close();
    resolve(request.result);
  };
  request.onerror = request.onblocked = () => {
    if (!finished) { finished = true; reject(refusal('unavailable')); }
  };
});

function transaction(db, store, mode, operation, size = 0) {
  return new Promise((resolve, reject) => {
    let result;
    let tx;
    try { tx = db.transaction(store, mode, mode === 'readwrite' ? { durability: 'strict' } : undefined); }
    catch { reject(refusal('unavailable')); return; }
    tx.oncomplete = () => resolve(result);
    tx.onabort = tx.onerror = () => reject(tx.error?.name === 'QuotaExceededError' ? refusal('quota', size) : refusal('unavailable'));
    try { operation(tx.objectStore(store), value => { result = value; }); }
    catch { tx.abort(); }
  });
}

/** Opens one store for a page session and asks for persistent origin storage until the browser has answered once. A browser may hold its answer for a permission prompt, so the store opens without it: `status` takes the answer when it comes, and so does the marker that ends the asking. */
export async function open(config, database = 'exact-game-small-store', factory = indexedDB, origin = navigator.storage) {
  validName(config.save); validName(config.settings);
  let db;
  try { db = await opened(database, factory); } catch (error) { throw error?.code ? error : refusal('unavailable'); }
  const aside = save => IDBKeyRange.bound(['refused', save], ['refused', save, []]);
  const read = (store, key) => transaction(db, store, 'readonly', (object, result) => {
    const request = object.get(key); request.onsuccess = () => result(request.result);
  });
  try {
    const persistent = await origin?.persisted?.().catch(() => false) ?? false;
    const status = { available: true, persistent, evictable: !persistent, persistenceRequested: !!await read('meta', 'persistence-asked') };
    if (config.persist && !status.persistenceRequested) {
      status.persistenceRequested = true; // The marker is written when the browser answers: a prompt left open is no answer, and the next opening asks again.
      const answered = kept => { status.persistent = !!kept; status.evictable = !kept; return transaction(db, 'meta', 'readwrite', object => object.put(true, 'persistence-asked')); };
      Promise.resolve(origin?.persist?.()).catch(() => false).then(answered).catch(() => {});
    }
    return {
    status,
    async put(name, bytes) {
      validName(name); const copy = Uint8Array.from(bytes);
      await transaction(db, 'blobs', 'readwrite', object => object.put(copy, name), copy.byteLength);
    },
    async interruptedPut(name, bytes) {
      validName(name); const copy = Uint8Array.from(bytes);
      await transaction(db, 'blobs', 'readwrite', object => {
        object.put(copy, name); object.transaction.abort();
      }, copy.byteLength);
    },
    async get(name) {
      validName(name); const value = await read('blobs', name);
      return value === undefined ? undefined : new Uint8Array(value);
    },
    async drop(name) {
      validName(name); await transaction(db, 'blobs', 'readwrite', object => object.delete(name));
    },
    // A refused save is kept in the store's own `meta`, which no author's name reaches, by its save's name and identity.
    refused: save => read('meta', aside(save)).then(kept => kept ?? null),
    async putRefused(save, identity, bytes) {
      const kept = { save, identity, bytes: Uint8Array.from(bytes) };
      await transaction(db, 'meta', 'readwrite', object => object.add(kept, ['refused', save, identity?.logic ?? '', identity?.content ?? '']), kept.bytes.byteLength);
    },
    dropRefused: save => transaction(db, 'meta', 'readwrite', object => object.delete(aside(save))),
    async names() {
      const keys = await transaction(db, 'blobs', 'readonly', (object, result) => {
        const request = object.getAllKeys(); request.onsuccess = () => result(request.result);
      });
      return keys.map(validName).sort();
    },
      close() { db.close(); },
    };
  } catch (error) {
    db.close();
    throw error?.code ? error : refusal('unavailable');
  }
}
