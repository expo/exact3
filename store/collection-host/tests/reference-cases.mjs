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
