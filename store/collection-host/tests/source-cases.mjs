import {owner} from '/owner.mjs';

const GUARD = 120000;

export function event(target, type, accepts = () => true, guard = GUARD) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      target.removeEventListener(type, heard);
      reject(Error(`hung waiting for ${type} (${accepts})`));
    }, guard);
    function heard(each) {
      if (!accepts(each)) return;
      clearTimeout(timer);
      target.removeEventListener(type, heard);
      resolve(each);
    }
    target.addEventListener(type, heard);
  });
}

export function wait(promise, goal) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`hung waiting for ${typeof goal === 'function' ? goal() : goal}`)), GUARD);
    promise.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

export function check(condition, message) {
  if (!condition) throw Error(message);
}

let ticket = 100;
export function ask(worker, op, fields = {}) {
  const id = ++ticket;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => finish(reject, Error(`hung waiting for worker ${op}`)), GUARD);
    function finish(done, reply) {
      clearTimeout(timer);
      worker.removeEventListener('message', answer);
      worker.removeEventListener('error', failed);
      done(reply);
    }
    function failed(error) {
      finish(reject, Error(`worker failed at ${op}: ${error.message}`));
    }
    function answer({data}) {
      if (data.id === id) finish(resolve, data);
    }
    worker.addEventListener('message', answer);
    worker.addEventListener('error', failed);
    worker.postMessage({id, op, ...fields});
  });
}

export function value(reply) {
  if (!reply.ok) throw Error(`request answered ${reply.refusal?.kind ?? "unknown"} ${reply.refusal?.reason ?? ""}`);
  return reply.value;
}

const head = reply => {
  const bytes = value(reply);
  check(bytes[0] === 1 && bytes[1] === 9, 'a reply reached the wrong grant');
  return Number(new DataView(bytes.buffer).getBigUint64(2));
};

const resume = port => wait(port.call('resume', {source: 1}), 'resume').then(head);

export async function rawRefusals(prefix, name, op, fields) {
  const worker = new Worker(`${prefix}/tests/collection-fixture`, {type: 'module'});
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const reply = await ask(worker, op, fields?.bytes ? {...fields, bytes: Uint8Array.from(fields.bytes)} : fields);
    check(!reply.ok && reply.refusal?.reason?.includes(op) && reply.refusal.reason.includes('use the source port'),
      `page ${op} did not get its named source-port refusal: ${JSON.stringify(reply)}`);
    value(await ask(worker, 'commit', {strict: true, bytes: new Uint8Array(4)}));
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function terminalClose(prefix, name, seed = '') {
  const worker = new Worker(`${prefix}/tests/collection-fixture?batch&seed=${seed}`, {type: 'module'});
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
    const port = sourceGrant(worker);
    await resume(port);
    const replies = [], messages = [
      {id: 1, op: 'commit', bytes: new Uint8Array(4), strict: true},
      {id: 2, op: 'commit', bytes: new Uint8Array(4), strict: true},
      {id: 3, op: 'close'},
    ];
    const read = ({data}) => { if (data.id >= 1 && data.id <= 3) replies.push(data); };
    worker.addEventListener('message', read);
    const closed = event(worker, 'message', ({data}) => data.id === 3);
    worker.postMessage({op: 'batch', messages});
    value((await closed).data);
    check(replies.length === 3 && replies.every((reply, index) => reply.ok && reply.id === index + 1),
      `close overtook a posted barrier: ${replies.map(reply => reply.id)}`);
    check((await port.call('lookup', {collection: 1, key: new Uint8Array()})).unknown, 'close left its source grant live');
  } finally { worker.terminate(); }
}

