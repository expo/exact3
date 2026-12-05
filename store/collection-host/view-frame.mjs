export const wireView = bytes => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
function malformed(field) {
  throw TypeError(`invalid receipt ${field}`);
}

export function snapshot(bytes, record, prior, body) {
  const layout = wireView(bytes);
  let cursor = 54;
  function take(size) {
    cursor += size;
    if (cursor > bytes.length) malformed('length');
    return cursor - size;
  }
  const byte = () => bytes[take(1)];
  const count = () => layout.getUint32(take(4));
  function key() {
    for (let n = count(); n--;) {
      const tag = byte();
      if (tag > 6) malformed('key value');
      if (tag) take(tag > 4 ? count() : tag === 4 ? 1 : 8);
    }
  }
  function position() {
    key();
    key();
  }
  const copy = start => record && bytes.slice(start, cursor);
  function edge() {
    const start = cursor, state = byte(), cut = byte();
    if (state > 4 || cut > 3) malformed('edge');
    if (cut === 1 || cut === 2) position();
    return copy(start);
  }
  key();
  const start = cursor, tag = byte();
  if (tag > 1) malformed('anchor');
  if (tag) {
    take(4);
    key();
    position();
  }
  const anchor = copy(start), low = edge(), high = edge();
  const changes = byte(), size = count();
  if (changes > 1 || (record && changes && !prior)) malformed('base run');
  const rows = record && (changes ? prior.rows.slice() : []);
  for (let i = 0; i < size; i++) {
    const kind = changes && byte();
    if (kind > 3) malformed('edit');
    const index = changes ? count() : i, dest = kind === 2 ? count() : index;
    const start = take(4);
    key();
    const length = cursor - start, old = kind && rows?.[index];
    if (rows && kind && (old?.identity.length !== length ||
        old.identity.some((value, i) => bytes[start + i] !== value))) malformed('edit identity');
    if (kind === 1) {
      rows?.splice(index, 1);
      continue;
    }
    position();
    const at = copy(start);
    const entry = at && {...(kind === 2 && old), at, identity: at.subarray(0, length)};
    if (kind === 0 || kind === 3) {
      const start = take(8);
      take(count());
      if (!body && cursor - start === 12) malformed('row body');
      if (!body?.(entry, start, cursor) && entry) entry.body = copy(start);
    }
    if (!rows) continue;
    if (kind === 2) rows.splice(index, 1);
    if (dest > rows.length) malformed('edit destination');
    rows.splice(dest, kind === 3 ? 1 : 0, entry);
  }
  if (cursor !== bytes.length) throw TypeError('trailing collection receipt bytes');
  if (rows) return {...record, anchor, low, high, rows, receipt: bytes};
}

const bare = ({slab, projectionRefusal, lease}) =>
  slab === undefined && lease === undefined && projectionRefusal === undefined;
const oversize = reply => bare(reply) && isBytes(reply.value) && reply.value.length === 27 &&
  reply.value[0] === 1 && reply.value[1] === 7 && reply.value[2] === 22;
const scalars = ['n', 'b', 's', 'i64', 'u32'];
const typedArray = Object.getOwnPropertyDescriptors(Object.getPrototypeOf(Uint8Array.prototype));
const type = typedArray[Symbol.toStringTag].get, buffer = typedArray.buffer.get;
const byteLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get;
const isBytes = bytes => type.call(bytes) === 'Uint8Array';

function demandBytes(demand, deferred) {
  if (!isBytes(demand)) throw TypeError('expected Uint8Array');
  if (!deferred) {
    try {
      byteLength.call(buffer.call(demand));
      return demand;
    } catch {}
  }
  return new Uint8Array(demand);
}

function refused({refusal}, fix) {
  throw Object.assign(Error(fix ?? refusal?.reason ?? 'regain the view grant'), refusal, fix && {reason: fix});
}

