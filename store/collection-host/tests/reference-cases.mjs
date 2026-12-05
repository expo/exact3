import {ask, bytes as batchBytes, check, event, value, wait} from './source-cases.mjs';
import {owner} from '/owner.mjs';

function channel(worker, key, op, receive, ended) {
  const {port1, port2} = new MessageChannel(), pending = new Map();
  let id = 0, closed = false;
  function end() {
    closed = true;
    port1.close();
    for (const resolve of pending.values()) resolve({unknown: true});
    pending.clear();
    ended?.();
  }
  port1.onmessage = ({data}) => {
    if (data.ended) return end();
    if (data.id === undefined) return receive(data);
    pending.get(data.id)?.(data);
    pending.delete(data.id);
  };
  worker.postMessage({op, key, port: port2}, [port2]);
  return {
    key,
    end,
    call(op, fields) {
      if (closed) return Promise.resolve({unknown: true});
      const ticket = ++id;
      return new Promise(resolve => {
        pending.set(ticket, resolve);
        port1.postMessage({id: ticket, op, ...fields});
      });
    },
  };
}

function source(worker, key) {
  const port = channel(worker, key, 'grant');
  return {
    call: (op, fields) => port.call(op, fields).then(value),
    end() {
      worker.postMessage({op: 'grant-end', key});
      port.end();
    },
    view: (receive, ended) => channel(worker, key, 'view-grant', receive, ended),
  };
}

function same(actual, expected, label) {
  if (actual === null || expected === null) {
    check(actual === expected, `${label}: one answer was empty`);
    return;
  }
  check(actual.length === expected.length, `${label}: byte counts differ (${actual.length}, ${expected.length})`);
  const offset = actual.findIndex((byte, index) => byte !== expected[index]);
  check(offset < 0, `${label}: byte ${offset} differs (${actual[offset]}, ${expected[offset]})`);
}

function viewBytes(current) {
  const fixed = new Uint8Array(12), layout = new DataView(fixed.buffer);
  layout.setBigUint64(0, current.head);
  layout.setUint32(8, current.rows.length);
  const chunks = [fixed.subarray(0, 8), current.anchor, current.low, current.high, fixed.subarray(8),
    ...current.rows.flatMap(row => [row.at, row.body])];
  const bytes = new Uint8Array(chunks.reduce((length, each) => length + each.length, 0));
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  return bytes;
}

async function presenter(prefix, source) {
  const {viewFrame} = await import(`${prefix}/collection-host/view-frame.mjs`);
  const arrivals = [];
  let requested, sent = 0, wrongGrant = false;
  let generation = 0n, superseded = false;
  let failed;
  const work = {calls: 0, replies: 0, pushes: 0};
  const frame = viewFrame({
    view(receive, ended) {
      function deliver(reply) {
        try { receive(reply); } catch (error) { failed = error; }
      }
      const view = source.view(reply => {
        const bytes = value(reply);
        if (bytes[1] !== 8) return deliver(reply);
        work.pushes++;
        const layout = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        if (layout.getBigUint64(2) !== view.key) {
          wrongGrant = true;
        } else if (layout.getBigUint64(18) < generation) {
          superseded = true;
        } else {
          generation = layout.getBigUint64(18);
          arrivals.push(bytes);
        }
        deliver(reply);
      }, ended);
      return {...view, async call(...args) {
        sent++;
        const reply = await view.call(...args);
        work.replies++;
        const bytes = reply.value;
        if (bytes instanceof Uint8Array && bytes[1] === 8) {
          generation = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(18);
        }
        return reply;
      }};
    },
  });
  async function run(op, bytes) {
    const demand = bytes;
    switch (op) {
      case 'view-open':
        requested = demand;
        return frame.open(demand);
      case 'view-move':
        requested = demand;
        return frame.moveTo(demand);
      case 'view-refusal':
        try { await frame.moveTo(demand); }
        catch (error) {
          if (error.record instanceof Uint8Array && /\d+ before, \d+ after/.test(error.message)) return error.record;
        }
        throw Error('view size refusal lost its smaller demand');
      case 'view-credit': return frame.returnCredit(new DataView(bytes.buffer).getBigUint64(0));
      case 'view-close': return frame.close();
      case 'view-current': return viewBytes(frame.current());
      case 'view-arrival':
        check(await frame.moveTo(requested) === null, 'an arrival needed another demand to publish');
        if (failed) throw failed;
        check(arrivals.length, 'a source change posted no view receipt');
        return arrivals.shift();
      case 'view-quiet': {
        const before = sent;
        await frame.returnCredit(frame.current().next);
        check(sent === before, 'quiet frame sent a credit message');
        return null;
      }
      case 'view-fence':
        await frame.moveTo(demand);
        check(!arrivals.length, 'off-window arrival posted a receipt');
        return null;
      case 'view-newest':
        await frame.moveTo(demand);
        check(!superseded && !arrivals.length, 'superseded receipt reached the frame after a newer demand');
        return null;
      case 'view-isolated':
        await frame.moveTo(demand);
        check(!wrongGrant, 'a receipt reached the next grant port');
        return null;
    }
    throw Error(`unknown reference operation ${op}`);
  }
  return {work, async step(op, bytes) {
    const before = sent, replies = work.replies;
    const result = await run(op, bytes);
    const calls = Number(!['view-current', 'view-quiet'].includes(op));
    check(sent - before === calls && work.replies - replies === calls, `${op} exceeded one round trip`);
    work.calls += calls;
    if (op === 'view-credit') check(!arrivals.length, 'one credit posted two receipts');
    return result;
  }};
}

export async function referenceSchedules(prefix, name, seed, selected) {
  const response = await fetch('/tests/collection-schedules.json');
  check(response.ok, 'native schedules were not served');
  const schedules = await response.json();
  let steps = 0, accepted = 0;
  const counts = {};
  for (const [schedule, floor, actions] of schedules) {
    if (selected && schedule !== selected) continue;
    const script = seed ? `/tests/collection-fixture?seed=${seed}&view-seed=${seed}` : '/worker.mjs';
    const worker = new Worker(prefix + script, {type: 'module'});
    let port, view, key = 17n, applied = 0, operation;
    try {
      check(value(await ask(worker, 'open', {name: `${name}-${schedule}`, epoch: 1n})).storage === 'opfs',
        'the reference schedule did not open OPFS');
      port = source(worker, key);
      const failed = new Promise((_, reject) => {
        worker.addEventListener('error', event => reject(Error(event.message)), {once: true});
      });
      await wait(Promise.race([failed, (async () => {
        for (const [op, input, expected] of actions) {
          operation = op;
          steps++;
          const bytes = Uint8Array.from(input);
          if (op === 'regrant') {
            port.end();
            port = source(worker, ++key);
            view = undefined;
            continue;
          }
          const fields = {source: 1, collection: 1, bytes, key: bytes, span: bytes, ticket: bytes};
          if (op.startsWith('view-')) view ??= await presenter(prefix, port);
          const actual = await (op.startsWith('view-') ? view.step(op, bytes) : port.call(op, fields))
            .catch(error => { throw Error(`${schedule} step ${steps} ${op}: ${error.message}`); });
          if (schedule === 'ticket handover' && op === 'view-open') {
            check(JSON.stringify(Array.from(actual)) === JSON.stringify(expected), 'a ticket survived its grant end');
          }
          if (op === 'apply' && expected[2] === 2 && expected[3] === 8) {
            check(actual[2] === 2 && actual[3] === 8, 'retired page ticket accepted a replacement');
          }
          same(actual, expected, `${schedule} step ${steps} ${op}`);
          if (op === 'apply' && actual[2] === 0) applied++;
        }
      })()]), () => `${schedule} step ${steps} ${operation}`);
      check(applied === floor, `${schedule} accepted ${applied} batches, expected ${floor}`);
      accepted += applied;
      if (view) counts[schedule] = view.work;
      value(await ask(worker, 'close'));
    } finally {
      port?.end();
      worker.terminate();
    }
  }
  return {schedules: selected ? 1 : schedules.length, steps, accepted, counts};
}