export async function regrant(prefix, name, seed = '') {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?seed=${seed}`, {type: 'module'});
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const first = sourceGrant(worker);
    check(await resume(first) === 0, 'first grant head');
    await apply(first, 1);
    const pending = first.call('lookup', {collection: 1, key: new Uint8Array()});
    first.end();
    check((await pending).unknown, 'an ended grant retained an outstanding call');
    const second = sourceGrant(worker);
    const resumed = await wait(second.call('resume', {source: 1}), 'second source grant');
    check(resumed.ok && head(resumed) === 1, 'the open worker refused its next source grant');
    value(await ask(worker, 'close'));
    const stale = await ask(worker, 'open', {name, epoch: 0n});
    const {refusal} = stale;
    check(!stale.ok && refusal?.kind === 'Superseded' && refusal.requested === 0n &&
      refusal.recorded === 1n && refusal.duringRepair === false, 'the stale open reply lost its epoch fields');
    value(await ask(worker, 'open', {name, epoch: 1n}));
    check(await resume(sourceGrant(worker)) === 1, 'a stale open changed the committed head');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function memory(prefix, name) {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?memory`, {type: 'module'});
  try {
    const open = () => ask(worker, 'open', {name, epoch: 1n}).then(value);
    check((await open()).storage === 'memory', 'the worker did not grant a memory store');
    const port = sourceGrant(worker);
    check(await resume(port) === 0, 'initial memory head');
    await apply(port, 1, false);
    value(await ask(worker, 'commit', {strict: true, bytes: new Uint8Array(4)}));
    value(await ask(worker, 'close'));
    await open();
    check(await resume(sourceGrant(worker)) === 1, 'reopening a memory grant lost its flushed head');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function maintenanceTrap(prefix, name, closed, seed = '') {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?trap${closed ? '&closed' : ''}&seed=${seed}`, {type: 'module'});
  const standing = reply => reply?.refusal?.kind === 'HostFailure' &&
    reply.refusal.reason.includes('maintenance trap at the file boundary');
  const settled = promise => Promise.race([promise, new Promise(resolve => setTimeout(resolve, 2000))]);
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const port = sourceGrant(worker);
    check(await resume(port) === 0, 'trap control head');
    const armed = event(worker, 'message', ({data}) => data.notice === 'armed');
    const applied = port.call('apply', {bytes: bytes(1, 1, false, false, 131072)});
    await armed;
    const queued = event(worker, 'message', ({data}) => data.queued !== undefined);
    const unread = lookup(port, 1);
    await queued;
    const barrier = ask(worker, 'commit', {strict: true, bytes: new Uint8Array(4)}).catch(() => undefined);
    worker.postMessage({op: 'trip'});
    if (closed) {
      const reply = await settled(barrier);
      check(standing(reply), 'a closed port stopped the standing failure sweep');
      port.end();
      await unread;
    } else {
      const reply = await settled(applied);
      check(reply?.ok && reply.value[2] === 0, 'the landed apply was answered HostFailure');
      check(standing(await settled(unread)), 'an unexecuted read lost the standing failure');
      check(standing(await settled(barrier)), 'an unexecuted barrier lost the standing failure');
    }
    const later = await ask(worker, 'commit', {strict: true, bytes: new Uint8Array(4)});
    check(standing(later), 'a later barrier lost the standing failure');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function uncertainCommit(prefix, name, seed = '') {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?uncertain&seed=${seed}`, {type: 'module'});
  try {
    const open = () => ask(worker, 'open', {name, epoch: 1n}).then(value);
    await open();
    const port = sourceGrant(worker);
    check(await resume(port) === 0, 'uncertain control head');
    value(await ask(worker, 'fail-append'));
    const reply = await wait(port.call('apply', {bytes: bytes(1, 1)}), 'uncertain apply');
    check(reply.unknown, 'the uncertain commit was answered as a definite outcome');
    check((await wait(port.call('resume', {source: 1}), 'ended source')).unknown, 'the uncertain commit left its grant alive');
    value(await ask(worker, 'close'));
    await open();
    check(await resume(sourceGrant(worker)) === 0, 'a refused append changed the recovered head');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

const options = freezeBytes => ({sliceBytes: 32768, freezeBytes, levelRatio: 8n, backpressureBytes: 8388608n});

export async function settledRetry(prefix, name, seed = '') {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?settle&seed=${seed}`, {type: 'module'});
  try {
    const firstSettle = event(worker, 'message', ({data}) => data.notice === 'first-settle', 4000);
    value(await ask(worker, 'open', {name, epoch: 1n, options: options(0n)}));
    const port = sourceGrant(worker);
    await resume(port);
    await firstSettle;
    await apply(port, 1);
    const refused = event(worker, 'message', ({data}) => data.refused === 1, 4000);
    value(await ask(worker, 'capacity', {limit: 8192}));
    await refused;
    const began = performance.now();
    const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
    // The fixture observes real timer requests and real module refusals.
    await pause(5400);
    const count = () => ask(worker, 'refusals').then(value);
    check(await count() === 2, 'a refused settle did not arm exactly one timed retry');
    await pause(5200);
    check(await count() === 2, 'a second settle refusal armed another retry');
    const rearmed = event(worker, 'message', ({data}) => data.refused === 3, 4000);
    check(await resume(port) === 1, 'refused maintenance changed the source head');
    await rearmed;
    value(await ask(worker, 'close'));
    return Math.round(performance.now() - began);
  } finally { worker.terminate(); }
}

export async function busyBarrier(prefix, name) {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?quota&cut`, {type: 'module'});
  try {
    const open = () => ask(worker, 'open', {name, epoch: 1n, options: options(8388608n)}).then(value);
    await open();
    const port = sourceGrant(worker);
    await resume(port);
    const accepted = async seq => {
      const reply = value(await port.call('apply', {bytes: bytes(seq, seq, false, false, 900000)}));
      check(reply[2] === 0, `relaxed apply ${seq} did not establish a prefix: ${reply}`);
    };
    await accepted(1);
    await accepted(2);
    value(await ask(worker, 'capacity', {limit: 3_300_000}));
    const pressure = event(worker, 'message', ({data}) => data.notice === 'pressure', 4000);
    const suffix = port.call('apply', {bytes: bytes(3, 3, false, false, 900000)});
    await pressure;
    const first = event(worker, 'message', ({data}) => data.barrierStep !== undefined, 4000);
    const barrier = ask(worker, 'commit', {strict: true, bytes: new Uint8Array(4)});
    worker.postMessage({op: 'retry-barrier'});
    const reply = await barrier;
    check(reply.ok, `the owner received the barrier's first ${reply.refusal?.kind}`);
    check((await first).data.barrierStep === 1, 'the real module did not defer its first barrier answer');
    value(await ask(worker, 'close'));
    await suffix;
    await open();
    check(await resume(sourceGrant(worker)) >= 2, 'the acknowledged relaxed prefix was lost behind the barrier');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function reclaim(prefix, name) {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?reclaim`, {type: 'module'});
  const oracle = new Worker(`${prefix}/store-only/worker.mjs`, {type: 'module'});
  try {
    value(await ask(worker, 'open', {name, epoch: 1n}));
    const port = sourceGrant(worker);
    await resume(port);
    await apply(port, 1);
    const hole = bytes(2, 1, true, true).subarray(0, 36);
    hole[20] = 3;
    hole[28] = 7;
    hole.set([0, 0, 0, 0, 0, 3, 0], 29);
    const drained = event(worker, 'message', ({data}) => data.notice === 'mark reached idle');
    const marked = value(await port.call('apply', {bytes: hole}));
    check(marked[2] === 0, `the source did not accept a hole mark: ${marked}`);
    const started = performance.now();
    const reads = Array.from({length: 128}, () => lookup(port, 1).then(reply => value(reply)[0]));
    check((await Promise.all(reads)).every(present => present === 0), 'a read saw a row hidden by the hole');
    check(await resume(port) === 2, 'reclaim advanced the source head');
    await drained;
    value(await ask(worker, 'close'));
    value(await ask(oracle, 'open', {name, epoch: 2n}));
    const job = Uint8Array.of(67, 1, 0, 0, 0, 1, 4, 0, 0, 0, 0, 0, 0, 0, 1);
    check(value(await ask(oracle, 'get', {bytes: job})) === null, 'reclaim left a durable job at rest');
    value(await ask(oracle, 'close'));
    return Math.round(performance.now() - started);
  } finally {
    worker.terminate();
    oracle.terminate();
  }
}
const lookup = (port, id) => {
  const key = Uint8Array.of(0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, id);
  return port.call('lookup', {collection: 1, key});
};

export function bytes(seq, id, strict = true, remove = false, size = 1) {
  const edit = remove
    ? [0,0,0,1, 1,0,0,0,0,0,0,0,id]
    : [0,0,0,1, 0,0,0,1, 0,0,0,0, 0,0,0,2, 1,0,0,0,0,0,0,0,id, 6,0,0,0,0];
  const result = new Uint8Array(29 + edit.length + (remove ? 0 : size));
  result.set([1,1, 0,0,0,1, 0,0,0,0,0,0,0,seq, 0, strict ? 0 : 1, 0,0,0,1,
    remove ? 1 : 0, 0,0,0,1]);
  const layout = new DataView(result.buffer);
  layout.setUint32(25, result.length - 29);
  result.set(edit, 29);
  if (!remove) {
    layout.setUint32(37, 18 + size);
    layout.setUint32(55, size);
    result.fill(id, 59);
  }
  return result;
}

async function apply(port, seq, strict = true, remove = false) {
  const reply = await wait(port.call('apply', {bytes: bytes(seq, seq - Number(remove), strict, remove)}), 'apply');
  const record = value(reply);
  check(record[0] === 1 && record[1] === 10 && record[2] === 0 && Number(new DataView(record.buffer).getBigUint64(3)) === seq,
    `apply ${seq} was not accepted exactly once: ${Array.from(record)}`);
}

export async function isolated(prefix, name) {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const worker = new Worker(`${prefix}/tests/collection-fixture?delay`, {type: 'module'});
  try {
    const open = async () => check(value(await ask(worker, 'open', {name, epoch: 1n})).storage === 'opfs', 'the grant did not open OPFS');
    await open();
    const old = sourceGrant(worker);
    check(await resume(old) === 0, 'initial head');
    const oldHeld = event(worker, 'message', ({data}) => data.notice === 'held');
    const owed = old.call('resume', {source: 1});
    await oldHeld;
    value(await ask(worker, 'commit', {bytes: new Uint8Array(4), strict: true}));
    value(await ask(worker, 'close'));
    check((await wait(owed, 'end of the old grant')).unknown, 'the old call did not become unknown');
    await open();
    const next = sourceGrant(worker);
    check(await resume(next) === 0, 'regranted head');
    const nextHeld = event(worker, 'message', ({data}) => data.notice === 'held');
    const pending = lookup(next, 1);
    await nextHeld;
    worker.postMessage({op: 'release-held'});
    const result = value(await wait(pending, 'new grant lookup'));
    check(result.length === 1 && result[0] === 0, 'a reply reached the wrong grant');
    value(await ask(worker, 'close'));
  } finally { worker.terminate(); }
}

export async function handover(prefix, name, cut = false) {
  const {sourceGrant} = await import(`${prefix}/collection-host/collection-worker.mjs`);
  const words = new EventTarget(), notices = new EventTarget(), workers = [];
  let visible = true, port, worker, allowClose, loss, entered;
  Object.defineProperty(document, 'visibilityState', {configurable: true, get: () => visible ? 'visible' : 'hidden'});
  document.hasFocus = () => visible;
  const signal = (type, shown = visible) => {
    visible = shown;
    document.dispatchEvent(new Event(type));
  };
  const start = () => {
    const real = worker = new Worker(`${prefix}/tests/collection-fixture?fail${cut ? '&cut' : ''}`, {type: 'module'});
    workers.push(real);
    const facade = {
      postMessage(message, transfer) {
        const send = () => real.postMessage(message, transfer);
        if (allowClose && message.op === 'close') {
          const gate = allowClose;
          allowClose = null;
          notices.dispatchEvent(new Event('closing'));
          gate.then(send);
        } else send();
      },
      terminate: () => real.terminate(),
      addEventListener: (...args) => real.addEventListener(...args),
      removeEventListener: (...args) => real.removeEventListener(...args),
    };
    real.addEventListener('message', event => {
      if (event.data.id !== undefined) facade.onmessage?.(event);
      if (event.data.loose) loss = event.data.loose;
      if (event.data.notice === 'held') notices.dispatchEvent(new Event('held'));
      if (event.data.ok && event.data.value === null) notices.dispatchEvent(new Event('barrier'));
    });
    real.addEventListener('error', error => {
      error.preventDefault();
      facade.onerror?.(error);
    });
    worker = facade;
    return facade;
  };
  const mine = owner(name, start, {opening: 1, closing: GUARD, silent: GUARD, grace: GUARD,
    change(word) {
      if (word.owned) {
        check(word.opened.storage === 'opfs', 'owner did not open OPFS');
        port = sourceGrant(worker);
      }
      words.dispatchEvent(new CustomEvent('grant', {detail: word}));
    }});
  const granted = () => event(words, 'grant', ({detail}) => detail.owned || (detail.refusal && detail.refusal.kind !== 'Busy')).then(({detail}) => {
    check(detail.owned, `owner refused ${detail.refusal?.kind}`);
  });
  try {
    await granted();
    check(await resume(port) === 0, 'fresh resume did not return head 0');
    await apply(port, 1);
    check(value(await wait(lookup(port, 1), 'lookup after put'))[0] === 1, 'lookup missed committed row');
    const hidden = event(notices, 'barrier');
    signal('visibilitychange', false);
    await hidden;
    signal('visibilitychange', true);
    check(await resume(port) === 1, 'resume after hide and return did not show head 1');
    if (cut) {
      allowClose = new Promise(resolve => { entered = resolve; });
      const closing = event(notices, 'closing');
      const yielded = event(words, 'grant', ({detail}) => !detail.owned);
      // A foreground peer asks a hidden owner to yield. The wrapper holds the posted close.
      signal('visibilitychange', false);
      const peer = new BroadcastChannel(`exact-store:${name}`);
      peer.postMessage('ask');
      peer.close();
      await closing;
      await apply(port, 2, false);
      entered();
      await yielded;
      check(loss === 1, 'file boundary did not discard a relaxed suffix');
      const reacquired = granted();
      signal('visibilitychange', true);
      await reacquired;
      const recovered = await resume(port);
      check(recovered === 1, 'resume did not show the head before the lost suffix');
      await apply(port, recovered + 1);
      check(await resume(port) === 2, 'acknowledgement hid the lost suffix');
    } else {
      const yielded = event(words, 'grant', ({detail}) => !detail.owned);
      signal('visibilitychange', false);
      const peer = new BroadcastChannel(`exact-store:${name}`);
      peer.postMessage('ask');
      peer.close();
      await yielded;
      const reacquired = granted();
      signal('visibilitychange', true);
      await reacquired;
      check(await resume(port) === 1, 'resume after yield and regrant did not show head 1');
      await apply(port, 2, true, true);
      check(value(await wait(lookup(port, 1), 'lookup after remove'))[0] === 0, 'lookup found removed row');
      const reopened = granted();
      // The worker error is the platform event the owner uses to end a dead grant.
      worker.postMessage({op: 'crash'});
      await reopened;
      check(await resume(port) === 2, 'resume after worker death did not show head 2');
      const pending = lookup(port, 1);
      signal('freeze');
      check((await wait(pending, 'owner termination')).unknown, 'owner termination did not end its source grant');
    }
  } finally {
    entered?.();
    await mine.end();
    for (const each of workers) each.terminate();
  }
}
