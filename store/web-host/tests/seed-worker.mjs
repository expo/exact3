import './name-counts.mjs';
import {fileImports, fileSystem, refusal} from '../file-layer.mjs';
import {serve} from '../session.mjs';

const defect = new URL(location.href).searchParams.get('seed');
if (defect === 'stale-lookup') {
  const get = FileSystemDirectoryHandle.prototype.getFileHandle;
  let first = true;
  FileSystemDirectoryHandle.prototype.getFileHandle = async function (name, options) {
    const entry = await get.call(this, name, options);
    if (name === '0' && !options && first) {
      first = false;
      throw new DOMException('The lease appeared after lookup', 'NotFoundError');
    }
    return entry;
  };
}
// The order of an open's calls on the origin's own files: each as it starts, and a handle
// again as it settles. A file call is a sync handle's read, write, truncate, flush or size.
const order = [];
if (defect?.startsWith('order')) {
  const record = (target, method, tag) => {
    const real = target[method];
    target[method] = function (...args) {
      const call = tag(this, args);
      order.push(call);
      const result = real.apply(this, args);
      if (method === 'createSyncAccessHandle') result.then(() => order.push(`${call} settled`), () => order.push(`${call} refused`));
      return result;
    };
  };
  record(FileSystemDirectoryHandle.prototype, 'entries', () => 'list');
  record(FileSystemFileHandle.prototype, 'createSyncAccessHandle', file => `handle ${file.name}`);
  for (const method of ['read', 'write', 'truncate', 'flush', 'getSize']) record(FileSystemSyncAccessHandle.prototype, method, () => `file ${method}`);
  for (const method of ['persisted', 'estimate', 'getDirectory']) if (navigator.storage[method]) record(navigator.storage, method, () => method);
  // The module's load, held open until the lease is taken or refused, or for 300 ms where
  // a worker asks for no lease before it has the module.
  const streaming = WebAssembly.instantiateStreaming;
  WebAssembly.instantiateStreaming = async (...args) => {
    order.push('module');
    const result = await streaming(...args);
    const leased = () => order.some(call => call === 'handle 0 settled' || call === 'handle 0 refused');
    for (let waited = 0; waited < 300 && !leased(); waited += 5) await new Promise(done => self.setTimeout(done, 5));
    order.push('module settled');
    return result;
  };
}
const memoryScope = {navigator};
// The worker's clock, which a test stops and moves. A seeded clock is a second later at
// each reading, so every read of the allowance looks a second old.
let clock;
const now = performance.now.bind(performance);
performance.now = () => defect === 'quota-stale' || defect === 'debt-clock' ? (clock = (clock ?? 0) + 1000) : clock ?? now();
// The allowance reads the worker began: all of them, and those begun while a commit the
// page announced was still owed its reply.
const reads = {started: 0, pending: 0};
const commits = new Set();
// The reads not yet settled, and the commits that entered the module with one under way.
let owed = 0, readAt = 0, flying = 0, overlap = 0;
const began = read => {
  pace?.push(['e', 0, 0]);
  reads.started++;
  if (owed) reads.pending++;
  readAt = performance.now();
  flying++;
  return read().finally(() => flying--);
};
// The worker's rest, once a test holds it: the timer `serve` arms when its queue is empty
// runs when the page says that many milliseconds have passed with no request.
const timeout = self.setTimeout.bind(self), cancel = self.clearTimeout.bind(self);
let holds = false, resting, left = false;
// A seeded worker arms no rest once its origin has room again, and one arms no retry.
let rangeEnd;
self.setTimeout = (run, delay) => {
  // The worker arms its rest after paying the range's debt. Capture that
  // boundary even if the page sees the reply after the timer has fired.
  if (delay === 250 && rangeEnd) rangeEnd.resolve(pace.slice());
  if (!holds) return timeout(run, delay);
  if ((defect === 'debt-pool-unarmed' && !room) || (defect === 'debt-pool-untried' && delay >= 5000)) return;
  return resting = {run, delay};
};
self.clearTimeout = token => token === resting ? (resting = undefined) : cancel(token);
// An estimate that takes two seconds of the clock a test stepped. A seeded one moves the
// clock once the worker has stamped its read, as a worker that stamps a read's start sees it.
const slow = () => {
  if (defect === 'quota-own-slow') clock += 2000;
  let late = Promise.resolve();
  for (let hop = 0; hop < 12; hop++) late = late.then(() => {});
  if (defect === 'quota-own-late') late.then(() => { clock += 2000; });
};
const estimate = navigator.storage.estimate?.bind(navigator.storage);
if (estimate) navigator.storage.estimate = () => began(estimate);
// An origin with a quota the page sets, which holds this store and what else the page says.
const quota = {limit: 0, refused: 0, other: 0};
let refusedLast = false;
const charged = () => [...current?.handles.values() ?? []].reduce((sum, handle) => sum + handle.getSize(), 0);
const quotaScope = {FileSystemFileHandle, navigator: {storage: {
  getDirectory: () => navigator.storage.getDirectory(),
  estimate: () => began(async () => (slow(), {quota: quota.limit, usage: charged() + quota.other})),
}}};
// A window that has the directory call and refuses it, as a private one does: `refused-directory:`
// and the name of the error it is refused with, at every call, `refused-once:` at a
// worker's first call alone, and `refused-later:` at every call but the first. `refused-file:` is a directory whose first file call, the look
// for the store's own directory, is refused with that name; `refused-file-all:` is that
// under a worker that answers every failure of its files with the memory store.
const [refusedAt, refusedAs] = defect?.startsWith('refused-') ? defect.split(':') : [];
let asked = 0;
const refusedScope = {FileSystemFileHandle, navigator: {storage: {
  getDirectory: async () => {
    const refused = () => Promise.reject(new DOMException('the test refused this call', refusedAs));
    if (refusedAt === 'refused-once' ? asked++ : refusedAt === 'refused-later' && !asked++) return navigator.storage.getDirectory();
    return refusedAt.startsWith('refused-file') ? {getDirectoryHandle: refused} : refused();
  },
  estimate: () => navigator.storage.estimate(), persisted: () => navigator.storage.persisted(),
}}};
const browserFiles = fileSystem(defect === 'memory' ? memoryScope : refusedAt ? refusedScope : defect?.startsWith('quota') ? quotaScope : self);
const volatileFiles = fileSystem(memoryScope);
let counts;
// The open store's files, and the manifest slots as they were when a test closed its handles.
let current;
const stale = new Map();

