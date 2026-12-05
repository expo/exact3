const query = new URL(location.href).searchParams;

if (query.has('memory')) {
  navigator.storage.getDirectory = () => Promise.reject(new DOMException('test memory grant', 'UnknownError'));
}

if (query.has('cut')) {
  const handle = FileSystemSyncAccessHandle.prototype, saved = new WeakMap();
  const {read, write, truncate, flush, close} = handle;
  function remember(file) {
    if (saved.has(file)) return;
    const before = new Uint8Array(file.getSize());
    if (before.length && read.call(file, before, {at: 0}) !== before.length) throw Error('short durable image');
    saved.set(file, before);
  }
  handle.write = function (...args) {
    remember(this);
    return write.apply(this, args);
  };
  handle.truncate = function (...args) {
    remember(this);
    return truncate.apply(this, args);
  };
  handle.flush = function () {
    const went = flush.call(this);
    saved.delete(this);
    return went;
  };
  handle.close = function () {
    const before = saved.get(this);
    if (before) {
      truncate.call(this, before.length);
      if (before.length && write.call(this, before, {at: 0}) !== before.length) throw Error('short restore at crash');
      flush.call(this);
      self.postMessage({loose: 1});
    }
    return close.call(this);
  };
}

const serve = self.onmessage;
if (query.has('trap')) {
  const instantiate = WebAssembly.instantiateStreaming, post = MessagePort.prototype.postMessage;
  let gate, armed, trip = false;
  WebAssembly.instantiateStreaming = async (...args) => {
    const {instance, module} = await instantiate(...args), exports = {...instance.exports};
    const {collection_step, collection_push, collection_raw, debt} = exports;
    exports.collection_push = (handle, ticket) => {
      const result = collection_push(handle, ticket);
      if (armed) self.postMessage({queued: ticket});
      return result;
    };
    exports.collection_step = handle => {
      if (trip) {
        trip = false;
        throw Error('maintenance trap at the file boundary');
      }
      const step = collection_step(handle);
      if (!armed && (step === 1 || step === 4) && debt(collection_raw(handle), 0) === 1) {
        armed = true;
      }
      return step;
    };
    return {instance: {exports}, module};
  };
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (armed && !trip && !gate && message === null) {
      // The pump can refresh its files between arming and holding this turn.
      gate = () => post.call(this, message, transfer);
      self.postMessage({notice: 'armed'});
      return;
    }
    if (query.has('closed') && message?.refusal?.reason?.includes('maintenance trap')) {
      this.close();
      throw new DOMException('the source port was closed', 'InvalidStateError');
    }
    return post.call(this, message, transfer);
  };
  self.onmessage = event => {
    if (event.data.op === 'trip') {
      trip = true;
      gate();
    } else serve(event);
  };
}
if (query.has('quota') || query.has('settle')) {
  const instantiate = WebAssembly.instantiateStreaming, post = MessagePort.prototype.postMessage;
  const settle = query.has('settle');
  let allowance = settle ? 1_000_000n : 4_400_000n;
  let pressure = false, refuseMaintenance = false, stepping = false;
  let readBarrier = false, refreshed = false, gate, phase, rest = 0, refused = 0;
  if (settle) {
    const access = FileSystemSyncAccessHandle.prototype;
    for (const method of ['write', 'truncate', 'flush']) {
      const operate = access[method];
      access[method] = function (...args) {
        if (refuseMaintenance && stepping) throw new DOMException('no room for the maintenance step', 'QuotaExceededError');
        return operate.apply(this, args);
      };
    }
  }
  WebAssembly.instantiateStreaming = async (response, {host}) => {
    const real = host.allowance;
    host.allowance = () => {
      real();
      if (phase === 'barrier') {
        readBarrier = true;
        if (refreshed) return 16_000_000n;
      }
      return allowance;
    };
    const {instance, module} = await instantiate(response, {host}), exports = {...instance.exports};
    const {collection_step, collection_control, collection_raw, debt} = exports;
    exports.collection_control = (handle, op, grant) => {
      if (settle && op === 0 && ++rest === 1) self.postMessage({notice: 'first-settle'});
      return collection_control(handle, op, grant);
    };
    exports.collection_step = handle => {
      stepping = true;
      let step;
      try { step = collection_step(handle); }
      finally { stepping = false; }
      if (pressure && !phase && step === 1 && debt(collection_raw(handle), 0) === 1) {
        phase = 'blocked';
        self.postMessage({notice: 'pressure'});
      }
      if (phase === 'barrier' && readBarrier) {
        self.postMessage({barrierStep: step});
        readBarrier = false;
        refreshed = true;
      }
      if (settle && step === 5) self.postMessage({refused: ++refused});
      return step;
    };
    return {instance: {exports}, module};
  };
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (phase === 'blocked' && message === null) {
      gate = () => post.call(this, message, transfer);
      return;
    }
    return post.call(this, message, transfer);
  };
  self.onmessage = event => {
    const {op, id, limit} = event.data;
    if (op === 'capacity') {
      if (settle) refuseMaintenance = true;
      else { allowance = BigInt(limit); pressure = true; }
      self.postMessage({id, ok: true});
    } else if (op === 'retry-barrier') {
      phase = 'barrier';
      // No turn is held yet when the pump is refreshing its files after the step that
      // reported pressure; its next turn then passes unheld.
      gate?.();
    } else if (op === 'refusals') self.postMessage({id, ok: true, value: refused});
    else serve(event);
  };
}
if (query.has('uncertain')) {
  const write = FileSystemSyncAccessHandle.prototype.write;
  let armed = false;
  FileSystemSyncAccessHandle.prototype.write = function (...args) {
    if (armed) {
      armed = false;
      throw Error('the append did not establish its outcome');
    }
    return write.apply(this, args);
  };
  self.onmessage = event => {
    if (event.data.op === 'fail-append') {
      armed = true;
      self.postMessage({id: event.data.id, ok: true});
    } else serve(event);
  };
}
if (query.has('batch')) self.onmessage = event => {
  if (event.data.op === 'batch') {
    for (const data of event.data.messages) serve({data});
  } else serve(event);
};
const held = [];
if (query.has('delay')) {
  const post = MessagePort.prototype.postMessage;
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (message?.id === 2 && message.ok) {
      held.push({port: this, message, transfer});
      self.postMessage({notice: 'held'});
      return;
    }
    return post.call(this, message, transfer);
  };
  self.onmessage = event => {
    if (event.data.op === 'release-held') {
      for (const {port, message, transfer} of held.splice(0)) {
        post.call(port, message, transfer);
      }
      return;
    }
    serve(event);
  };
}

