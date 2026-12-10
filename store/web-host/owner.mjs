// One page owns the store and yields it (INTERFACE.md, "The owner in the page";
// LLP 1172.026.004.001 §1). A page loads this between itself and the store's worker.
const notOwner = () => Promise.resolve({ok: false, refusal: {kind: 'NotOwner'}});

export function owner(name, start, {epoch = 1n, options, grace = 30000, closing = 1000, opening = 2000, silent = 10000, change = () => {}} = {}) {
  const title = `exact-store:${name}`, channel = new BroadcastChannel(title), pending = new Map(), waits = new Map();
  // `state` is none, asking (a request for the lock is pending), opening, owned, yielding or
  // destroying. `memory`: the store is the worker's own. `over`: the page ended the owner.
  // `loose`: the last relaxed commit no strict commit is known to cover. `failures`: the opens
  // in a row that gave no answer. `left`: the yield or the destroy in flight, or the last.
  let state = 'none', worker, serial = 0, asking, release, memory = false, hidden, left, over = false, loose = 0, failures = 0;
  const visible = () => document.visibilityState !== 'hidden';
  // A hidden page has no focus, whatever `hasFocus()` reads while it is being hidden.
  const focused = () => visible() && document.hasFocus();
  // A throw of `change` is the page's to see, reported or else thrown from a timer; the owner goes on.
  const tell = word => { try { change(word); } catch (error) { try { reportError(error); } catch { setTimeout(() => { throw error; }); } } };
  // Every wait is the owner's to end: a grant and a grant's end wake them all, with no value.
  const sleep = (ms, value) => new Promise(resolve => {
    const id = setTimeout(() => (waits.delete(id), resolve(value)), ms);
    waits.set(id, resolve);
  });
  const wake = () => waits.forEach((resolve, id) => (clearTimeout(id), waits.delete(id), resolve()));
  const doubled = ms => ms * 2 ** Math.min(failures, 6);

  // A message that cannot be cloned throws here, with nothing posted and no reply owed.
  const post = (message, transfer = [], id = message.id = ++serial) => {
    worker.postMessage(message, transfer);
    return new Promise(resolve => pending.set(id, reply => (pending.delete(id), resolve(reply))));
  };
  // A strict commit answered `ok` covers every relaxed commit posted before it.
  const covers = (reply, at = serial) => reply.then(answer => (answer.ok && loose < at && (loose = 0), answer));
  function begin() {
    const mine = worker = start();
    mine.onmessage = ({data}) => pending.get(data.id)?.(data);
    // A worker that fails is ended. A destroy goes on from the reply it was owed.
    mine.onerror = event => worker === mine && (state === 'destroying' ? stop() : fail(`the worker failed: ${event.message}`));
  }
  // The worker's end: every reply still owed is unknown, never a refusal, and every wait woken.
  function stop() {
    worker?.terminate();
    worker = undefined;
    for (const resolve of [...pending.values()]) resolve({unknown: true});
    wake();
  }
  // The one end of a request, an open or a grant, from any state: the request is given up,
  // the worker ended, every wait woken and the lock released. The page is told last, once,
  // with `unflushed` where a relaxed commit it posted is behind no strict commit that took.
  function lose(refusal) {
    const word = (refusal || state === 'owned' || state === 'yielding' || state === 'destroying') && {owned: false, ...(refusal && {refusal}), ...(loose && {unflushed: true})};
    clearTimeout(hidden);
    asking?.abort();
    stop();
    state = 'none';
    memory = false;
    loose = 0;
    release?.();
    release = undefined;
    if (word) tell(word);
  }
  // An open with no answer, a grant that threw, or a worker that failed: given up, as the
  // host's failure where no grant stood, and asked for again after `opening`. Each in a row
  // doubles that wait and the bound on the next reply, so a slow open is met and a dead one left.
  function fail(reason) {
    lose(state === 'opening' && {kind: 'HostFailure', reason});
    sleep(doubled(opening), true).then(due => due && ask());
    failures++;
  }
  // An `open` or a `destroy`, sent under the lock. One answered `Busy` is sent again 50 ms
  // later while `opening` has not passed, so `opening / 50` times in all at the most: the
  // lease of a worker that ended can lag its lock. One with no reply in `silent` ms is unknown.
  async function sends(message) {
    const mine = worker, until = performance.now() + opening;
    let reply;
    do reply = await Promise.race([post({...message}), sleep(doubled(silent), {unknown: true})]);
    while (reply.refusal?.kind === 'Busy' && (await sleep(50), worker === mine && performance.now() < until));
    return reply;
  }

  // A grant: the lock is held from before the open until `release`, whatever this awaits.
  async function granted() {
    state = 'opening';
    begin();
    const mine = worker, reply = await sends({op: 'open', name, epoch, options});
    if (worker !== mine) return;
    if (reply.unknown) return fail(`the worker's open did not reply in ${doubled(silent)} ms`);
    failures = 0;
    // Given up as `Busy`, the grant is asked for again at once: the lock's queue is the
    // backoff. Any other refusal is the store's answer, and waits for the page's next signal.
    if (!reply.ok) return void (lose(reply.refusal), reply.refusal.kind === 'Busy' && ask());
    state = 'owned';
    wake();
    if ((memory = reply.value.storage === 'memory')) release();
    tell({owned: true, opened: reply.value});
    say();
    if (!visible()) hide();
  }
  // The channel says what a page is to the store now, and nothing heard is kept. A page that waits
  // posts `ask` with the focus and `seen` without it; an owner yields to `ask` unless it has the focus
  // and to `seen` only when hidden, and posts `owned` without the focus, which a page that waits answers.
  const say = () => state === 'asking' ? visible() && channel.postMessage(focused() ? 'ask' : 'seen') : state === 'owned' && !memory && !focused() && channel.postMessage('owned');
  channel.onmessage = ({data}) => data === 'owned' ? state === 'asking' && say() : (data === 'ask' ? focused() : visible()) || yields();
  // A page that can be seen and has no store asks: one request for the lock.
  function ask() {
    if (!visible() || over) return;
    clearTimeout(hidden);
    if (state === 'none') {
      state = 'asking';
      const request = asking = new AbortController();
      navigator.locks.request(title, {signal: request.signal}, () => request === asking && state === 'asking' && new Promise(resolve => {
        release = resolve;
        granted().catch(error => fail(`the grant threw: ${error}`));
      })).catch(() => {});
    }
    say();
  }
  // The barrier: an empty strict commit, which flushes the relaxed batches a close would not. One not posted did not take.
  const barrier = () => { try { return covers(post({op: 'commit', bytes: new Uint8Array(4), strict: true})).then(({ok}) => ok); } catch { return Promise.resolve(false); } };
  // A yield: the barrier, the close behind its `ok`, and the lock's release; the worker is
  // ended where the barrier is refused or the two have not replied within `closing`.
  function yields() {
    if (state !== 'owned' || memory) return left;
    state = 'yielding';
    return left = Promise.race([barrier().then(took => took && post({op: 'close'})), sleep(closing)]).then(() => {
      if (state !== 'yielding') return;
      lose();
      ask();
    });
  }
  // Hidden, an owner posts the barrier at once and keeps the store for the one grace, which
  // yields only a page that still cannot be seen; a page with no store gives up its request.
  function hide() {
    if (state === 'asking') lose();
    else if (state === 'owned' && !memory) clearTimeout(hidden), hidden = (barrier(), setTimeout(() => visible() || yields(), grace));
  }
  // At `pagehide` and `freeze` no reply can be waited for: the worker ends and the lock goes.
  const leave = () => memory || lose();
  const heard = [[document, 'visibilitychange', () => visible() ? ask() : (hide(), say())], [document, 'freeze', leave], [document, 'resume', ask],
    [window, 'pagehide', leave], [window, 'pageshow', ask], [window, 'focus', ask], [window, 'blur', say]];
  for (const [target, type, listener] of heard) target.addEventListener(type, listener);
  function finish() {
    for (const [target, type, listener] of heard) target.removeEventListener(type, listener);
    channel.close();
    over = true;
    lose();
  }
  // Close, then destroy by name, with the lock held throughout: no open falls between. A
  // close that is refused, or has no reply within `closing`, ends the worker, and the
  // destroy is a new worker's, and one that does not start is the host's failure. A memory store
  // ends with its worker: nothing is posted. The owner is ended, and the page told, before the reply.
  async function destroys() {
    if (memory) return finish(), {ok: true, value: null};
    state = 'destroying';
    try {
      if (!(await Promise.race([post({op: 'close'}), sleep(closing)]))?.ok && state === 'destroying') (stop(), begin());
      const reply = state === 'destroying' && await sends({op: 'destroy', name});
      return state === 'destroying' ? reply : {unknown: true};
    } catch (error) { return {ok: false, refusal: {kind: 'HostFailure', reason: `the destroy threw: ${error}`}}; } finally { finish(); }
  }
  ask();
  return {
    call(op, fields = {}) {
      if (state !== 'owned' || op === 'open' || op === 'close' || op === 'destroy') return notOwner();
      if (fields === null || typeof fields !== 'object' || Object.hasOwn(fields, 'op') || Object.hasOwn(fields, 'id')) {
        return Promise.resolve({ok: false, refusal: {kind: 'HostFailure', reason: 'the request fields may not set reserved envelope fields op or id'}});
      }
      const message = {...fields, op};
      let reply;
      try { reply = post(message, message.bytes ? [message.bytes.buffer] : []); } catch (error) { return Promise.resolve({ok: false, refusal: {kind: 'HostFailure', reason: `the request was not posted: ${error}`}}); }
      if (message.op === 'commit' && !message.strict) loose = serial;
      return message.op === 'commit' && message.strict ? covers(reply) : reply;
    },
    destroy: () => state === 'owned' ? left = destroys() : notOwner(),
    // Waits for the yield or the destroy in flight, and ends a memory store's worker too.
    end: () => (over = true, memory = false, Promise.resolve(yields()).finally(finish).then(() => {})),
  };
}