function makeFiles() {
  return async (name, create) => {
    // A worker that looks for its directory only once it has the module.
    if (defect === 'order-module') await create;
    const files = await browserFiles(name, create).catch(error => {
      if (refusedAt !== 'refused-file-all') throw error;
      return volatileFiles(name, create);
    });
    if (!files) return null;
    current = files;
    if (defect === 'order-sizes') {
      // A worker that asks each file its length for the allowance of an open.
      const refresh = files.refresh;
      files.refresh = estimate => refresh(estimate);
    }
    if (defect === 'order-step') {
      // A worker whose open flushes a pool file, as one that takes a pool step does.
      const load = files.load;
      files.load = async pool => {
        await load(pool);
        files.handles.get(2).flush();
      };
    }
    // The lease taken late: slot 0's handle is asked for 30 ms after the module's load has
    // settled, so a refusal of the module or of the options lands first. `lease-late-kept`
    // is a worker whose load ends at that refusal: it releases before the handle arrives.
    if (defect?.startsWith('lease-late')) {
      const {acquire, load} = files;
      files.acquire = async (index, entry) => {
        for (let waited = 0; index === 0 && (!loaded || waited < 30); waited += loaded ? 5 : 0) await new Promise(done => timeout(done, 5));
        return acquire(index, entry);
      };
      if (defect === 'lease-late-kept') files.load = ready => Promise.race([load(ready), ready.then(() => new Promise(() => {}))]);
    }
    if (defect === 'small' || defect === 'small-stuck') {
      // A pool of four files, which the store fills at its first freeze.
      const load = files.load;
      files.load = () => load(4);
    }
    // An allowance that counts the pool's units as room, one read only at load, and one
    // read again only after a refusal.
    if (defect === 'quota-units') files.refresh = async () => { files.info.allowance = BigInt(quota.limit); };
    // A worker that reads its allowance only after the reply behind a refused pool step.
    if (defect === 'debt-step-late') {
      const refresh = files.refresh;
      files.refresh = async () => { if (!stepRefused) await refresh(); };
    }
    // A worker whose loop reads nothing before a call of its own, however old its figure,
    // and one that reads nothing after a call of its own that the module refused.
    if (defect === 'quota-own-stale' || defect === 'quota-own-refused') {
      const refresh = files.refresh;
      files.refresh = async () => { if (defect === 'quota-own-stale' ? last !== 'd' || unanswered : !unanswered) await refresh(); };
    }
    if (defect === 'quota-once' || defect === 'quota-refused') {
      const refresh = files.refresh;
      files.refresh = async () => { if (files.info.allowance === null || refusedLast) await refresh(); };
    }
    // A worker whose loop lets the throw of its own call out, as it did before the failure
    // was kept, and one that forgets the failure and goes on into the module.
    if (defect?.endsWith('escapes')) Object.defineProperty(files, 'failed', {set() { throw Error('the throw left the loop'); }});
    if (defect?.endsWith('forgets')) Object.defineProperty(files, 'failed', {get() {}, set() {}});
    if (defect === 'order-reads') {
      // A worker that reads slot 1 before it holds the lease.
      const load = files.load;
      files.load = async pool => {
        const directory = await (await navigator.storage.getDirectory()).getDirectoryHandle(name);
        await files.acquire(1, await directory.getFileHandle('1'));
        files.handles.get(1).read(new Uint8Array(1), {at: 0});
        return load(pool);
      };
    }
    if (defect === 'second') {
      const load = files.load;
      files.load = async pool => {
        try { await load(pool); }
        catch (error) {
          // Contention is the platform's own error here and `Busy` once the open maps it.
          if (refusal(error).kind !== 'Busy') throw error;
          files.release();
          const shadow = await volatileFiles(name, true);
          await shadow.load(pool);
          Object.assign(files, shadow);
        }
      };
    }
    return files;
  };
}