if (query.has('fail')) {
  const dispatch = self.onmessage;
  self.onmessage = event => {
    const op = event.data.op;
    if (op === (query.get('at') ?? 'space') || op === 'crash') throw Error('the test failed this worker');
    dispatch(event);
  };
}

if (query.has('order')) {
  const order = [], prototype = FileSystemFileHandle.prototype, take = prototype.createSyncAccessHandle;
  prototype.createSyncAccessHandle = function (...args) {
    const tag = `handle ${this.name}`;
    order.push(tag);
    return take.apply(this, args).then(
      file => (order.push(`${tag} settled`), file),
      error => { order.push(`${tag} refused`); throw error; },
    );
  };
  self.onmessage = event => {
    if (event.data.op === 'order') self.postMessage({id: event.data.id, ok: true, value: order});
    else serve(event);
  };
}

const viewSeed = query.get('view-seed');
if (viewSeed === 'omitWindowSize') {
  const post = MessagePort.prototype.postMessage;
  MessagePort.prototype.postMessage = function (message, transfer) {
    const bytes = message?.value;
    if (bytes instanceof Uint8Array && bytes[0] === 1 && bytes[1] === 7 && bytes[2] === 22) {
      return post.call(this, {id: message.id, ok: false,
        refusal: {kind: 'HostFailure', reason: 'ask for a smaller visible window'}});
    }
    return post.call(this, message, transfer);
  };
}

