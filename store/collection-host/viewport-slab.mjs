const retry = new URL(import.meta.url).searchParams.get('r');
const [{snapshot, wireView}, {compileSlabLayout, decodeSlabUtf8, encodeSlabObjects, TypedSlabView}] =
  await Promise.all([
    import(retry ? `./view-frame.mjs?r=${retry}` : './view-frame.mjs'),
    import(retry ? `../../host/web-js/typed-slab.js?r=${retry}` : '../../host/web-js/typed-slab.js'),
  ]);

const bindingBytes = 16;
class IntegerRange extends RangeError {}
const isU32 = n => (Number(n) >>> 0) === n;
function bindingError() {
  throw TypeError('TypedSlab binding differs');
}

function viewportSlab({collection, shape, version, fields}) {
  const slots = new Map(), descriptor = [];
  if (![collection, shape, version].every(isU32)) throw TypeError('expected u32 viewport IDs');
  for (const {slot, name, type} of fields) {
    if (!isU32(slot) || slots.has(slot)) throw TypeError('use distinct u32 viewport slots');
    const nullable = Array.isArray(type);
    const scalar = nullable ? type[1] : type;
    slots.set(slot, {name, nullable, scalar});
    descriptor.push([name, type]);
  }
  const schema = compileSlabLayout(descriptor);

  function matches(data, start) {
    return data.getUint32(start) === shape && data.getUint32(start + 4) === version;
  }

  function row(data, start, end) {
    if (!matches(data, start)) return;
    let at = start + 12;
    const take = length => {
      at += length;
      if (at > end) throw TypeError('truncated viewport row');
      return at - length;
    };
    const count = data.getUint32(take(4)), result = Object.create(null);
    let matched = 0;
    for (let slot = 0; slot < count; slot++) {
      const field = slots.get(slot);
      const tag = data.getUint8(take(1));
      const span = tag === 0 ? 0 : tag <= 3 ? 8 : tag === 4 ? 1 :
        tag <= 6 ? data.getUint32(take(4)) : -1;
      if (span < 0) throw TypeError('invalid row tag');
      const value = take(span);
      if (!field) continue;
      const {name, nullable, scalar} = field;
      let projected;
      if (tag === 0 && (nullable || scalar === 'u')) projected = null;
      else if (tag === 3 && scalar === 'n') projected = data.getFloat64(value);
      else if (tag === 4 && scalar === 'b') {
        const flag = data.getUint8(value);
        if (flag > 1) throw TypeError('invalid boolean');
        projected = flag === 1;
      } else if (tag === 5 && scalar === 's') {
        projected = decodeSlabUtf8(new Uint8Array(data.buffer, data.byteOffset + value, span));
      } else if ((tag === 1 || tag === 2) && (scalar === 'i64' || scalar === 'u32')) {
        const number = Number(tag === 1 ? data.getBigUint64(value) : data.getBigInt64(value));
        const signed = scalar === 'i64';
        if (!(signed ? Number.isSafeInteger(number) : isU32(number))) {
          throw new IntegerRange(`viewport field ${name} exceeds ${signed ? 'safe integer' : 'u32'} range`);
        }
        projected = number;
      } else continue;
      result[name] = projected;
      matched++;
    }
    if (at !== end) throw TypeError('trailing row bytes');
    if (matched === slots.size) return result;
  }

  return {
    pack(bytes) {
      if (bytes?.[0] !== 1 || bytes[1] !== 8) return;
      const data = wireView(bytes);
      if (data.getUint32(50) !== collection) return;
      const bodies = [], values = [];
      let removed = 0, supported = true;
      function packRow(at, start, end) {
        const value = row(data, start, end);
        if (!value) { supported = false; return; }
        bodies.push({start, end});
        values.push(value);
        removed += end - start - 12;
      }
      snapshot(bytes, undefined, undefined, packRow);
      if (!supported || !values.length) return;
      const slab = encodeSlabObjects(values, schema, undefined, bindingBytes, undefined, {
        slabId: data.getBigUint64(34),
        utf16Offsets: true,
      });
      new Uint8Array(slab, 0, bindingBytes).set(bytes.subarray(2, 18));
      const metadata = new Uint8Array(bytes.length - removed);
      let before = 0, written = 0;
      for (const {start, end} of bodies) {
        // Keep the shape and version followed by a zero-length body.
        const prefix = bytes.subarray(before, start + 8);
        metadata.set(prefix, written);
        written += prefix.length + 4;
        before = end;
      }
      metadata.set(bytes.subarray(before), written);
      return {value: metadata, slab};
    },
    read({slab, projectionRefusal}, bytes, record, prior) {
      if (projectionRefusal !== undefined) {
        const {kind, reason} = projectionRefusal;
        throw kind === 'range' ? new RangeError(reason) : new TypeError(reason);
      }
      const header = wireView(bytes);
      let view;
      if (slab !== undefined) {
        if (header.getUint32(50) !== collection) bindingError();
        view = new TypedSlabView(slab, schema, bindingBytes);
        if (view.slabId !== record.next) throw TypeError('TypedSlab revision differs');
        view._readPool();
      }
      let index = 0;
      const run = snapshot(bytes, record, prior, (row, start, end) => {
        if (end - start !== 12) {
          if (view) throw TypeError('canonical body in TypedSlab receipt');
          return;
        }
        if (!view) throw TypeError('row is missing TypedSlab');
        if (!matches(header, start)) throw TypeError('TypedSlab row shape differs');
        row.value = view.rowObject(index++);
        return true;
      });
      if (view && view.length !== index) throw TypeError('slab row count differs');
      return run;
    },
  };
}