function imports(files, view) {
  const host = fileImports(files, view);
  const {write, truncate, read: readFile} = host;
  // The pool hands out a file by writing its unit at offset 0, and takes one back by
  // truncating it to nothing. Raw file 2 holds the first log.
  if (defect === 'needed') host.write = (file, at, ptr, count) => file > 2 && at === 0n ? -4 : write(file, at, ptr, count);
  if (defect === 'finished') host.truncate = (file, length) => file > 1 && length === 0n ? 0 : truncate(file, length);
  if (defect === 'cleanup' || defect === 'small-stuck') host.truncate = (file, length) => file > 1 && length === 0n ? -4 : truncate(file, length);
  // Armed, the origin has no room for a pool file's unit: every hand-out is refused, or
  // as many as the page said, after which it has room.
  if (defect?.startsWith('debt-pool')) host.write = (file, at, ptr, count) => armed && file > 1 && at === 0n && count === 4096 ? (--room || (armed = false), -3) : write(file, at, ptr, count);
  // Armed, the origin answers as many reads of the store's files as the page said and
  // refuses the next, until the range that met it returns.
  if (defect?.startsWith('debt-idle')) host.read = (file, at, ptr, count) => armed && file > 1 && --room < 0 ? -4 : readFile(file, at, ptr, count);
  if (defect === 'quota-own-held') {
    // A worker that answers the store the figure of its open for ever.
    const figure = host.allowance;
    let first;
    host.allowance = () => first ??= figure();
  }
  if (defect?.startsWith('quota')) {
    // The browser charges every byte of every file, the pool's units among them.
    host.write = (file, at, ptr, count) => {
      const grows = Number(at) + count - Number(host.len(file));
      if (grows > 0 && charged() + quota.other + grows > quota.limit) return quota.refused++, -3;
      return write(file, at, ptr, count);
    };
  }
  if (defect === 'unfenced') {
    // The writer check reads both slots. Answer it from the copies this writer last saw.
    const {len, read} = host;
    host.len = file => stale.has(file) ? BigInt(stale.get(file).length) : len(file);
    host.read = (file, at, ptr, count) => {
      const slot = stale.get(file);
      if (!slot) return read(file, at, ptr, count);
      if (Number(at) + count > slot.length) return -2;
      view(ptr, count).set(slot.subarray(Number(at), Number(at) + count));
      return 0;
    };
  }
  // A pool file's first unit is the pool's and its second begins the numbered file.
  if (defect === 'offset') host.write = (file, at, ptr, count) => write(file, file > 1 && at > 4096n ? at + 1n : at, ptr, count);
  if (defect === 'inventory') {
    // The inventory reads each pool file's unit. Hide the one that names file 20.
    host.read = (file, at, ptr, count) => {
      const code = readFile(file, at, ptr, count);
      const unit = view(ptr, count);
      if (file > 1 && at === 0n && count === 4096 && unit[12] === 20) unit.fill(0);
      return code;
    };
  }
  const counted = Object.fromEntries(Object.entries(host).map(([name, call]) => [name, (...args) => {
    // Armed, a file call throws through the module where the shipped one returns a code.
    if (defect === 'own-file' && armed) {
      thrown = true;
      throw new DOMException('the file call threw', 'InvalidStateError');
    }
    // A module that writes a slice a block at a time: each block is a call of its own.
    if (defect === 'write-blocks' && name === 'write' && args[3] > 4096) {
      let code = 0;
      for (let done = 0; done < args[3] && !code; done += 4096) code = counted.write(args[0], args[1] + BigInt(done), args[2] + done, Math.min(4096, args[3] - done));
      return code;
    }
    if (name !== 'files' && name !== 'allowance') fileCalls++;
    if (name === 'write') wrote += args[3];
    if (counts && name === 'write') counts.wrote = (counts.wrote ?? 0) + args[3];
    // A pool step is a truncate, or a unit written at a pool file's start.
    if (name === 'truncate' || (name === 'write' && args[1] === 0n && args[3] === 4096)) steps++;
    if (counts) counts.calls[name] = (counts.calls[name] ?? 0) + 1;
    // A pool file's unit, written at its start: a hand-out.
    if (counts && name === 'write' && args[1] === 0n && args[3] === 4096) counts.units = (counts.units ?? 0) + 1;
    return call(...args);
  }]));
  const read = counted.read;
  counted.read = (...args) => {
    if (counts) counts.readBytes += args[3];
    if (defect === 'batch-reads' && counts) read(...args);
    return read(...args);
  };
  const flush = counted.flush;
  if (defect === 'calls') counted.flush = file => { counted.len(file); return flush(file); };
  return counted;
}