if (['offWindow', 'doubleCredit', 'oldAfterNew', 'nextPort'].includes(viewSeed)) {
  const post = MessagePort.prototype.postMessage;
  let last, seeded = false;
  function extra(port, bytes) {
    const value = bytes.slice();
    post.call(port, {ok: true, value}, [value.buffer]);
    seeded = true;
  }
  MessagePort.prototype.postMessage = function (message, transfer) {
    const bytes = message?.value;
    const previous = last;
    if (bytes instanceof Uint8Array && bytes[0] === 1 && bytes[1] === 8) {
      const layout = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      last = {port: this, bytes: bytes.slice(), grant: layout.getBigUint64(2), generation: layout.getBigUint64(18)};
    }
    const appliedOffWindow = bytes instanceof Uint8Array &&
      bytes[0] === 1 && bytes[1] === 10 && bytes[2] === 0 &&
      new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(3) === 2n;
    const result = post.call(this, message, transfer);
    if (!seeded && last) {
      if (viewSeed === 'offWindow' && appliedOffWindow) extra(last.port, last.bytes);
      if (viewSeed === 'doubleCredit' && previous !== last && message.id === undefined) extra(this, last.bytes);
      if (viewSeed === 'oldAfterNew' && previous && last.generation >= 6n &&
          previous.generation < last.generation) extra(this, previous.bytes);
      if (viewSeed === 'nextPort' && previous && previous.grant !== last.grant) extra(this, previous.bytes);
    }
    return result;
  };
}

if (query.has('view-queue')) {
  const instantiate = WebAssembly.instantiateStreaming, post = MessagePort.prototype.postMessage;
  let armed = false, holdTurn = false, resumeTicket, gate, request, pointer, heavy, delayed;
  WebAssembly.instantiateStreaming = async (...args) => {
    const {instance, module} = await instantiate(...args), exports = {...instance.exports};
    const {collection_input, memory, collection_push, collection_step, collection_ticket} = exports;
    exports.collection_input = (...fields) => {
      request = fields;
      return pointer = collection_input(...fields);
    };
    exports.collection_push = (handle, ticket) => {
      const [, op, , , length] = request;
      if (gate) self.postMessage({queued: op});
      if (gate && op === 2) heavy = ticket;
      if (gate && op === 7 && viewSeed === 'demandBehindApply') {
        const bytes = new Uint8Array(memory.buffer, pointer >>> 0, length).slice();
        delayed = {ticket, request, bytes};
        return 0;
      }
      const result = collection_push(handle, ticket);
      if (!result && armed && op === 0) {
        armed = false;
        resumeTicket = ticket;
      }
      return result;
    };
    exports.collection_step = handle => {
      const step = collection_step(handle);
      if (step === 2 && resumeTicket === collection_ticket(handle)) {
        resumeTicket = undefined;
        holdTurn = true;
      }
      if (delayed && (step === 2 || step === 4) && collection_ticket(handle) === heavy) {
        const {ticket, request, bytes} = delayed;
        delayed = undefined;
        const pointer = collection_input(...request);
        new Uint8Array(memory.buffer, pointer >>> 0, bytes.length).set(bytes);
        if (collection_push(handle, ticket) !== 0) throw Error('could not enqueue the delayed view demand');
      }
      return step;
    };
    return {instance: {exports}, module};
  };
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (holdTurn && message === null) {
      holdTurn = false;
      gate = () => {
        gate = undefined;
        post.call(this, message, transfer);
      };
      self.postMessage({notice: 'view turn held'});
      return;
    }
    return post.call(this, message, transfer);
  };
  self.onmessage = event => {
    const {id, op} = event.data;
    if (op === 'hold-view-turn') {
      armed = true;
      self.postMessage({id, ok: true});
    } else if (op === 'release-view-turn') gate();
    else serve(event);
  };
}

if (query.has('reclaim')) {
  const instantiate = WebAssembly.instantiateStreaming, post = MessagePort.prototype.postMessage;
  let marked = false;
  WebAssembly.instantiateStreaming = async (...args) => {
    const {instance, module} = await instantiate(...args), exports = {...instance.exports};
    const {collection_step} = exports;
    exports.collection_step = handle => {
      const step = collection_step(handle);
      if (marked && step === 0) {
        marked = false;
        self.postMessage({notice: 'mark reached idle'});
      }
      return step;
    };
    return {instance: {exports}, module};
  };
  MessagePort.prototype.postMessage = function (message, transfer) {
    const reply = message?.value;
    if (reply instanceof Uint8Array && reply[1] === 10 && reply[2] === 0 &&
        new DataView(reply.buffer, reply.byteOffset, reply.byteLength).getBigUint64(3) === 2n) marked = true;
    return post.call(this, message, transfer);
  };
}

