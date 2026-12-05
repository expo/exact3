import {fileImports, fileSystem, refusal, refuse} from './file-layer.mjs';

const absent = 0xffffffffffffffffn;
// The least time between two allowance reads that no refusal asked for (INTERFACE.md).
const stale = 1000;
const kinds = [null, 'KeyOutOfBounds', 'ReservedKey', 'BatchOutOfBounds', 'Superseded', 'Busy',
  'Full', 'HostFailure', 'NotAByteStore', 'UnsupportedFormat', 'CannotRecover'];
function uint(value, max = absent) {
  if (typeof value !== 'bigint' || value < 0n || value > max) throw TypeError('expected an unsigned store integer');
  return value;
}
export function serve(scope, makeFiles = fileSystem, imports = fileImports, waits = (data, ahead) => data?.op === 'commit' && data !== ahead, rest = 250, again = 5000) {
  const directory = makeFiles(scope);
  let files, wasm, handle, rows, remaining, preparation, read, reading;
  const view = (ptr, count) => new Uint8Array(wasm.memory.buffer, ptr >>> 0, count >>> 0);
  const fields = () => new BigUint64Array(wasm.memory.buffer, wasm.details(handle) >>> 0, 3);
  const host = {
    ...imports(() => files, view),
    visit(key, keyLen, value, valueLen) {
      const answer = value ? view(value, valueLen).slice() : null;
      rows.push(keyLen ? [view(key, keyLen).slice(), answer] : answer);
      return --remaining > 0 ? 1 : 0;
    },
  };
  async function start() {
    const reply = await fetch(new URL('./store.wasm', import.meta.url));
    if (!reply.ok) throw Error(`could not load byte store module (${reply.status})`);
    const {instance} = await WebAssembly.instantiateStreaming(reply, {host});
    wasm = instance.exports;
    // The loop below calls these two outside any request, where no reply could report one
    // missing: an open refuses a module that was not published with this worker.
    const lost = ['debt', 'maintain'].find(name => !wasm[name]);
    if (lost) throw Error(`store.wasm has no ${lost} export: publish it with this worker`);
    handle = wasm.session_new();
  }
  function check(code, opening = false) {
    if (!code) return;
    const [first, second, repair] = fields();
    const kind = kinds[code];
    const detail = opening ? {duringRepair: repair !== 0n} : {};
    switch (kind) {
      case 'KeyOutOfBounds': detail.bytes = Number(first); break;
      case 'Superseded': Object.assign(detail, {requested: first, recorded: second}); break;
      case 'UnsupportedFormat': detail.version = Number(first); break;
      case 'HostFailure':
      case 'CannotRecover': detail.reason = new TextDecoder().decode(view(Number(first), Number(second))); break;
    }
    refuse(kind, detail);
  }
  function release() {
    if (handle && !files?.failed) wasm.session_drop(handle);
    handle = 0;
    wasm = undefined;
    files?.release();
    files = undefined;
  }
  // The module serves the store's file requests inside each call the store accepts, from
  // its pool. This reads how that went.
  function served() {
    try { check(wasm.served(handle)); }
    catch (error) { preparation = refusal(error); }
  }
  async function open({name, epoch, options, soleCopy, allowVolatileFallback}, destroy) {
    if (files) refuse('Busy', destroy ? {} : {duringRepair: false});
    let ready;
    try {
      if (typeof name !== 'string' || !name.length || name === '.' || name === '..' || /[/\\\0]/.test(name)) throw TypeError('use one directory component for the store name');
      if (!destroy) uint(epoch);
      // The module loads while the directory is found and the lease is taken. `ready` is its
      // count of pool files once it and the options are accepted: a name is made after that.
      (ready = start().then(() => {
        if (options !== undefined) {
          const {sliceBytes, freezeBytes, levelRatio, backpressureBytes} = options;
          if (!Number.isInteger(sliceBytes) || sliceBytes < 0 || sliceBytes > 0xffffffff) throw TypeError('sliceBytes must be a u32');
          check(wasm.options(handle, sliceBytes, uint(freezeBytes), uint(levelRatio), uint(backpressureBytes)));
        }
        return wasm.pool();
      })).catch(() => {});
      files = await directory(name, !destroy && ready, {
        soleCopy: Boolean(soleCopy),
        allowVolatileFallback: Boolean(allowVolatileFallback),
      });
      await (files ? files.load(ready).finally(() => ready) : ready);
      if (files) {
        read = performance.now();
        check(destroy ? wasm.destroy(handle) : wasm.open(handle, epoch), !destroy);
        served(files.info.fresh = fields()[0] !== 0n);
        if (!destroy) return files.info;
      }
      release();
      return null;
    } catch (error) {
      // The files' load has ended and the module's settles here: no handle and no module arrive in a session already released.
      await ready?.catch(() => {});
      release();
      const detail = refusal(error);
      if (!destroy) detail.duringRepair ??= false;
      throw detail;
    }
  }

  function packet(bytes) {
    if (!(bytes instanceof Uint8Array)) throw TypeError('expected store request bytes');
    const ptr = wasm.input(handle, bytes.byteLength);
    if (!ptr) refuse('Full');
    view(ptr, bytes.byteLength).set(bytes);
  }

  async function dispatch(message) {
    const {op, bytes, reverse, strict, stopAfter} = message;
    if (op === 'open' || op === 'destroy') return open(message, op === 'destroy');
    if (!files) refuse('HostFailure', {reason: 'open the byte store first'});
    if (files.failed && op !== 'close') throw files.failed;
    switch (op) {
      case 'get_many': {
        packet(bytes);
        check(wasm.get_many(handle));
        const [ptr, count] = fields(), length = Number(count);
        const entries = new DataView(wasm.memory.buffer, Number(ptr), length * 8);
        try {
          return Array.from({length}, (_, i) => {
            const value = entries.getUint32(i * 8, true), size = entries.getUint32(i * 8 + 4, true);
            return size === 0xffffffff ? null : view(value, size).slice();
          });
        } finally { wasm.input(handle, 0); }
      }
      case 'get':
      case 'range': {
        if (op === 'range' && (typeof reverse !== 'boolean' ||
          (stopAfter !== undefined && !(Number.isSafeInteger(stopAfter) && stopAfter >= 1)))) {
          throw TypeError('range needs a direction and a positive stopAfter when supplied');
        }
        packet(bytes);
        rows = [];
        remaining = stopAfter ?? Infinity;
        try {
          check(wasm[op](handle, Number(reverse)));
          return op === 'get' ? rows[0] : rows;
        } finally { rows = undefined; }
      }
      case 'commit': {
        if (typeof strict !== 'boolean') throw TypeError('commit needs a durability');
        packet(bytes);
        check(wasm.commit(handle, Number(strict)));
        served();
        return null;
      }
      case 'maintain': {
        check(wasm.maintain(handle));
        const more = fields()[0] !== 0n;
        served();
        return more;
      }
      case 'space': {
        check(wasm.space(handle));
        const [disk, reclaimable, allowance] = fields();
        return {disk, reclaimable, allowance: allowance === absent ? null : allowance};
      }
      case 'backpressure_count':
        check(wasm.backpressure_count(handle));
        return fields()[0];
      case 'close':
        if (!files.failed) check(wasm.close(handle));
        release();
        return null;
      default: throw TypeError('unknown byte store operation');
    }
  }

  function transfers(value) {
    if (value instanceof Uint8Array) return [value.buffer];
    if (Array.isArray(value)) return value.flatMap(transfers);
    return [];
  }

  async function answer(data) {
    const id = data?.id;
    let refused = true, reply;
    try {
      const value = await dispatch(data);
      reply = [{id, ok: true, value, ...(preparation && {preparation})}, transfers(value)];
      refused = preparation !== undefined;
      preparation = undefined; // A refused reply carries no step's refusal and clears none: the next accepted one does.
    } catch (error) {
      reply = [{id, ok: false, refusal: refusal(error)}];
    }
    // A commit is applied or refused at once. Its reply is held while the module says it
    // waits, one reply at a time: `pump` makes the calls behind it. One refused as busy,
    // asked of as not light, stays at the head behind those calls and is `tried` once more.
    const busy = reply[0].refusal?.kind === 'Busy', owed = waits(data, ahead) && owes(busy ? 0 : data?.bytes?.byteLength);
    if ((tried = busy && owed && data !== tried && data)) waiting.unshift(data);
    else if (owed && !held) held = reply;
    else scope.postMessage(...reply);
    // The allowance is read again before the next request when this one met a refusal,
    // which may be the quota's, and after another reply but an accepted commit's once
    // the last read is `stale`, off the next request's path.
    if (!files || !(refused || (data?.op !== 'commit' && performance.now() - read >= stale))) return;
    // A read under way began before the refusal: the one waited for begins after it.
    if (refused) await reading;
    const fresh = reread();
    if (refused) await fresh;
  }
  // One read at a time, stamped when it completes: an estimate that takes a second is
  // then followed by a second of calls, where a stamp at its start asked for it again.
  const reread = () => reading ??= files.refresh().catch(() => {}).then(() => {
    reading = undefined;
    read = performance.now();
  });

  // INTERFACE.md describes maintenance debt and request ordering.
  // `retry` is 1 after a refused call and 2 once the retry has run.
  const waiting = [], turn = new MessageChannel();
  let serving = false, alone = false, settled = true, timer, retry = 0, ahead, held, tried;
  // A call of the worker's own that throws was cut short inside the module: the failure
  // then refuses every request but `close`, and the module is not entered again.
  const fail = error => { files.failed = {kind: 'HostFailure', reason: `the worker's own maintenance call did not return (${error}): close the store and open it again`}; };
  // Whether a commit of `bytes` request bytes waits for a call: with none, one not light.
  const owes = bytes => { try { return files && !files.failed && wasm.debt(handle, bytes) === 1; } catch (error) { fail(error); } };
  const arrivals = () => new Promise(resolve => {
    turn.port1.onmessage = resolve;
    turn.port2.postMessage(0);
  });
  // One call of the worker's own, where the debt is owed and no request is ahead of it: the
  // module is asked of the commit that waits behind a held reply, as not light where it
  // was `tried`. No reply follows these calls, so the
  // allowance is read here, and the loop waits for the read: in place of a call when the
  // last read is `stale`, the call then asked for again as `fresh`, and after a call the
  // module refused, which may be the quota's. A call that is refused, or whose own pool step is, is
  // the last until a request or the retry, and no rest is armed; an accepted step ends an earlier refusal.
  function own(fresh) {
    try {
      const due = (held || tried) && waiting.length && waits(waiting[0], ahead) && waiting[0];
      const owed = wasm.debt(handle, due !== tried && due?.bytes?.byteLength);
      if (!(owed || alone) || (waiting.length && !(owed === 1 && due))) return false;
      if (!fresh && performance.now() - read >= stale) return reread();
      const refused = wasm.maintain(handle), more = fields()[0] !== 0n;
      if (!refused) served(preparation = undefined);
      if (refused || preparation) settled = !(alone = false), retry ||= 1;
      alone &&= more;
      return refused ? reread() : true;
    } catch (error) { fail(error); }
  }
  async function pump() {
    serving = true;
    while (true) {
      // A held reply is posted once it waits for no call more, or none can be made, and
      // before a `close`, which releases its handle, is served.
      if (held && !owes()) held = scope.postMessage(...held);
      let made = files && !files.failed && own();
      while (made?.then) made = (await made, own(true));
      if (made) {
        if (!waiting.length) await arrivals();
      } else if (waiting.length) {
        // A pool step refused in a call of the worker's own may be the quota's: the first
        // request behind it reserves against the allowance read after it.
        if (preparation && retry && files) await reread();
        // A request served behind a refused call arms the rest again.
        settled = !!(retry = 0);
        const data = waiting.shift(), had = files;
        if (held && (data?.op === 'close' || !owes())) held = scope.postMessage(...held);
        await answer(data);
        ahead = data?.op === 'open' && !had && waiting[0];
      } else if (!held) break;
    }
    serving = false;
    // Behind a refused call no rest is armed but one retry, `again` ms later: the allowance
    // is read and one call made, and nothing more is armed where that is refused too.
    if (files && !files.failed && (!settled || retry === 1)) timer = setTimeout(() => {
      if (retry) [retry, read] = [2, -Infinity];
      alone = settled = true;
      pump();
    }, settled ? again : rest);
  }
  scope.onmessage = ({data}) => {
    clearTimeout(timer);
    alone = settled = false;
    waiting.push(data);
    if (!serving) pump();
  };
}