const instantiate = WebAssembly.instantiateStreaming;
// The modules this worker has loaded.
let loaded = 0;
WebAssembly.instantiateStreaming = async (response, {host}) => {
  const visit = host.visit;
  host.visit = (...args) => {
    if (counts) counts.calls.visit = (counts.calls.visit ?? 0) + 1;
    return visit(...args);
  };
  const product = await instantiate(response, {host});
  const wasm = product.instance.exports;
  // A module from another build, without an export the worker's loop calls; and, seeded,
  // one whose `debt` throws when the loop calls it, as a missing export does unchecked.
  // `lease-late-debt` is such a module at the worker's first load and a whole one after.
  if (defect === 'module-no-debt' || defect === 'module-no-maintain' || (defect === 'lease-late-debt' && !loaded++)) {
    const exports = {...wasm};
    delete exports[defect.split('-').pop()];
    return {instance: {exports}};
  }
  loaded++;
  // A module whose `debt` traps when it is asked of a commit's bytes, as the worker asks
  // behind a commit it has written, and answers where it is asked of none.
  if (defect?.startsWith('module-debt-traps')) return {instance: {exports: {...wasm, debt(session, bytes) {
    if (bytes) throw new WebAssembly.RuntimeError('unreachable');
    return wasm.debt(session, bytes);
  }}}};
  if (defect === 'module-debt-throws') return {instance: {exports: {...wasm, debt() { throw TypeError('wasm.debt is not a function'); }}}};
  if (defect?.startsWith('own')) {
    // A call of the worker's own that does not return. Armed, the module says a debt is
    // owed, and its maintenance call traps (a module of one function, `unreachable`) or, in
    // `own-file`, makes a file call that throws. `entered` counts the calls into the module
    // after that.
    const trap = defect !== 'own-file' && new WebAssembly.Instance(new WebAssembly.Module(Uint8Array.of(
      0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0, 7, 8, 1, 4, 0x74, 0x72, 0x61, 0x70, 0, 0, 10, 5, 1, 3, 0, 0, 11))).exports.trap;
    return {instance: {exports: Object.fromEntries(Object.entries(wasm).map(([name, call]) => [name, typeof call !== 'function' ? call : (...args) => {
      if (thrown) entered++;
      if (armed && name === 'debt') return 1;
      if (armed && trap && name === 'maintain') {
        thrown = true;
        trap();
      }
      return call(...args);
    }]))}};
  }
  if (defect === 'none' || defect?.startsWith('debt') || defect?.startsWith('rest') || defect?.startsWith('quota-own')) {
    // The module's calls in order, each with the bytes it wrote and its pool steps: `c` a
    // commit, `m` a maintenance call made while the debt was owed, `s` one made with none
    // owed, which is a call of a store left alone or a request's, and `g` a get. A seeded
    // module says no debt is owed, or says one is owed until maintenance owes nothing.
    const logged = (letter, call) => (...args) => {
      wrote = steps = 0;
      last = letter;
      if (letter === 'c' && flying) overlap++;
      committed ||= letter === 'c';
      const tag = call(...args);
      if (letter === 'm') going = more = !tag && new BigUint64Array(wasm.memory.buffer, wasm.details(args[0]), 1)[0] !== 0n;
      unanswered = letter === 'm' && tag !== 0;
      // In the case of work done with no request waiting, `f` is a call made while the
      // module said work was in flight and no commit waited.
      pace?.push([letter === 'm' && !owes ? 's' : letter === 'm' && owes === 2 && defect.startsWith('debt-idle') ? 'f' : letter, wrote, steps]);
      return tag;
    };
    return {instance: {exports: {...wasm, commit: logged('c', wasm.commit), maintain: logged('m', wasm.maintain),
      get: logged('g', wasm.get),
      // A range ends the fault the page armed for it. A seeded module tells the debt only
      // of a range it answered: behind one it refused it says nothing is owed.
      range: (...args) => {
        const tag = wasm.range(...args);
        armed = false;
        untold ||= tag !== 0 && defect === 'debt-idle-untold';
        return tag;
      },
      // The pool step of the worker's first call of its own is refused as full, once. A
      // seeded worker does not see the refused step of a call made since a rest passed,
      // and one does not see that of a call made behind a request.
      served: session => {
        const letter = pace?.at(-1)?.[0];
        if (defect.startsWith('debt-step') && owes && !stepped && letter === 'm') return stepped = stepRefused = true, pace.push(['p', 0, 0]), 6;
        stepRefused &&= letter !== 'c';
        last = 's';
        const tag = wasm.served(session);
        if (tag) going = false;
        if (tag && defect.startsWith('debt-pool')) pace?.push(['p', 0, 0]);
        // A seeded worker keeps a step's refusal across a step of its own call that was
        // accepted, until a reply carries it.
        kept = tag || (left && defect === 'debt-pool-kept' ? kept : 0);
        return defect === (left ? 'debt-pool-forgets' : 'debt-pool-rearms') ? 0 : kept;
      },
      // A seeded module owes nothing at an open, whatever its logs hold, until a commit.
      // One never says work is in flight, so its worker waits for its rest. One answers of
      // a held reply as of a light commit, so it is posted once the logs are under five sixths.
      debt: (session, bytes) => (asks = () => wasm.debt(session, 0), last = 'd', owes = untold || defect === 'debt-none' || (defect === 'debt-open-waits' && !committed) ? 0 : defect === 'debt-all' && more ? 1 : (defect === 'debt-idle-owed' ? Math.sign : Number)(wasm.debt(session, defect === 'debt-reads-wait' ? 1e9 : defect === 'debt-held-light' ? bytes || 1 : bytes) % (defect === 'debt-idle-waits' ? 2 : 3)))}}};
  }
  if (defect !== 'batch-views' && defect !== 'batch-views-missing') return product;
  return {instance: {exports: {...wasm, get_many(session) {
    const tag = wasm.get_many(session);
    if (tag) return tag;
    const [ptr, count] = new BigUint64Array(wasm.memory.buffer, wasm.details(session), 3);
    const entries = new DataView(wasm.memory.buffer, Number(ptr), Number(count) * 8);
    if (count !== 2n || entries.getUint32(0, true) !== 0 || entries.getUint32(4, true) !== 0xffffffff ||
        entries.getUint32(8, true) !== 0 || entries.getUint32(12, true) !== 0) {
      throw Error('batch descriptors do not distinguish missing from empty by length');
    }
    if (defect === 'batch-views-missing') entries.setUint32(4, 0, true);
    return tag;
  }}}};
};