export function installSlabFixture(snapshot) {
  const slabSeed = query.get('slab');
  const idOnly = ['idOnly', 'idOnlyCopy', 'initialCodecNonce'].includes(slabSeed);
  let receiptBorrowed;
  let growingKey;
  if (slabSeed.startsWith('growingLookup')) {
    const shared = new WebAssembly.Memory({initial: 1, maximum: 1, shared: true}).buffer;
    const handler = Object.getOwnPropertyDescriptor(MessagePort.prototype, 'onmessage');
    Object.defineProperty(MessagePort.prototype, 'onmessage', {...handler, set(receive) {
      handler.set.call(this, function (event) {
        const {data} = event;
        if (data?.op === 'lookup') {
          const {key} = data;
          growingKey = new Uint8Array(new shared.constructor(key.length, {maxByteLength: key.length + 1}));
          growingKey.set(key);
          data.key = growingKey;
        }
        return receive.call(this, event);
      });
    }});
  }
  let refuseClose = false, cancelFull = false;
  if (slabSeed !== null && slabSeed !== 'credit') {
    const instantiate = WebAssembly.instantiateStreaming;
    WebAssembly.instantiateStreaming = async (...args) => {
      const {instance, module} = await instantiate(...args), exports = {...instance.exports};
      const {collection_input, collection_result, collection_raw, details, input, memory} = exports;
      if (idOnly) {
        exports.collection_result = handle => {
          const status = collection_result(handle);
          if (status) return status;
          const [ptr, length] = new BigUint64Array(memory.buffer, details(collection_raw(handle)) >>> 0, 2);
          globalThis.checkSlabReceipt = receipt => {
            receiptBorrowed = receipt?.buffer === memory.buffer &&
              receipt.byteOffset === Number(ptr) && receipt.byteLength === Number(length);
          };
          return status;
        };
        return {instance: {exports}, module};
      }
      let copy, truncated = false;
      const copies = [];
      exports.collection_result = handle => {
        const status = collection_result(handle);
        if (growingKey) {
          if (copy) Uint8Array.prototype.set = copy;
          self.postMessage({lookupCopies: copies});
          growingKey = undefined;
        }
        if (status) return status;
        const fields = new BigUint64Array(memory.buffer, details(collection_raw(handle)) >>> 0, 3);
        const [address, length] = fields;
        if (!address) return status;
        const bytes = new Uint8Array(memory.buffer, Number(address), Number(length));
        if (bytes[1] !== 8) return status;
        if (slabSeed === 'shortWasmOpen' && !truncated) {
          truncated = true;
          // Remove the lease tail before the result used by the worker is read.
          bytes[17] = 0;
          const damaged = collection_result(handle);
          fields[1] = 17n;
          return damaged;
        }
        const wire = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        if (slabSeed.startsWith('overrunWasmOpen') && !truncated && fields[2] === 1n) {
          truncated = true;
          // Wasm confirmed lease 1; its receipt now ends past linear memory.
          fields[1] = BigInt(memory.buffer.byteLength);
        }
        if (slabSeed === 'zeroWasmLease' && !truncated && fields[2] === 1n) {
          truncated = true;
          fields[2] = 0n;
        }
        if (slabSeed === 'packedWrongLease' && !truncated) {
          truncated = true;
          wire.setBigUint64(10, 2n);
        }
        if (slabSeed === 'zeroWasmPushLease' && wire.getBigUint64(26) === 1n &&
            wire.getBigUint64(34) === 2n && wire.getBigUint64(10) === 1n) {
          wire.setBigUint64(10, 0n);
        }
        // The reference schema stores an opaque body. Expose its fixture suffix as two slots.
        snapshot(bytes, undefined, undefined, (at, start, end) => {
          const opaque = start + 26;
          if (wire.getUint32(start + 12) !== 2 || wire.getUint32(opaque) !== end - opaque - 4 || end - opaque < 14) {
            throw Error('slab fixture needs an opaque body with a scalar and Unit suffix');
          }
          wire.setUint32(start + 12, 4);
          wire.setUint32(opaque, end - opaque - 14);
        });
        return status;
      };
      exports.collection_input = (raw, op, ...fields) => {
        if (refuseClose && op === 9) {
          refuseClose = false;
          return 0;
        }
        // The queue is full once, when the worker first cancels the overrun open's lease.
        if (slabSeed.startsWith('overrunWasmOpenFull') && op === 11 && !cancelFull) {
          cancelFull = true;
          return 0;
        }
        const canonical = slabSeed === 'canonicalInvocation' && (op === 7 || op === 12);
        const header = canonical ? input(raw, fields[2] + 9) : 0;
        const ptr = collection_input(raw, op, ...fields);
        if (canonical && (op !== 7 || !header || ptr - header !== 1)) {
          throw Error('canonical open must reserve only its operation byte before demand');
        }
        if (op === 1 && growingKey) {
          growingKey.buffer.grow(growingKey.length + 1);
          const length = fields[2];
          copy = Uint8Array.prototype.set;
          Uint8Array.prototype.set = function (source, offset) {
            if (this.buffer === memory.buffer && this.byteOffset === (ptr >>> 0)) {
              copies.push([length, source.length, this.length]);
            }
            return copy.call(this, source, offset);
          };
        }
        return ptr;
      };
      return {instance: {exports}, module};
    };
  }
  if (slabSeed !== null) {
    const post = MessagePort.prototype.postMessage;
    let seeded = false;
    MessagePort.prototype.postMessage = function (message, transfer) {
      if (slabSeed === 'explicitFull' && !seeded && message?.value?.[1] === 8) {
        seeded = true;
        refuseClose = true;
      }
      const slab = message?.slab;
      if (!(slab instanceof ArrayBuffer)) return post.call(this, message, transfer);
      const {buffer: metadata} = message.value;
      const header = new DataView(slab, 16), rows = header.getUint32(24, true);
      const slabBytes = slab.byteLength, metadataBytes = metadata.byteLength;
      let used = transfer;
      if (slabSeed === 'copied' || slabSeed === 'metadataCopied') {
        const copied = slabSeed === 'copied' ? slab : metadata;
        used = transfer.filter(buffer => buffer !== copied);
      }
      if ((slabSeed === 'corrupt' && !seeded) ||
          (['live', 'full'].includes(slabSeed) && message.id === undefined)) {
        header.setBigUint64(8, 0n, true);
        refuseClose = slabSeed === 'full';
      }
      if (slabSeed === 'extra' && !seeded) {
        seeded = true;
        const stride = header.getUint32(28, true), directoryEntry = 24;
        const rowsStart = header.getUint32(40, true), poolStart = header.getUint32(44, true);
        const bigger = new Uint8Array(slabBytes + directoryEntry + stride);
        const layout = new DataView(bigger.buffer, 16), original = new Uint8Array(slab);
        bigger.set(original.subarray(0, 16 + rowsStart));
        bigger.set(original.subarray(16 + rowsStart, 16 + poolStart), 16 + rowsStart + directoryEntry);
        bigger.set(original.subarray(16 + poolStart), 16 + poolStart + directoryEntry + stride);
        layout.setUint32(24, rows + 1, true);
        layout.setUint32(40, rowsStart + directoryEntry, true);
        layout.setUint32(44, poolStart + directoryEntry + stride, true);
        layout.setBigUint64(56, BigInt(bigger.length - 16), true);
        return post.call(this, {...message, slab: bigger.buffer}, [message.value.buffer, bigger.buffer]);
      }
      const work = globalThis.viewportCodecWork;
      const result = post.call(this, message, used);
      self.postMessage({slabReceipt: {rows, slabBytes, metadataBytes, work, receiptBorrowed,
        slabRemaining: slab.byteLength, metadataRemaining: metadata.byteLength, isolated: self.crossOriginIsolated}});
      if (work) Object.assign(work, {captured: 0, validated: 0, written: 0});
      seeded = true;
      return result;
    };
  }
}