async function lifecycleFixture() {
  const response = await fetch('/tests/collection-schedules.json');
  check(response.ok, 'native schedules were not served');
  const [, , actions] = (await response.json()).find(([name]) => name === 'view handover');
  const [, batch] = actions.find(([op]) => op === 'apply');
  const [, demand] = actions.find(([op]) => op === 'view-open');
  const [, , run] = actions.find(([op]) => op === 'view-current');
  const firstProbe = actions.findIndex(([op]) => op === 'apply') + 1;
  const probes = actions.slice(firstProbe, actions.findIndex(([op]) => op === 'view-open'));
  const reopenedProbes = probes.map(([op, input, expected]) =>
    [op, input, op === 'resume' ? [...expected.slice(0, -1), 0] : expected]);
  return {batch: Uint8Array.from(batch), demand: Uint8Array.from(demand), run, probes, reopenedProbes};
}

export async function viewQueue(prefix, name, seed = '', abort = false) {
  const worker = new Worker(`${prefix}/tests/collection-fixture?view-queue&view-seed=${seed}`, {type: 'module'});
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const {viewFrame} = await import(`${prefix}/collection-host/view-frame.mjs`);
  const {batch, demand, run, reopenedProbes} = await lifecycleFixture();
  const inspect = async port => {
    for (const [op, input, expected] of reopenedProbes) {
      const bytes = Uint8Array.from(input);
      same(value(await port.call(op, {source: 1, collection: 1, key: bytes, bytes})), expected, op);
    }
  };
  let recovered;
  try {
    await wait((async () => {
      check(value(await ask(worker, 'open', {name, epoch: 1n})).storage === 'opfs', 'the view queue did not open OPFS');
      const port = sourceGrant(worker);
      value(await port.call('resume', {source: 1}));
      value(await port.call('apply', {bytes: batch}));
      const frame = viewFrame(port);
      value(await ask(worker, 'hold-view-turn'));
      const held = event(worker, 'message', ({data}) => data.notice === 'view turn held');
      value(await port.call('resume', {source: 1}));
      await held;
      const write = event(worker, 'message', ({data}) => data.queued === 2);
      const heavy = port.call('apply', {bytes: batchBytes(2, 2, true, false, 131072)});
      await write;
      const read = event(worker, 'message', ({data}) => data.queued === 7);
      const opening = frame.open(demand);
      await read;
      if (abort) {
        worker.terminate();
        check((await heavy).unknown && (await opening) === null, 'a terminated turn answered a queued operation');
        recovered = new Worker(`${prefix}/worker.mjs`, {type: 'module'});
        check(value(await ask(recovered, 'open', {name, epoch: 1n})).storage === 'opfs', 'the recovery did not reopen OPFS');
        const resumed = sourceGrant(recovered);
        await inspect(resumed);
        const fresh = viewFrame(resumed);
        await fresh.open(demand);
        same(viewBytes(fresh.current()), run, 'aborted apply changed the recovered run');
        value(await ask(recovered, 'close'));
      } else {
        worker.postMessage({op: 'release-view-turn'});
        await opening;
        check(frame.current().head === 1n, 'demand waited behind a heavy apply');
        same(viewBytes(frame.current()), run, 'demand did not read the committed prefix');
        check(value(await heavy)[2] === 0, 'the heavy apply never committed');
        value(await ask(worker, 'close'));
      }
    })(), 'the view and heavy apply queue');
  } finally {
    worker.terminate();
    recovered?.terminate();
  }
}

export async function viewHandover(prefix, name, mode, seed = '') {
  const module = `${prefix}/collection-host/collection-worker.mjs`;
  const {sourceGrant} = await import(seed ? `${module}?seed=${seed}` : module);
  const {viewFrame} = await import(`${prefix}/collection-host/view-frame.mjs`);
  const {batch, demand, run, probes, reopenedProbes} = await lifecycleFixture();
  const notices = new EventTarget();
  let worker, port, frame, blocked, visible = true;
  Object.defineProperty(document, 'visibilityState', {get: () => visible ? 'visible' : 'hidden'});
  document.hasFocus = () => visible;
  const signal = shown => {
    visible = shown;
    document.dispatchEvent(new Event('visibilitychange'));
  };
  function start() {
    const real = new Worker(`${prefix}/tests/collection-fixture?fail`, {type: 'module'});
    const connection = {
      postMessage(message, transfer) {
        if (message.op === blocked) notices.dispatchEvent(new Event('blocked'));
        else real.postMessage(message, transfer);
      },
      terminate: () => real.terminate(),
      addEventListener: (...args) => real.addEventListener(...args),
      removeEventListener: (...args) => real.removeEventListener(...args),
    };
    real.addEventListener('message', event => {
      connection.onmessage?.(event);
      if (event.data.ok && event.data.value === null) notices.dispatchEvent(new Event('barrier'));
    });
    real.addEventListener('error', error => {
      error.preventDefault();
      connection.onerror?.(error);
    });
    worker = connection;
    return connection;
  }
  const mine = owner(name, start, {opening: 1000, closing: 120000, silent: 120000, grace: 120000,
    change(state) {
      if (state.owned) {
        check(state.opened.storage === 'opfs', 'view handover did not open OPFS');
        port = sourceGrant(worker);
        frame = viewFrame(port);
      }
      notices.dispatchEvent(new CustomEvent('grant', {detail: state}));
    }});
  const changed = owned => event(notices, 'grant', ({detail}) => detail.owned === owned);
  const checkView = async (open, reason, expectedProbes = probes) => {
    for (const [op, input, expected] of expectedProbes) {
      const bytes = Uint8Array.from(input);
      same(value(await port.call(op, {source: 1, collection: 1, key: bytes, bytes})), expected, op);
    }
    if (open) await frame.open(demand);
    same(viewBytes(frame.current()), run, reason);
  };
  const askPeer = () => {
    const channel = new BroadcastChannel(`exact-store:${name}`);
    channel.postMessage('ask');
    channel.close();
  };

  try {
    await wait((async () => {
      await changed(true);
      value(await port.call('resume', {source: 1}));
      value(await port.call('apply', {bytes: batch}));
      await checkView(true, 'initial view');
      const old = frame;
      if (mode === 'hide') {
        const barrier = event(notices, 'barrier');
        signal(false);
        await barrier;
        signal(true);
        await checkView(false, 'view after hide and return');
        return;
      }
      const lost = changed(false);
      if (mode === 'hide-death' || mode === 'yield-death') {
        blocked = mode === 'hide-death' ? 'commit' : 'close';
        const entered = event(notices, 'blocked');
        signal(false);
        if (mode === 'yield-death') askPeer();
        await entered;
        worker.postMessage({op: 'crash'});
        await lost;
        check(old.current() === undefined, 'a view lease survived worker death');
      } else {
        signal(false);
        askPeer();
        await lost;
        check(old.current() === undefined, 'yield left the view grant alive');
      }
      blocked = undefined;
      const added = changed(true);
      signal(true);
      await added;
      await checkView(true, 'view after reopen', reopenedProbes);
    })(), mode);
  } finally { await mine.end(); }
}