let dispatch;
// The pace log a test asked for, the bytes the module's current call wrote and the pool
// steps it took, whether its last maintenance call owed more and what it last said of the
// debt.
let pace, wrote = 0, steps = 0, more = false, owes = 0, fileCalls = 0;
// Whether the worker's last maintenance call leaves a store left alone another: it owed
// more, and neither it nor its pool step was refused.
let going = false;
// Whether the page armed the fault of the worker's own call, whether that call threw, and
// the calls into the module since.
let armed = false, thrown = false, entered = 0, room = Infinity;
// Whether a seed has refused a pool step, and whether no commit has entered the module since.
let stepped = false, stepRefused = false, committed = false;
// The module's call the worker made last, by its letter in the pace log: `d` its question
// of the debt, `s` its question of the pool's step, and `r` once a reply is posted. And
// whether a maintenance call was refused with no reply posted since: a call of the worker's own.
let last, unanswered = false;
let traceReplies = defect?.startsWith('debt-held');
// The refusal a seeded worker keeps, and the commits that arrived next behind an open
// while a commit was unanswered.
let kept = 0, prior, swallows = false, untold = false;
// What the module says of a commit that is not light, while its store is open, and the
// close whose reply a seeded worker posts ahead of a commit's.
let asks, closing, late;
const behind = new WeakSet();
// A worker that lets no message arrive between two maintenance calls of its own.
if (defect === 'debt-no-yield') {
  self.MessageChannel = class {
    port1 = {};
    port2 = {postMessage: () => queueMicrotask(() => this.port1.onmessage())};
  };
}
const set = Uint8Array.prototype.set;
Uint8Array.prototype.set = function (bytes, offset) {
  if (counts) {
    counts.copies += 1;
    counts.bytes += bytes.byteLength;
    if (defect === 'copies') {
      counts.copies += 1;
      counts.bytes += bytes.byteLength;
      set.call(this, bytes, offset);
    }
  }
  return set.call(this, bytes, offset);
};