export function viewFrame(source, projection) {
  let latest, flight, presented, opening, closing, lease, base = 0n, retry = 0;
  function receive(reply, mode, requested) {
    const bytes = reply.value, active = latest?.lease;
    if (!reply.ok && !mode && active) invalid(active);
    if (!reply.ok) refused(reply);
    if (oversize(reply)) {
      const layout = wireView(bytes);
      throw Object.assign(RangeError(`use a smaller window (${layout.getUint32(19)} before, ${layout.getUint32(23)} after)`), {record: bytes});
    }
    if (!active && !mode) return null;
    function accept(capture, read = snapshot, slabLease) {
      if (bytes === null && mode && active && bare(reply)) return null;
      if (!isBytes(bytes)) malformed('envelope');
      if (bytes.length < 18) malformed('length');
      const layout = wireView(bytes), grant = channel.key;
      if (layout.getUint16(0) !== 0x0108) malformed('header');
      const u64 = offset => layout.getBigUint64(offset);
      const currentGrant = u64(2) === grant, lease = u64(10);
      if (!currentGrant || (active && lease !== active))
        return mode || slabLease === active || (currentGrant && (!lease || lease > active)) ? malformed('binding') : null;
      capture?.(lease);
      if (!(channel.read || bare(reply))) malformed('envelope');
      if (mode === 'close') return lease;
      if (bytes.length < 50) malformed('length');
      const generation = u64(18), next = u64(34), head = u64(42);
      if (generation < latest?.generation || next <= (latest?.next ?? 0n))
        return mode && requested === latest?.next ? malformed('stale revision') : null;
      if (u64(26) !== base) malformed('base differs');
      if (head < latest?.head) malformed('head moved backward');
      const record = {grant, lease, generation, base, next, head};
      flight = read(bytes, record, presented);
      latest = record;
      return bytes;
    }
    let owned = active;
    try {
      return channel.read ? channel.read(accept, reply, active, mode, invalid) :
        accept(id => { if (mode === 'open' && id) owned = id; });
    } catch (error) {
      if (owned) invalid(owned);
      throw error;
    }
  }
  const declared = projection?.fields;
  const snapshotType = type => Array.isArray(type) ? type.length === 2 && [type[0], type[1]] : type;
  const fields = declared?.length <= 64 && declared.map(({slot, name, type}) => ({slot, name, type: snapshotType(type)}));
  const flat = fields && fields.every(({type}) => type === 'u' || scalars.includes(type) ||
    (Array.isArray(type) && type[0] === '?' && scalars.includes(type[1])));
  if (flat) projection = structuredClone({collection: projection.collection, shape: projection.shape, version: projection.version, fields});
  let channel = flat ? undefined : source.view(receive, clear);
  function clear(retiring, keepOpening) {
    if (!keepOpening) opening = undefined;
    lease = retiring;
    latest = flight = presented = undefined;
    base = 0n;
    if (keepOpening) retire().catch(() => {});
  }
  const invalid = owned => clear(owned, true);
  function retire(pending) {
    return closing ??= (async () => {
      try {
        const reply = pending && await pending;
        if (reply) lease = receive(reply, 'close') || lease;
      } finally {
        if (lease) {
          const reply = await channel.call('close', {lease});
          if (!reply.ok) refused(reply, reply.refusal?.kind === 'Full' ? 'retry close' : undefined);
          lease = undefined;
        }
      }
      return null;
    })().finally(() => { closing = undefined; });
  }
  return {
    async open(demand) {
      if (opening || latest) throw Error('close the lease');
      demand = demandBytes(demand, closing || lease || !channel);
      const pending = opening = (async () => {
        if (closing || lease) {
          await closing?.catch(() => {});
          if (opening === pending && lease) await retire();
          if (opening !== pending) return;
        }
        channel ??= (await import(retry ? `./projected-view.mjs?r=${retry}` : './projected-view.mjs')).selectView(source, projection, receive, clear);
        return channel.call('open', {demand});
      })();
      try {
        const reply = await pending;
        return opening === pending ? receive(reply, 'open') : null;
      } catch (error) {
        if (!channel) retry++;
        throw error;
      } finally {
        if (opening === pending) opening = undefined;
      }
    },
    async moveTo(demand) {
      if (!latest) throw Error('open the view');
      const {lease, next} = latest;
      const reply = await channel.call('move_to', {lease, demand: demandBytes(demand)});
      return lease === latest?.lease ? receive(reply, 'move', next) : null;
    },
    current() { return flight ?? presented; },
    async returnCredit(presentedBase = flight?.next) {
      if (!flight) return null;
      if (typeof presentedBase !== 'bigint' || presentedBase >> 64n) throw TypeError('expected a u64');
      const {lease} = latest, offered = flight;
      const previous = [base, presented, offered];
      presented = presentedBase === offered.next ? offered : presentedBase === base ? presented : undefined;
      base = presentedBase;
      flight = undefined;
      const reply = await channel.call('return_credit', {lease, base});
      if (lease !== latest?.lease) return null;
      const superseded = latest.next !== offered.next;
      if (!superseded && (!reply.ok || oversize(reply))) [base, presented, flight] = previous;
      const bytes = receive(reply, 'credit', offered.next);
      if (bytes === null && !superseded && presentedBase !== offered.next) [base, presented, flight] = previous;
      return bytes;
    },
    close() {
      const pending = opening;
      clear(latest?.lease ?? lease);
      if (pending || lease) return retire(pending);
      return closing ?? Promise.resolve(null);
    },
  };
}