export async function viewTypedSlab(prefix, name, seed = '') {
  const size = seed.endsWith('Large') ? 16 : 2;
  if (size === 16) seed = seed.slice(0, -'Large'.length);
  if (seed === 'import') {
    const app = new Worker(`${prefix}/tests/view-import-worker.mjs`, {type: 'module'});
    try { check(value(await ask(app, 'ping')) === 'app handler', 'the application worker lost its handler'); }
    finally { app.terminate(); }
    return;
  }
  if (seed === 'windowImportScripts') {
    const element = document.body.appendChild(document.createElement('div'));
    element.id = 'importScripts';
    check(window.importScripts === element, 'the page did not expose its named element');
    const handle = () => {};
    window.onmessage = handle;
    await import(`${prefix}/collection-host/collection-worker.mjs`);
    check(window.onmessage === handle, 'importing the collection worker replaced the window handler');
    return;
  }
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const {snapshot, viewFrame} = await import(`${prefix}/store/collection-host/view-frame.mjs`);
  const workerSeed = ['explicitFullUnit', 'explicitFullPlain'].includes(seed) ? 'explicitFull' : seed;
  const queue = seed === 'queuedOpens' ? '&view-queue' : '';
  const direct = seed === 'workerFrame' || seed === 'workerFrameCold';
  const script = direct ? '/worker.mjs' : `/tests/collection-fixture?slab=${workerSeed}${queue}`;
  const worker = new Worker(prefix + script, {type: 'module'});
  const reads = [];
  const projection = {collection: 1, shape: 1, version: 1, fields: [
    {slot: 0, name: 'id', type: 'i64'},
    seed === 'range' ? {slot: 3, name: 'marker', type: 'u'} : {slot: 2, name: 'count', type: 'u32'},
  ]};
  if (seed === 'explicitFullUnit' || seed === 'canonicalInvocation') {
    projection.fields.push({slot: 3, name: 'marker', type: ['?', 'u']});
  }
  let names = 0, types = 0, tupleReads = 0;
  if (seed === 'tupleGetter') {
    const type = ['?'];
    Object.defineProperty(type, 1, {enumerable: true, get: () => ++tupleReads === 1 ? 'i64' : 's'});
    projection.fields[1] = {slot: 2, name: 'count', type};
  }
  if (seed === 'emptyFields') projection.fields = [];
  if (seed === 'fieldGetters') projection.fields = [{
    slot: 0,
    get name() { return ++names === 1 ? 'id' : 'different'; },
    get type() { return ++types === 1 ? 'i64' : 's'; },
  }];
  const idOnly = ['idOnly', 'idOnlyCopy', 'initialCodecNonce'].includes(seed);
  const deletePush = seed === 'futureDeleteLease' || /^(nullDeletePush|refusedPush)/.test(seed);
  if (idOnly || direct) projection.fields.pop();
  const demand = size => Uint8Array.of(1, 5, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, size - 1, 0, 0, 0, 0, 0, 0, 0, 0);
  let failure;
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const source = sourceGrant(worker);
    value(await source.call('resume', {source: 1}));
    const mark = batchBytes(1, 1, true, true).slice(0, 36);
    mark[20] = 3;
    mark[28] = 7;
    mark.set([0, 0, 0, 0, 0, 3, 1], 29);
    check(value(await source.call('apply', {bytes: mark}))[2] === 0, 'source refused viewport coverage');
    let seq = 1;
    function row(id, count = id, size = 128) {
      const bytes = batchBytes(++seq, id, true, false, size);
      const scalar = bytes.length - 10;
      const wire = new DataView(bytes.buffer);
      bytes[scalar] = 1;
      wire.setBigUint64(scalar + 1, BigInt(count));
      bytes[scalar + 9] = 0;
      return bytes;
    }
    async function apply(bytes) {
      check(value(await source.call('apply', {bytes}))[2] === 0, 'viewport row update was refused');
    }
    async function add(first, last) {
      for (let id = first; id <= last; id++) await apply(row(id));
    }
    if (seed === 'oversize') {
      for (let id = 1; id <= 5; id++) await apply(row(id, 11, 768 * 1024));
      await apply(row(6));
    } else if (idOnly || direct) {
      for (const id of [1, 2]) await apply(batchBytes(++seq, id, true, false, 128));
    } else if (seed !== 'emptyOpenLease') await add(1, deletePush ? 1 : size);
    if (seed.startsWith('growingLookup')) {
      const key = Uint8Array.of(0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1);
      const observed = event(worker, 'message', ({data}) => data.lookupCopies !== undefined, 3000);
      const reply = await source.call('lookup', {collection: 1, key});
      const {lookupCopies} = (await observed).data;
      check(lookupCopies.length === 1, `lookup reservation and copy lengths: ${JSON.stringify(lookupCopies)}`);
      same(lookupCopies[0], [key.length, key.length, key.length], 'lookup reservation and copy lengths');
      check(value(reply)[0] === 1,
        'length-bounded lookup missed its committed row');
      return;
    }
    if (['nested', 'nullableUnit', 'wideProjection'].includes(seed)) {
      const field = seed === 'nested' ? {slot: 1, name: 'body', type: ['[', 'n']} :
        {slot: 3, name: 'marker', type: ['?', 'u']};
      const fields = seed === 'wideProjection' ? Array(65).fill({
        get type() { throw Error('an unsupported wide projection read a field declaration'); },
      }) : [...projection.fields, field];
      const canonical = makeFrame(source, {...projection, fields}, 0);
      await canonical.open(demand(2));
      const {rows} = canonical.current();
      check(rows.length === 2 && rows.every(({body, value}) =>
        body instanceof Uint8Array && body.length >= 128 && value === undefined),
      `${seed} viewport did not preserve canonical row bytes`);
      return;
    }
    let inject, deliver, beforeCall, calls = 0, onPushFailure;
    const observed = {
      view(receive, clear, shape) {
        deliver = reply => {
          try {
            // An injection answers false to withhold a push.
            const injected = inject?.('push', reply);
            if (injected !== false) receive(injected ?? reply);
          }
          catch (error) { failure = error; onPushFailure?.(error); }
        };
        const channel = source.view(deliver, clear, shape);
        return {...channel, async call(op, fields) {
          calls++;
          if (beforeCall) await beforeCall(op, fields);
          const reply = await channel.call(op, fields);
          return inject?.(op, reply, fields) ?? reply;
        }};
      },
    };
    const plain = seed.endsWith('Plain') || ['credit', 'sharedDemand', 'idleClose'].includes(seed);
    const canonical = plain || ['canonicalInvocation', 'explicitFullUnit'].includes(seed);
    const frame = makeFrame(observed, plain ? undefined : projection, canonical ? 0 : seed === 'emptyFields' ? undefined : 1);
    function makeFrame(port, declaration, expected) {
      const clone = globalThis.structuredClone;
      let clones = 0;
      globalThis.structuredClone = (...args) => { clones++; return clone(...args); };
      try {
        const frame = viewFrame(port, declaration);
        check(expected === undefined || clones === expected,
          `viewport cloned its declaration ${clones} times, expected ${expected}`);
        return frame;
      } finally { globalThis.structuredClone = clone; }
    }
    if (seed === 'emptyFields' || seed === 'fieldGetters') {
      if (seed === 'fieldGetters') check(names === 1 && types === 1, 'field declarations were read more than once');
      function selected() {
        const {head, rows} = frame.current();
        check(head === BigInt(seq) && rows.length === 2 && rows.every(({value, body}, index) => body === undefined &&
          value && (seed === 'emptyFields' ? Reflect.ownKeys(value).length === 0 :
            Reflect.ownKeys(value).length === 1 && value.id === index + 1)),
        `${seed} did not expose exactly the selected columns at the current head`);
      }
      await frame.open(demand(2));
      selected();
      if (seed === 'emptyFields') {
        await apply(row(1, 3));
        await frame.returnCredit();
        selected();
        await frame.close();
        await frame.open(demand(2));
        selected();
      }
      if (seed === 'fieldGetters') check(names === 1 && types === 1, 'opening re-read field declarations');
      await frame.close();
      return;
    }
    if (seed === 'tupleGetter') {
      check(tupleReads === 1, `the nullable tuple type was read ${tupleReads} times`);
      await frame.open(demand(2));
      same(frame.current().rows.flatMap(({value}) => [value?.id, value?.count]), [1, 1, 2, 2],
        'nullable tuple projection');
      check(tupleReads === 1, `opening read the nullable tuple type ${tupleReads} times`);
      await frame.close();
      return;
    }
    if (seed.startsWith('overrunWasmOpen')) {
      let refusal;
      try { await frame.open(demand(2)); } catch (error) { refusal = error; }
      check(refusal?.kind === 'HostFailure' && refusal.message.startsWith('RangeError') && frame.current() === undefined,
        `the overrun open was not refused as a host failure: ${refusal?.message}`);
      const retry = await frame.open(demand(2)).catch(error => error);
      check(!(retry instanceof Error) && frame.current()?.lease === 2n,
        `the overrun open stranded its confirmed lease: ${retry?.message}`);
      same(frame.current().rows.map(({value}) => value.id), [1, 2], 'rows after the overrun open');
      await frame.close();
      return;
    }
    if (deletePush) {
      await frame.open(demand(1));
      const old = frame.current();
      check(old.lease === 1n && old.next === 1n && old.rows.length === 1 && (plain ? old.rows[0].body : old.rows[0].value.id === 1),
        'expected lease 1 to offer the only visible row');
      check(await frame.returnCredit() === null && frame.current() === old, 'the first revision did not settle');
      let retired;
      const pushed = new Promise(resolve => { onPushFailure = resolve; });
      inject = (op, reply, fields) => {
        if (op === 'close') retired = reply.ok && fields.lease === old.lease;
        if (op !== 'push') return;
        const wire = new DataView(reply.value.buffer, reply.value.byteOffset);
        check(reply.ok && reply.slab === undefined && wire.getBigUint64(10) === 1n &&
          wire.getBigUint64(26) === 1n && wire.getBigUint64(34) === 2n &&
          snapshot(reply.value, old, old).rows.length === 0,
        'expected a delete-only push against acknowledged revision 1');
        if (seed.startsWith('nullDeletePush')) return {...reply, value: null};
        if (seed.startsWith('refusedPush')) return {ok: false, refusal: {kind: 'HostFailure', reason: 'seeded push refusal'}};
        wire.setBigUint64(10, 2n);
      };
      await apply(batchBytes(++seq, 1, true, true));
      const failed = await Promise.race([pushed, new Promise((_, reject) => {
        setTimeout(() => reject(Error(`${seed} did not trigger recovery`)), 3000);
      })]);
      const expected = seed.startsWith('nullDeletePush') ? 'invalid receipt envelope' :
        seed.startsWith('refusedPush') ? 'seeded push refusal' : 'invalid receipt binding';
      check(failed.message === expected && frame.current() === undefined,
        `damaged delete did not refuse its binding and clear the run: ${failed.message}`);
      await frame.open(demand(1));
      const recovered = frame.current();
      check(retired && recovered.lease === 2n && recovered.head === BigInt(seq) && recovered.rows.length === 0,
        'reopened view did not recover the committed deletion');
      await frame.close();
      return;
    }
    if (['markerPushPlain', 'slabPushPlain', 'markerOpenPlain', 'slabOpenPlain'].includes(seed)) {
      const zeroRowBody = bytes => {
        // Projected metadata keeps a row's shape and version and gives it a zero-length body.
        let body;
        snapshot(bytes, undefined, undefined, (_, start, end) => { body ??= [start, end]; return true; });
        const marker = new Uint8Array(bytes.length - (body[1] - body[0]) + 12);
        marker.set(bytes.subarray(0, body[0] + 8));
        marker.set(bytes.subarray(body[1]), body[0] + 12);
        return marker;
      };
      const expected = seed.startsWith('slab') ? 'invalid receipt envelope' : 'invalid receipt row body';
      let retired, failed;
      if (seed.endsWith('OpenPlain')) {
        let opened = false;
        inject = (op, reply, fields) => {
          if (op === 'close') retired = reply.ok && fields.lease === 1n;
          if (op !== 'open' || opened) return;
          opened = true;
          return seed === 'slabOpenPlain' ? {...reply, slab: new ArrayBuffer(16)} :
            {...reply, value: zeroRowBody(reply.value)};
        };
        try { await frame.open(demand(2)); } catch (error) { failed = error; }
      } else {
        await frame.open(demand(2));
        const old = frame.current();
        await frame.returnCredit();
        const pushed = new Promise(resolve => { onPushFailure = resolve; });
        inject = (op, reply, fields) => {
          if (op === 'close') retired = reply.ok && fields.lease === old.lease;
          if (op !== 'push') return;
          return seed === 'slabPushPlain' ? {...reply, slab: new ArrayBuffer(16)} :
            {...reply, value: zeroRowBody(reply.value)};
        };
        await apply(row(1, 3));
        failed = await Promise.race([pushed, new Promise((_, reject) => {
          setTimeout(() => reject(Error(`${seed} was published on the canonical path`)), 3000);
        })]);
      }
      check(failed?.message === expected && frame.current() === undefined,
        `${seed} did not refuse the projected receipt and clear the run: ${failed?.message}`);
      await frame.open(demand(2));
      const recovered = frame.current();
      check(retired && recovered.lease === 2n && recovered.head === BigInt(seq) &&
        recovered.rows.length === 2 && recovered.rows.every(({body}) => body?.length > 12),
      `${seed} did not reopen with whole rows at the committed head`);
      await frame.close();
      return;
    }
    async function rejects(action, reason, kind) {
      try { await action; }
      catch (error) {
        check(kind === undefined ? error.message.includes(reason) :
          error.message === reason && error.kind === kind, `${error.kind}: ${error.message}`);
        return;
      }
      throw Error(`view accepted ${reason}`);
    }
    if (['pageSelector', 'pageAdapter', 'pageCodec'].includes(seed)) {
      await rejects(frame.open(demand(2)), `page ${seed} evaluation failed`);
      check(calls === 0 && frame.current() === undefined, 'failed page setup posted a view request');
      await frame.open(demand(2));
      same(frame.current()?.rows.map(({value}) => value.id), [1, 2], 'retried page setup');
      await frame.close();
      return;
    }
    if (seed.startsWith('repairReset')) {
      await add(3, 4);
      await frame.open(demand(2));
      const old = frame.current();
      check(old.next === 1n, 'repair requires revision one');
      const base = seed.includes('Same') ? 2n : 11n;
      await frame.returnCredit(base);
      const repaired = frame.current();
      check(repaired?.lease === old.lease && repaired.base === base && repaired.next === 2n,
        'repair reset did not publish revision two against the submitted base');
      if (plain) same(viewBytes(repaired), viewBytes(old), 'repaired window');
      else same(repaired.rows.map(({value}) => value.id), old.rows.map(({value}) => value.id), 'repaired window');
      if (base === 11n) {
        check(await frame.returnCredit(12n) === null && frame.current() === repaired,
          'quiet refusal lost the outstanding repair');
      }
      check(await frame.returnCredit() === null && frame.current() === repaired,
        'accepted repair did not become the presented run');
      const acknowledged = calls;
      check(await frame.returnCredit() === null && calls === acknowledged,
        'accepted repair left credit outstanding');
      await frame.moveTo(demand(4));
      check(frame.current()?.lease === old.lease && frame.current().rows.length === 4, 'repaired lease could not move');
      await frame.close();
      return;
    }
    if (['staleMove', 'staleMovePlain', 'supersededMove', 'sharedMove'].includes(seed)) {
      await add(3, 4);
      await frame.open(demand(2));
      const old = frame.current();
      await frame.returnCredit();
      let retired;
      inject = (op, reply, fields) => {
        if (op === 'close') retired = reply.ok && fields.lease === old.lease;
        if (op !== 'move_to') return;
        const wire = new DataView(value(reply).buffer, reply.value.byteOffset);
        check(wire.getBigUint64(34) > old.next, 'move did not spend credit on an advancing receipt');
        if (seed === 'supersededMove') deliver(reply);
        if (seed.startsWith('staleMove')) wire.setBigUint64(34, old.next);
      };
      let input = demand(4);
      if (seed === 'sharedMove') {
        const shared = new Uint8Array(new WebAssembly.Memory({initial: 1, maximum: 1, shared: true}).buffer, 8, input.length);
        shared.set(input);
        input = shared;
        beforeCall = async () => {};
      }
      const moving = frame.moveTo(input);
      if (seed === 'sharedMove') input.fill(0);
      if (seed.startsWith('staleMove')) {
        await rejects(moving, 'stale');
        check(frame.current() === undefined, 'damaged move kept the retired run visible');
        await frame.open(demand(4));
        check(retired && frame.current()?.lease === old.lease + 1n, 'damaged move stranded worker credit');
      } else {
        check((await moving === null) === (seed === 'supersededMove') && !failure &&
          frame.current()?.lease === old.lease, 'move lost its active lease');
      }
      check(frame.current()?.rows.length === 4, 'move did not present the requested window');
      await frame.close();
      return;
    }
    if (seed === 'codecLoad' || seed === 'codecDependency') {
      await rejects(frame.open(demand(2)), 'load the viewport codec again', 'HostFailure');
      check(frame.current() === undefined, 'failed setup published a run');
      await frame.open(demand(2));
      same(frame.current()?.rows.map(({value}) => value.id), [1, 2], 'retried viewport');
      await frame.close();
      return;
    }
    if (direct) {
      if (seed === 'workerFrame') {
        await rejects(frame.open(demand(2)), 'load the worker frame again', 'HostFailure');
        check(frame.current() === undefined, 'failed worker frame setup published a run');
      }
      await frame.open(demand(2));
      check(frame.current()?.lease === 1n && frame.current()?.next === 1n, 'worker frame setup spent a lease');
      same(frame.current()?.rows.map(({value}) => value.id), [1, 2], 'worker frame setup rows');
      await frame.close();
      return;
    }
    if (seed === 'queuedOpens') {
      const channel = source.view(() => {}, () => {}, {projection});
      value(await ask(worker, 'hold-view-turn'));
      const held = event(worker, 'message', ({data}) => data.notice === 'view turn held');
      value(await source.call('resume', {source: 1}));
      await held;
      const queued = event(worker, 'message', ({data}) => data.queued === 12);
      const first = channel.call('open', {demand: demand(2)});
      await queued;
      const secondQueued = event(worker, 'message', ({data}) => data.queued === 12);
      const second = channel.call('open', {demand: demand(2)});
      await secondQueued;
      const cancelQueued = event(worker, 'message', ({data}) => data.queued === 11);
      const cancelSecond = channel.call('close', {lease: 0n, open: 2});
      await cancelQueued;
      worker.postMessage({op: 'release-view-turn'});
      const opened = await first, declined = await second;
      check(opened.ok && opened.lease === 1n && opened.slab instanceof ArrayBuffer,
        'the second queued open erased the first confirmation');
      check(declined.id === 2 && !declined.ok && declined.refusal?.reason.includes('close the current lease'),
        'the second queued open did not meet the active lease');
      const wrong = await cancelSecond;
      check(wrong.ok && wrong.lease === undefined, 'canceling the refused open closed another request');
      const canceled = await channel.call('close', {lease: 0n, open: opened.id});
      check(canceled.ok && canceled.lease === opened.lease, 'queued cancellation did not close the first lease');
      const replacement = await channel.call('open', {demand: demand(2)});
      check(replacement.ok && replacement.lease === 2n, 'queued cancellation stranded the first lease');
      value(await channel.call('close', {lease: replacement.lease}));
      return;
    }
    if (['shortWasmOpen', 'emptyOpenLease', 'truncatedQueuedOpen', 'zeroWasmLease',
      'packedWrongLease', 'missingConfirmedLease', 'zeroConfirmedLease'].includes(seed)) {
      let first, canceled, posted = 0;
      const short = seed === 'shortWasmOpen', empty = seed === 'emptyOpenLease';
      beforeCall = op => { if (op === 'open') posted++; };
      inject = (op, reply, fields) => {
        if (op === 'close') canceled = reply.ok && fields.open === first && fields.lease === 0n && reply.lease === 1n;
        if (op !== 'open' || first !== undefined) return;
        first = reply.id;
        if (short) return check(reply.value?.length === 17, 'Wasm fixture did not deliver a short receipt');
        if (seed === 'zeroWasmLease') {
          check(!reply.lease && reply.slab instanceof ArrayBuffer, 'Wasm fixture did not erase the open confirmation');
          return;
        }
        if (seed === 'packedWrongLease') {
          const wire = new DataView(reply.value.buffer, reply.value.byteOffset);
          check(reply.lease === 1n && wire.getBigUint64(10) === 2n && new DataView(reply.slab).getBigUint64(8) === 2n,
            'fixture did not pack a wrong receipt lease beside the confirmed lease');
          return;
        }
        if (seed === 'missingConfirmedLease' || seed === 'zeroConfirmedLease') {
          check(reply.lease === 1n && reply.slab instanceof ArrayBuffer, 'fixture did not receive a confirmed slab');
          return {...reply, lease: seed === 'missingConfirmedLease' ? undefined : 0n};
        }
        if (empty) {
          check(reply.value?.[1] === 8 && reply.slab === undefined, 'empty reset carried a slab');
          const wire = new DataView(reply.value.buffer, reply.value.byteOffset);
          check(wire.getBigUint64(10) === 1n, 'empty reset did not carry lease 1');
          wire.setBigUint64(10, 2n);
        } else return {...reply, value: reply.value.slice(0, 17), slab: undefined};
      };
      const opening = frame.open(demand(2));
      if (seed === 'truncatedQueuedOpen') {
        const closing = rejects(frame.close(), 'invalid receipt length');
        const reopening = frame.open(demand(2));
        check(await opening === null && frame.current() === undefined, 'aborted open published a run');
        await closing;
        await reopening;
      } else {
        const settlement = Promise.race([opening, new Promise((_, reject) => {
          setTimeout(() => reject(Error('damaged open did not settle')), 3000);
        })]);
        await rejects(settlement, short ? 'invalid receipt length' : 'TypedSlab binding differs');
        check(frame.current() === undefined, 'damaged open published a run');
        if (empty) await add(1, 2);
        await frame.open(demand(2));
      }
      check(canceled && posted === 2 && frame.current()?.lease === 2n, 'damaged open stranded the worker lease or erased the queued open');
      same(frame.current().rows.map(({value}) => value.id), [1, 2], 'recovered open rows');
      await frame.close();
      return;
    }
    const zeroReceipt = seed === 'zeroPushLease' || seed === 'zeroWasmPushLease';
    if (zeroReceipt || ['staleCredit', 'supersededCredit', 'futurePush', 'zeroPush', 'quietSlab', 'shortOversize'].includes(seed)) {
      await frame.open(demand(2));
      const old = frame.current();
      const push = zeroReceipt || seed === 'futurePush' || seed === 'zeroPush';
      let retired;
      const pushed = new Promise(resolve => { onPushFailure = resolve; });
      inject = (op, reply, fields) => {
        if (op === 'close') retired = reply.ok && fields.lease === old.lease;
        if (op === (push ? 'push' : 'return_credit') && reply.value !== null) {
          check(reply.slab instanceof ArrayBuffer, `${seed} did not start with a projected update`);
          const wire = new DataView(reply.value.buffer, reply.value.byteOffset);
          check(wire.getBigUint64(34) > old.next, `${seed} did not start with an advancing receipt`);
          if (zeroReceipt) {
            const expected = seed === 'zeroWasmPushLease' ? 0n : 1n;
            check(old.lease === 1n && old.next === 1n && wire.getBigUint64(26) === 1n &&
              wire.getBigUint64(34) === 2n && wire.getBigUint64(10) === expected &&
              new DataView(reply.slab).getBigUint64(8) === expected, 'the seed requires revision 2 and its packed lease');
            if (seed === 'zeroPushLease') wire.setBigUint64(10, 0n);
          } else if (push) new DataView(reply.slab).setBigUint64(8, seed === 'zeroPush' ? 0n : old.lease + 1n);
          if (seed === 'staleCredit') wire.setBigUint64(34, old.next);
          if (seed === 'quietSlab') return {...reply, value: null};
          if (seed === 'shortOversize') return {...reply, value: Uint8Array.of(1, 7, 22), slab: undefined};
          if (seed === 'supersededCredit') deliver(reply);
        }
      };
      if (push) await frame.returnCredit();
      await apply(row(1, 3));
      if (push) {
        const failed = await Promise.race([pushed, new Promise((_, reject) => {
          setTimeout(() => reject(Error(`${seed} did not trigger recovery`)), 3000);
        })]);
        check(failed.message.includes(zeroReceipt ? 'invalid receipt binding' : 'TypedSlab binding differs'),
          failed.message);
      } else if (seed === 'supersededCredit') {
        check(await frame.returnCredit() === null && !failure && !retired && frame.current()?.rows[0].value.count === 3,
          'already superseded credit displaced the advancing run');
        return;
      } else await rejects(frame.returnCredit(), {staleCredit: 'stale', quietSlab: 'envelope', shortOversize: 'length'}[seed]);
      check(frame.current() === undefined, `${seed} left a refused run visible`);
      await frame.open(demand(2));
      check(retired && frame.current()?.lease > old.lease && frame.current().rows[0].value.count === 3,
        `${seed} stranded its worker lease or lost the committed edit`);
      await frame.close();
      return;
    }
    if (['replayedOpen', 'creditWrongLease', 'backwardHead', 'backwardHeadPlain'].includes(seed)) {
      const started = performance.now();
      let held, retired;
      let closeRequests = 0;
      inject = (op, reply) => { if (op === 'open') held = reply; };
      await frame.open(demand(size));
      const old = frame.current();
      if (seed === 'replayedOpen' || seed === 'creditWrongLease') {
        await frame.close();
        const {value: metadata, slab} = held;
        if (seed === 'replayedOpen') {
          let replay = true, request;
          inject = (op, reply, fields) => {
            if (op === 'open' && replay) {
              replay = false;
              request = reply.id;
              return {...reply, value: metadata, slab};
            }
            if (op === 'close') {
              closeRequests++;
              retired = reply.ok && fields.lease === 0n && fields.open === request;
            }
          };
          await rejects(frame.open(demand(size)), 'retired lease');
          check(frame.current() === undefined, 'complete replay published a retired run');
        } else {
          inject = undefined;
          await frame.open(demand(2));
          check(frame.current().lease > old.lease, 'credit fixture did not replace the first lease');
          inject = (op, reply) => {
            if (op === 'return_credit') {
              check(reply.slab instanceof ArrayBuffer, 'credit did not carry a slab to replace');
              return {...reply, slab};
            }
            if (op === 'close') {
              closeRequests++;
              retired = reply.ok;
            }
          };
          await apply(row(1, 3));
          await rejects(frame.returnCredit(), 'TypedSlab binding differs');
        }
      } else {
        await apply(row(1, 3));
        inject = (op, reply) => {
          if (op !== 'return_credit') return;
          const header = new DataView(reply.value.buffer, reply.value.byteOffset);
          check(header.getBigUint64(26) === old.next && header.getBigUint64(34) > old.next &&
            header.getBigUint64(42) > old.head, 'head fixture did not start with an advancing receipt');
          header.setBigUint64(42, old.head - 1n);
        };
        await rejects(frame.returnCredit(), 'receipt head moved backward');
      }
      check(frame.current() === undefined, 'rejected reply left a run visible');
      await apply(row(1, 4));
      await frame.open(demand(size));
      const next = frame.current(), {value, body} = next.rows[0];
      check(next.lease > old.lease + BigInt(seed === 'replayedOpen' || seed === 'creditWrongLease') &&
        next.rows.length === size && next.head === BigInt(seq) &&
        (plain ? new DataView(body.buffer, body.byteOffset).getBigUint64(body.length - 9) === 4n :
          value.count === 4), 'replacement did not present the later committed value');
      check(seed.startsWith('backwardHead') || (retired && closeRequests === 1),
        'damaged reply did not retire the correlated lease with one request');
      if (closeRequests) return {size, closeRequests, ms: performance.now() - started};
      return;
    }
    if (seed === 'snapshot') {
      const opening = frame.open(demand(2));
      projection.fields[0].name = 'changed';
      projection.fields[0].type = 's';
      await opening;
      check(frame.current().rows[0].value?.id === 1, 'caller mutation changed the selected projection');
      return;
    }
    if (seed === 'queuedDemand') {
      const initial = demand(2);
      const opening = frame.open(initial);
      initial.fill(0);
      await opening;
      check(frame.current()?.rows.length === 2, 'queued open lost its demand');
      return;
    }
    if (seed === 'crossRealm') {
      const iframe = document.body.appendChild(document.createElement('iframe'));
      const input = iframe.contentWindow.Uint8Array.from(demand(2));
      check(!(input instanceof Uint8Array), 'demand did not come from another realm');
      await rejects(frame.open(new iframe.contentWindow.Uint16Array(input)), 'expected Uint8Array');
      await frame.open(demand(2));
      await frame.close();
      inject = (op, reply, fields) => {
        if (op === 'open') check(fields.demand === input, 'synchronous foreign open copied its demand');
      };
      const opening = frame.open(input);
      input.fill(0);
      await opening;
      same(frame.current().rows.map(({value}) => value.id), [1, 2], 'foreign demand lost its rows');
      return;
    }
    if (seed === 'demandType' || seed === 'taggedDemand') {
      class SpoofedDemand extends Uint16Array {
        get [Symbol.toStringTag]() { return 'Uint8Array'; }
      }
      class TaggedDemand extends Uint8Array {
        get [Symbol.toStringTag]() { return 'demand'; }
      }
      if (seed === 'demandType') {
        const before = calls;
        await rejects(frame.open(new SpoofedDemand(demand(2))), 'expected Uint8Array');
        check(calls === before, 'spoofed demand posted a request');
        return;
      }
      await frame.open(new TaggedDemand(demand(2)));
      same(frame.current().rows.map(({value}) => value.id), [1, 2], 'typed array subclass lost its rows');
      return;
    }
    if (['canonicalInvocation', 'sharedDemand', 'idleClose'].includes(seed)) {
      await frame.open(demand(2));
      await frame.close();
      let input = demand(2);
      if (seed === 'sharedDemand') {
        const memory = new WebAssembly.Memory({initial: 1, maximum: 1, shared: true});
        const shared = new Uint8Array(memory.buffer, 8, input.length);
        shared.set(input);
        input = shared;
        beforeCall = (op, {demand}) => {
          if (op === 'open') check(demand !== input && demand.buffer instanceof ArrayBuffer,
            'synchronous open passed shared bytes to the port');
        };
      }
      const before = calls;
      const idle = seed === 'idleClose' && frame.close();
      const opening = frame.open(input);
      check(calls === before + 1, 'synchronous canonical open deferred its request');
      if (seed !== 'sharedDemand') inject = (op, reply, fields) => {
        if (op === 'open') check(fields.demand === input, 'synchronous canonical open copied its demand');
      };
      input.fill(0);
      if (idle) check(await idle === null, 'idle close sent a request');
      await opening;
      check(frame.current()?.rows.length === 2, 'canonical open did not post at invocation');
      return;
    }
    if (seed === 'invocation') {
      await frame.open(demand(2));
      await frame.returnCredit();
      const smaller = demand(1);
      const generation = frame.current().generation;
      const moving = frame.moveTo(smaller);
      smaller.fill(0);
      check(await moving !== null && frame.current()?.generation > generation, 'move did not post its demand at invocation');
      const closing = frame.close();
      check(frame.current() === undefined, 'close left its run visible at invocation');
      await closing;
      return;
    }
    if (seed === 'abort' || seed === 'cancelQueued') {
      let release, posted;
      const held = new Promise(resolve => { release = resolve; });
      const received = new Promise(resolve => { posted = resolve; });
      beforeCall = op => {
        if (op === 'close') {
          posted();
          return held;
        }
      };
      const opening = frame.open(demand(2));
      const closing = frame.close();
      let closed = false;
      const alsoClosing = frame.close().then(result => { closed = true; return result; });
      await wait(received, 'the aborted lease to reach close');
      check(!closed, 'second close settled before the aborted lease retired');
      const next = demand(2), before = calls;
      const reopening = frame.open(next);
      next.fill(0);
      const canceled = seed === 'cancelQueued' && frame.close();
      await Promise.resolve();
      check(calls === before, 'replacement open overtook the aborted lease');
      release();
      check(await opening === null && await closing === null, 'aborted open published a receipt');
      check(await alsoClosing === null, 'second close did not share the retirement');
      check(frame.current() === undefined, 'aborted open left a visible run');
      if (canceled) {
        check(await canceled === null && await reopening === null &&
          frame.current() === undefined && calls === before, 'a close let the queued replacement open');
        await frame.open(demand(2));
      } else await reopening;
      check(frame.current().rows[0].value?.id === 1, 'aborted open stranded the lease');
      return;
    }
    if (workerSeed === 'explicitFull') {
      await frame.open(demand(2));
      const old = frame.current();
      const closes = [];
      inject = (op, reply, fields) => {
        if (op === 'close') closes.push([fields.lease, reply.refusal?.kind]);
      };
      const closing = frame.close();
      check(frame.current() === undefined, 'refused close left its run visible');
      await rejects(closing, 'retry close', 'Full');
      check(await frame.close() === null && closes.length === 2 &&
        closes[0][0] === old.lease && closes[0][1] === 'Full' &&
        closes[1][0] === old.lease && closes[1][1] === undefined, 'explicit close lost its lease before acknowledgment');
      await frame.open(demand(2));
      const next = frame.current();
      check(next?.lease !== old.lease, 'explicit close stranded the worker lease');
      if (seed !== 'explicitFull') same(viewBytes(next), viewBytes(old), 'reopened canonical rows');
      else same(next.rows.map(({value}) => value.id), [1, 2], 'reopened projected rows');
      return;
    }
    if (seed === 'oversize') {
      await frame.open(demand(6));
      const old = frame.current();
      await frame.returnCredit();
      const pushed = new Promise(resolve => { onPushFailure = resolve; });
      await apply(row(6, 22, 768 * 1024));
      await Promise.race([pushed, new Promise((_, reject) => {
        setTimeout(() => reject(Error('worker did not push OversizeDemand')), 3000);
      })]);
      const record = failure.record;
      check(failure instanceof RangeError && record?.[2] === 22, 'expected a binary OversizeDemand refusal');
      const size = new DataView(record.buffer, record.byteOffset);
      check(size.getBigUint64(11) === 4194304n && size.getBigUint64(3) > 4194304n,
        'expected the worker to refuse a window over 4 MiB');
      check(frame.current() === old, 'oversize demand retired a healthy lease');
      await frame.moveTo(demand(1));
      const smaller = frame.current();
      check(smaller.lease === old.lease && smaller.head === BigInt(seq) && smaller.generation > old.generation &&
        smaller.rows.length === 5 && smaller.rows.every(({value}, index) => value.id === index + 1 && value.count === 11),
      'smaller demand did not recover the current lease');
      return;
    }
    const headerDamage = {openHeader: 'invalid receipt header', openWrongGrant: 'invalid receipt binding',
      openZeroLease: 'retired lease', openWrongLease: 'TypedSlab binding differs',
      openSlabLease: 'TypedSlab binding differs',
      moveWrongLease: 'binding'};
    if (['open', 'truncated', 'shortLease', 'shortAbort', 'move_to', 'return_credit'].includes(seed) || headerDamage[seed]) {
      const started = performance.now();
      const truncated = ['truncated', 'shortLease', 'shortAbort'].includes(seed);
      const operation = seed === 'moveWrongLease' ? 'move_to' : truncated || headerDamage[seed] ? 'open' : seed;
      let lease, request, damaged = false;
      const closes = [];
      inject = (op, reply, fields) => {
        if (op === 'close') closes.push({lease: fields.lease || reply.lease, open: fields.open, ok: reply.ok});
        if (op !== operation || damaged) return;
        damaged = true;
        request = reply.id;
        check(reply.value instanceof Uint8Array && reply.value[1] === 8, `${op} produced no receipt to corrupt`);
        const header = new DataView(reply.value.buffer, reply.value.byteOffset);
        lease = header.getBigUint64(10);
        if (truncated) return {...reply, value: reply.value.slice(0, seed === 'truncated' ? 18 : 17)};
        if (seed === 'openHeader') reply.value[1] = 9;
        else if (seed === 'openWrongGrant') header.setBigUint64(2, header.getBigUint64(2) ^ 1n);
        else if (seed === 'openZeroLease') header.setBigUint64(10, 0n);
        else if (seed === 'openSlabLease') new DataView(reply.slab).setBigUint64(8, lease + 1n);
        else if (seed === 'openWrongLease' || seed === 'moveWrongLease') header.setBigUint64(10, lease ^ 256n);
        else header.setBigUint64(26, header.getBigUint64(26) ^ 1n);
      };
      if (operation !== 'open') await frame.open(demand(2));
      if (operation === 'move_to') await frame.returnCredit();
      if (seed === 'return_credit') await apply(row(1, 3));
      if (seed === 'shortAbort') {
        const opening = frame.open(demand(size));
        await rejects(frame.close(), 'invalid receipt length');
        check(await opening === null, 'aborted open published its truncated reply');
      } else {
        await rejects(operation === 'open' ? frame.open(demand(size)) :
          operation === 'move_to' ? frame.moveTo(demand(1)) : frame.returnCredit(),
        truncated ? 'invalid receipt length' : headerDamage[seed] ?? 'receipt base differs');
      }
      check(frame.current() === undefined, `${seed} left a rejected run visible`);
      await frame.open(demand(size));
      check(closes.at(-1)?.ok && closes.at(-1).lease === lease &&
        frame.current()?.lease !== lease && frame.current()?.rows.length === size,
        `${seed} stranded its worker lease`);
      if (operation === 'open') {
        check(closes.length === 1 && closes[0].open === request, 'damaged open did not cancel its confirmed lease');
      }
      if (seed === 'openWrongLease') {
        return {size, closeRequests: closes.length, ms: performance.now() - started};
      }
      return;
    }
    if (seed === 'stalePush') {
      await frame.open(demand(2));
      const old = frame.current();
      await frame.returnCredit();
      const push = new Promise(resolve => {
        inject = (op, reply) => {
          if (op === 'push') {
            resolve(reply);
            return false;
          }
        };
      });
      await apply(row(1, 3));
      const delayed = await wait(push, 'the closed lease fixture to deliver a push');
      check(new DataView(delayed.slab).getBigUint64(8) === old.lease, 'delayed push did not carry the old lease');
      inject = undefined;
      await frame.close();
      await frame.open(demand(2));
      const next = frame.current(), before = calls;
      check(next.lease !== old.lease, 'replacement reused the closed lease');
      deliver({...delayed, value: delayed.value.slice(0, 17)});
      check(!failure && frame.current() === next && calls === before, 'stale push retired the replacement lease');
      const header = new DataView(delayed.value.buffer, delayed.value.byteOffset);
      header.setBigUint64(10, next.lease);
      deliver(delayed);
      check(!failure && frame.current() === next && calls === before, 'stale slab with a current metadata lease retired the replacement');
      await frame.returnCredit();
      await frame.moveTo(demand(1));
      check(frame.current()?.lease === next.lease && frame.current().rows[0].value.count === 3,
        'replacement lease could not serve another demand');
      return;
    }
    if (['stale', 'missing', 'corrupt', 'grant', 'revision', 'extra', 'pool'].includes(seed)) {
      let held;
      if (seed === 'stale') {
        inject = (op, reply) => { if (op === 'open') held = reply; };
        await frame.open(demand(2));
        await frame.close();
      }
      inject = (op, reply) => {
        if (op !== 'open') return;
        inject = undefined;
        if (held) {
          const old = new DataView(held.value.buffer), latest = new DataView(reply.value.buffer);
          check(old.getBigUint64(10) !== latest.getBigUint64(10) &&
            old.getBigUint64(34) === latest.getBigUint64(34), 'swap must cross leases at the same revision');
          return {...reply, slab: held.slab};
        }
        if (seed === 'missing') return {...reply, slab: undefined};
        const binding = new DataView(reply.slab);
        if (seed === 'grant') binding.setBigUint64(0, binding.getBigUint64(0) ^ 1n);
        if (seed === 'revision') binding.setBigUint64(32, 2n, true);
        if (seed === 'pool') {
          check(binding.getUint32(16 + 52, true) === 0, 'numeric reset had a nonempty string pool');
          binding.setUint32(16 + 52, 1, true);
        }
        return reply;
      };
      await rejects(frame.open(demand(2)), {stale: 'binding', missing: 'missing TypedSlab',
        corrupt: 'schemaId mismatch', grant: 'binding', revision: 'revision differs',
        extra: 'slab row count differs', pool: 'UTF-16 pool length'}[seed]);
      check(frame.current() === undefined, 'corrupt open changed the current view');
      await frame.open(demand(2));
      check(frame.current().rows[0].value?.id === 1, 'open did not recover its lease');
      return;
    }
    if (['credit', 'live', 'liveMissing', 'full', 'u32'].includes(seed)) {
      await frame.open(demand(2));
      const old = frame.current();
      const pushFailure = seed !== 'credit' && new Promise(resolve => { onPushFailure = resolve; });
      if (seed === 'liveMissing') inject = (op, reply) => op === 'push' ? {...reply, slab: undefined} : reply;
      if (pushFailure) await frame.returnCredit();
      else inject = (op, reply) => op === 'return_credit' && reply.value instanceof Uint8Array
        ? {...reply, value: Uint8Array.of(...reply.value, 0)} : reply;
      const heads = [];
      let closeRefused = false;
      if (seed === 'u32' || seed === 'full') inject = (op, reply) => {
        if (reply.projectionRefusal) heads.push(new DataView(reply.value.buffer).getBigUint64(42));
        if (op === 'close' && reply.refusal?.kind === 'Full') closeRefused = true;
      };
      await apply(row(1, seed === 'u32' ? 4294967296 : 3));
      if (pushFailure) {
        const reason = {live: 'schemaId mismatch', full: 'schemaId mismatch', liveMissing: 'missing TypedSlab', u32: 'u32 range'}[seed];
        await rejects(Promise.race([pushFailure, new Promise((_, reject) => {
          setTimeout(() => reject(Error('invalid update did not refuse its push')), 3000);
        })]).then(error => { throw error; }), reason);
        check(frame.current() === undefined, 'corrupt live update left its lease visible');
        if (seed === 'u32') {
          await rejects(frame.open(demand(2)), reason);
          check(heads.length === 2 && heads.every(head => head === BigInt(seq)) &&
            frame.current() === undefined, 'live and cold views did not refuse the same committed head');
          await apply(row(1, 3));
        }
        class AliasedDemand extends Uint8Array {
          static get [Symbol.species]() { return class { constructor() { return nextDemand; } }; }
        }
        const nextDemand = seed === 'full' ? new AliasedDemand(demand(2)) : demand(2);
        const opening = frame.open(nextDemand);
        if (seed === 'full') nextDemand.fill(0);
        await opening;
        check(seed !== 'full' || closeRefused, 'auto-close did not meet worker capacity refusal');
        check(frame.current().head > old.head && frame.current().rows[0].value?.count === 3, 'reopen lost the committed update');
      } else {
        await rejects(frame.returnCredit(), 'trailing collection receipt bytes');
        check(frame.current() === undefined, 'malformed canonical credit left a stalled run');
        inject = undefined;
        await apply(row(1, 4));
        await frame.open(demand(2));
        const next = frame.current(), {body} = next.rows[0];
        check(next.lease > old.lease && next.head === BigInt(seq) &&
          new DataView(body.buffer, body.byteOffset).getBigUint64(body.length - 9) === 4n,
          'reopened canonical view lost the committed edit after invalid credit');
      }
      return;
    }
    if (seed === 'range') {
      await frame.open(demand(2));
      check(frame.current().rows.every(({value}, index) => value?.id === index + 1 && value.marker === null),
        'flat Unit viewport did not project its marker');
      await frame.close();
      const unsafe = row(3);
      new DataView(unsafe.buffer).setBigUint64(46, 9007199254740993n);
      check(value(await source.call('apply', {bytes: unsafe}))[2] === 0, 'store refused exact integer input');
      await rejects(frame.open(demand(3)), 'safe integer range');
      check(frame.current() === undefined, 'out-of-range integer was published');
      const remove = batchBytes(++seq, 3, true, true);
      new DataView(remove.buffer).setBigUint64(34, 9007199254740993n);
      check(value(await source.call('apply', {bytes: remove}))[2] === 0, 'store refused to remove the exact integer');
      await frame.open(demand(2));
      check(frame.current().rows[0].value?.id === 1, 'range refusal stranded the lease');
      return;
    }
    const decoding = () => globalThis.viewportCodecWork?.decoded ?? 0;
    function detached({slabRemaining, metadataRemaining}) {
      check(slabRemaining === 0, 'slab buffer was not detached');
      check(metadataRemaining === 0, 'receipt metadata buffer was not detached');
    }
    if (idOnly) {
      const transfer = event(worker, 'message', ({data}) => data.slabReceipt !== undefined, 3000);
      await frame.open(demand(2));
      const {data: {slabReceipt}} = await transfer;
      detached(slabReceipt);
      check(slabReceipt.receiptBorrowed === true, 'projected receipt copied Wasm bytes');
      check(slabReceipt.rows === 2 && slabReceipt.slabBytes === 144, 'production rows did not transfer a two-row ID slab');
      const rows = frame.current()?.rows;
      check(rows?.length === 2 && rows.every(({value, body}, index) =>
        value?.id === index + 1 && Object.keys(value).length === 1 && body === undefined),
      'production rows did not decode to the projected IDs');
      await frame.close();
      return;
    }
    // Counting needs the development codec, so a release reading records that it was not counted.
    function count(kind, expected, work, decoded) {
      if (!prefix) return 'not counted in release';
      check(work && work.captured === expected && work.validated === expected && work.written === expected && decoded === expected,
        `${kind} codec visits captured=${work?.captured} validated=${work?.validated} written=${work?.written} decoded=${decoded}, expected ${expected} each`);
      return {...work, decoded};
    }
    for (const size of [2, 16]) {
      if (size === 16) await add(3, size);
      const transfer = event(worker, 'message', ({data}) => data.slabReceipt !== undefined, 3000);
      const started = performance.now();
      const before = decoding();
      await wait(frame.open(demand(size)), 'flat viewport open');
      const current = frame.current();
      check(current.rows.length === size, `viewport returned ${current.rows.length} rows, expected ${size}`);
      check(current.rows.every(({value, body}, index) => value?.id === index + 1 && body === undefined),
        'flat viewport did not use TypedSlab records');
      const {data: {slabReceipt}} = await transfer;
      detached(slabReceipt);
      check(slabReceipt.rows === size && slabReceipt.slabBytes === 80 + 40 * size, 'reset slab exceeded its declared bytes');
      check(!crossOriginIsolated && !slabReceipt.isolated, 'viewport required cross-origin isolation');
      const reset = count('reset', size, slabReceipt.work, decoding() - before);
      await frame.returnCredit();
      const push = event(worker, 'message', ({data}) => data.slabReceipt !== undefined, 3000);
      const beforeUpdate = decoding(), editStarted = performance.now();
      const changedCount = 100 + size;
      await apply(row(1, changedCount));
      const {data: {slabReceipt: changed}} = await push;
      detached(changed);
      check(changed.rows === 1 && changed.slabBytes === 120, 'one update sent more than one slab row');
      for (let i = 0; i < 10 && frame.current().head === current.head; i++) {
        await new Promise(resolve => setTimeout(resolve, 10));
      }
      if (failure) throw failure;
      const updated = frame.current().rows;
      check(updated[0].value.id === 1 && updated[0].value.count === changedCount && updated[0] !== current.rows[0] &&
        updated.slice(1).every((row, i) => row === current.rows[i + 1]), 'update replaced retained rows or lost the visible value');
      const edit = count('edit', 1, changed.work, decoding() - beforeUpdate);
      reads.push({size, resetSlabBytes: slabReceipt.slabBytes, resetTotalBytes: slabReceipt.slabBytes + slabReceipt.metadataBytes,
        editSlabBytes: changed.slabBytes, editTotalBytes: changed.slabBytes + changed.metadataBytes, reset, edit,
        totalMs: performance.now() - started, editMs: performance.now() - editStarted});
      if (!seed) {
        const live = frame.current();
        await frame.close();
        const cold = event(worker, 'message', ({data}) => data.slabReceipt !== undefined, 3000);
        await frame.open(demand(size));
        const {data: {slabReceipt: rebuiltTransfer}} = await cold;
        detached(rebuiltTransfer);
        const rebuilt = frame.current();
        check(rebuilt.head === live.head && rebuilt.rows.length === live.rows.length, 'cold viewport disagrees with live head');
        for (const edge of ['anchor', 'low', 'high']) same(rebuilt[edge], live[edge], edge);
        for (const [index, row] of rebuilt.rows.entries()) {
          same(row.at, live.rows[index].at, 'cold viewport position');
          check(row.value.id === live.rows[index].value.id && row.value.count === live.rows[index].value.count &&
            (index > 0 || row.value.count === changedCount), 'cold viewport disagrees with live value');
        }
      }
      await frame.close();
    }
    value(await ask(worker, 'close'));
    return reads;
  } finally { worker.terminate(); }
}