serve({
  set onmessage(run) { dispatch = run; },
  postMessage(reply, transfers) {
    if (counts) {
      reply.counts = counts;
      counts = undefined;
    }
    refusedLast = defect === 'quota-refused' && (!reply.ok || reply.preparation !== undefined);
    // A seeded worker says a store is new by the names it made.
    if (defect === 'fresh-made' && reply.value?.made !== undefined) reply.value.fresh = reply.value.made > 0;
    last = 'r';
    if (traceReplies) pace?.push(['r', 0, 0]);
    // A seeded worker serves the commit behind a held reply ahead of it, where a call of its own was refused.
    const jumps = defect === 'quota-own-jumps' && unanswered && commits.size > 1;
    unanswered = !!(kept = 0);
    // A seeded worker's refused reply swallows a pool step's refusal: the next reply carries none.
    if (defect?.endsWith('-swallows')) {
      if (swallows) delete reply.preparation;
      swallows = !reply.ok;
    }
    // A seeded worker serves a close ahead of the reply it holds.
    if ((jumps || (defect === 'queue-close-first' && closing)) && commits.has(reply.id)) late = [reply, transfers];
    else self.postMessage(reply, transfers);
    if ((reply.id === closing || defect === 'quota-own-jumps') && late && late[0] !== reply) self.postMessage(...late, closing = late = undefined);
    const commit = commits.delete(reply.id);
    if (commit && owed) owed--;
    // A worker that reads again after an accepted commit's reply too.
    if (defect === 'quota-commit' && commit && reply.ok && performance.now() - readAt >= 1000) current.refresh();
  },
// A seeded worker makes every request wait behind a held reply, as a large commit does,
// and one holds no reply. One holds the reply of a commit posted with an open for the
// calls the open owes. One never takes a store for left alone, and one takes it so at
// once. One never tries a call again behind a refused one. One lets a commit that arrived
// next behind an open, a refused one too, pass a reply that is held. One that holds no
// reply tries no refused commit again either, as `quota-own-untried` under a quota.
}, makeFiles, imports, defect === 'debt-reads-wait' ? () => true : defect === 'debt-holds-none' || defect === 'quota-own-untried' ? () => false : defect === 'debt-open-first' ? data => data?.op === 'commit' : defect === 'debt-open-any' ? data => data?.op === 'commit' && !behind.has(data) : undefined,
  defect === 'rest-never' ? 2e9 : defect === 'rest-none' ? 0 : undefined, defect === 'quota-own-retry-never' ? 2e9 : undefined);