export function projectViewport(source, projection, receive, clear) {
  const codec = viewportSlab(projection);
  let channel;
  function call(op, fields) {
    if (typeof fields.lease === 'function') return fields.lease();
    if (op !== 'open') return channel.call(op, fields);
    channel ??= source.view(receive, clear, {projection});
    return channel.call(op, fields).then(reply => {
      if (reply.ended) channel = undefined;
      return reply;
    });
  }
  let lastLease = 0n;
  function recover(open) {
    return async () => {
      const reply = await channel.call('close', {open, lease: 0n});
      if (reply.ok && reply.lease) lastLease = reply.lease;
      return reply;
    };
  }
  function read(accept, reply, active, mode, invalid) {
    const {slab, value} = reply;
    let bound;
    if (slab instanceof ArrayBuffer && slab.byteLength >= bindingBytes) {
      const prefix = new DataView(slab);
      if (prefix.getBigUint64(0) === channel.key) bound = prefix.getBigUint64(8);
    }
    if (!mode && bound && bound < active &&
        (!(value instanceof Uint8Array) || value.length < 18 || wireView(value).getBigUint64(10))) return null;
    const opening = !active && mode;
    try {
      if (bound > active) bindingError();
      return accept(id => {
        if (opening && id <= lastLease) throw TypeError('invalid receipt from a retired lease');
        if ((opening && reply.lease !== id) || (slab !== undefined && bound !== id)) bindingError();
        if (mode === 'close') lastLease = id;
      }, (...args) => {
        const run = codec.read(reply, ...args);
        if (opening) lastLease = run.lease;
        return run;
      }, bound);
    } catch (error) {
      if (opening) invalid(recover(reply.id));
      throw error;
    }
  }
  return {
    get key() { return channel.key; },
    call, read,
  };
}

export function bindViewport(bound, projection, receive) {
  const port = bound.view;
  const codec = viewportSlab(projection);
  const opens = new Map();
  let opened;
  bound.view = {
    project(bytes, {op, id, open}, lease, preparation) {
      if (op === 'open') {
        if (lease || bytes?.[1] !== 7) {
          opened = id;
          opens.set(id, lease);
        } else opens.delete(id);
      } else if (op === 'close') {
        const closed = open ?? opened;
        opens.delete(closed);
        if (closed === opened) opened = undefined;
      }
      let frame;
      try { frame = codec.pack(bytes); }
      catch (error) {
        const kind = error instanceof IntegerRange ? 'range' : 'invalid';
        frame = {value: bytes.slice(0, 50), projectionRefusal: {kind, reason: error.message}};
      }
      return {ok: true, ...(frame ?? {value: bytes?.slice() ?? null}),
        ...(op === 'open' && opens.has(id) && {lease: opens.get(id)}),
        ...(open !== undefined && lease && {lease}), ...(preparation && {preparation})};
    },
    close() { port.close(); },
    postMessage(reply, transfer) {
      if (!reply.ok) opens.delete(reply.id);
      port.postMessage(reply, transfer);
    },
  };
  port.onmessage = event => {
    const {data} = event;
    if (data?.op === 'open') opens.set(data.id, 0n);
    if (data?.op === 'close' && data.lease === 0n && data.open !== undefined && !opens.has(data.open)) {
      return port.postMessage({id: data.id, ok: true, value: null});
    }
    receive(event);
  };
}