self.onmessage = async event => {
  const {data} = event;
  if (data.op === 'quota') {
    if (data.limit) quota.limit = data.limit;
    if (data.other) {
      quota.other = data.other;
      pace?.push(['q', 0, 0]);
    }
    self.postMessage({id: data.id, ok: true, value: quota.refused});
  } else if (data.op === 'clock') {
    clock = (clock ?? now()) + data.add;
    self.postMessage({id: data.id, ok: true, value: null});
  } else if (data.op === 'mute') {
    // Never answered: what a worker that hangs looks like to the page.
  } else if (data.op === 'rest') {
    // Holds the worker's rest from here on, lets `ms` pass with no request, and answers
    // whether a rest was armed and whether it ran.
    holds = true;
    // A reply that met a refusal is posted before the read behind it, and the worker arms
    // its rest after that read: the answer waits for the reads under way and one turn more,
    // unless the page says `now`, where its next message must arrive behind the first call.
    while (flying) await new Promise(resolve => timeout(resolve, 1));
    if (!data.now) await new Promise(resolve => timeout(resolve, 0));
    // The timer armed is the rest, or the one retry behind a refused call, which is longer.
    // A seeded worker arms that one again behind each call it tries.
    const retry = resting?.delay >= 5000 && defect !== 'rest-never', armed = resting !== undefined && !retry;
    const ran = resting !== undefined && data.ms >= resting.delay;
    if (ran) {
      const {run} = resting;
      resting = defect === 'quota-own-retry-again' && retry ? resting : undefined;
      left = true;
      run();
    }
    self.postMessage({id: data.id, ok: true, value: {armed, ran, retry}});
  } else if (data.op === 'arm') {
    armed = !data.off;
    room = data.after ?? Infinity;
    self.postMessage({id: data.id, ok: true, value: {entered}});
  } else if (data.op === 'order') {
    // Answers the calls since the last asking.
    self.postMessage({id: data.id, ok: true, value: order.splice(0)});
  } else if (data.op === 'rangeCalls') {
    const log = await rangeEnd.promise;
    rangeEnd = undefined;
    self.postMessage({id: data.id, ok: true, value: log});
  } else if (data.op === 'pace') {
    // Answers the log since the last asking and whether the debt is still being paid. The
    // worker goes on behind a read it waits for, so the answer waits for that read too.
    for (let read = flying; flying || read; read = 0) await new Promise(resolve => timeout(resolve, 1));
    // And whether a store left alone has another call to make, and the file calls so far.
    self.postMessage({id: data.id, ok: true, value: {log: pace ?? [], owed: owes !== 0, overlap, going, files: fileCalls, ...(data.waits && {waits: asks?.() === 1})}});
    pace = [];
    if (data.replies) traceReplies = true;
    overlap = 0;
  } else if (data.op === 'reads') {
    // Answers the counts since the last asking, and takes the number of commits to come.
    self.postMessage({id: data.id, ok: true, value: {...reads, ...(data.held && {allowance: current.info.allowance})}});
    reads.started = reads.pending = 0;
    owed = data.commits ?? 0;
  } else if (data.op === 'probe') {
    const files = await browserFiles(data.name, true);
    try {
      await files.load(8);
      const buffer = Uint8Array.of(11, 22, 33, 44, 55, 66);
      const host = fileImports(() => files, (ptr, count) => buffer.subarray(ptr, ptr + count));
      const wrote = host.write(9, 4n, 0, 2);
      const read = host.read(9, 4n, 2, 2);
      let eof = host.read(9, 5n, 4, 2);
      if (defect === 'eof' && eof === -2) {
        buffer[5] = 0;
        eof = 0;
      }
      const empty = host.read(9, 7n, 4, 0);
      self.postMessage({id: data.id, ok: true, value: {wrote, read, eof, empty, buffer}});
    } catch (error) {
      self.postMessage({id: data.id, ok: false, refusal: {kind: error.name, reason: error.message}});
    } finally {
      files.release();
    }
  } else if (data.op === 'park') {
    // Close every handle and keep the session: a writer whose handles are gone.
    for (const [number, handle] of current.handles) {
      if (number < 2) {
        const slot = new Uint8Array(handle.getSize());
        handle.read(slot, {at: 0});
        stale.set(number, slot);
      }
      if (number !== 0) handle.close();
    }
    current.handles.get(0).close();
    current.handles.clear();
    self.postMessage({id: data.id, ok: true, value: null});
  } else if (data.op === 'unpark') {
    // Take the lease, then a handle on every fixed name, as raw files in order.
    try {
      const directory = await (await navigator.storage.getDirectory()).getDirectoryHandle(data.name);
      const numbers = [];
      for await (const name of directory.keys()) numbers.push(name[0] === 'p' ? Number(name.slice(1)) + 2 : Number(name));
      for (const number of numbers.sort((a, b) => a - b)) {
        await current.acquire(number, await directory.getFileHandle(number < 2 ? String(number) : `p${number - 2}`));
      }
      self.postMessage({id: data.id, ok: true, value: numbers});
    } catch (error) {
      current.release();
      self.postMessage({id: data.id, ok: false, refusal: {kind: error.kind ?? error.name, reason: error.message}});
    }
  } else if (data.hold) {
    self.postMessage({id: data.id, held: true});
  } else {
    if (data.op === 'range' && data.traceRange) {
      pace = [];
      rangeEnd = Promise.withResolvers();
    }
    if (data.count) counts = {calls: {}, copies: 0, bytes: 0, readBytes: 0};
    left = false;
    if (data.op === 'commit' && prior === 'open' && commits.size) behind.add(data);
    if (data.op === 'commit') commits.add(data.id);
    if (data.op === 'close') closing = data.id;
    prior = data.op;
    if (data.op === 'get') pace?.push(['a', 0]);
    if (data.op === 'commit' && defect?.startsWith('debt-idle')) pace?.push(['k', 0]);
    dispatch(event);
  }
};
