// The cases of the calls a worker makes with no request behind them (INTERFACE.md): a pool
// step one of them is refused, a store left alone, and a read that does not wait for them.
// They take the page's helpers from `browser-cases.mjs`, which runs them with its other
// cases of the pace.
// An allowance that holds a strict commit of one row in a new store and not a second, which
// is 17,400 to 21,700 bytes, and a fall that leaves it under that store's freeze and over
// what a store needs for one row, which is one of 5,700 to 9,800 bytes from 19,000.
const ROOM = 19000, DROP = 7500;
export function ownCases({worker, open, batch, edits, contents, keyFor, get, range, drained, settle, summary, units}) {
  const letters = log => log.map(([letter]) => letter).join('');
  // Every case here holds the worker's rest before its open and says when it passes, so
  // none depends on how soon the page's next request arrives. This lets 250 ms pass with
  // no request and waits, in polls, until the calls of the store left alone have ended:
  // the last left it no other, and two polls saw none. It stops at more than `most` calls.
  async function leftAlone(store, most = Infinity, limit = 20000, ms = 250) {
    const {armed, ran} = await store.call('rest', {ms});
    let calls = 0, log = '', files;
    for (let polls = 0, quiet = 0; ran && quiet < 2 && calls <= most; polls++) {
      if (polls > limit) throw Error(`a store left alone still made calls after ${limit} polls: ${summary(log)}`);
      const state = await store.call('pace');
      const made = state.log.filter(([letter]) => letter === 's' || letter === 'm').length;
      // Once its calls have ended, a store left alone makes no file call.
      if (quiet && state.files !== files) throw Error(`a store left alone made a file call after its last call: ${summary(log)}`);
      [calls, log, files] = [calls + made, log + letters(state.log), state.files];
      quiet = made || state.going ? 0 : quiet + 1;
      if (made) await new Promise(resolve => setTimeout(resolve, 1));
    }
    return {armed, ran, calls, log, files};
  }

  // A pool step refused in a call of the worker's own (INTERFACE.md): the commit behind it is
  // served after the allowance is read again, and its reply carries the refusal. The seed
  // refuses the step of the first such call as full; the read is the browser's own.
  async function stepRefused(name, seed) {
    const store = worker(seed);
    const put = at => store.send('commit', {bytes: batch(edits(at, 100, contents(3))), strict: true});
    try {
      // The first commit must incur the pool step. Keep idle work and a stale
      // allowance from consuming that step while the page queues the commits.
      await store.call('rest');
      await store.call('clock', {add: 0});
      await open(store, name);
      await store.call('pace');
      // A store just opened is charged from its first commit, so a call follows its reply.
      const replies = await Promise.all([put(0), put(100)]);
      const log = (await drained(store)).map(([letter]) => letter).join('');
      if (!replies.every(reply => reply.ok)) throw Error('a commit beside a refused pool step was refused');
      if (!/^c[me]*mp/.test(log)) throw Error(`no pool step of the worker's own call was refused: ${log}`);
      if (replies[1].preparation?.kind !== 'Full') throw Error('the reply behind a refused pool step did not carry it');
      if (!/pe+c/.test(log)) throw Error(`a commit behind a refused pool step reserved against the allowance read before it: ${log}`);
      await store.call('close');
      return log.replace(/[ms]/g, '').length;
    } finally { store.stop(); }
  }

  // A store left alone settles (INTERFACE.md). A burst whose batches are each posted a few
  // milliseconds after the last was answered is not left alone: it writes what it writes on
  // a worker that never settles. After it, with no request from the page, the worker makes
  // the calls a page's `maintain` to idle makes on that other worker, and owes nothing.
  async function alone(name, seed) {
    const burst = async store => {
      await store.call('rest');
      await open(store, `${name}-${store === left ? 'left' : 'never'}`);
      await store.call('pace');
      for (let at = 0; at < 16000; at += 100) {
        const reply = await store.send('commit', {bytes: batch(edits(at, 100, contents(5))), strict: true});
        if (!reply.ok) throw Error(`a commit of a burst was refused: ${reply.refusal.kind}`);
        // Five milliseconds pass with no request, and the worker's calls of that pause end.
        await store.call('rest', {ms: 5});
        await drained(store).then(log => wrote.set(store, (wrote.get(store) ?? 0) + log.reduce((sum, [, bytes]) => sum + bytes, 0)));
      }
      return wrote.get(store);
    };
    const wrote = new Map();
    const left = worker(seed), never = worker('rest-never');
    try {
      const [paused, alike] = [await burst(left), await burst(never)];
      if (paused > alike) throw Error(`a burst wrote ${paused} bytes for its pauses, and ${alike} without`);
      // Nothing is posted to the store until its own calls have ended.
      const {calls: own} = await leftAlone(left);
      const {disk} = await left.call('space');
      const [after, page] = [await settle(left, 'a settled store owed work'), await settle(never, 'a burst never settled', 100000)];
      if (after.steps !== 1 || own !== page.steps) {
        throw Error(`a store left alone made ${own} calls and then owed ${after.steps - 1}, where a page's maintenance made ${page.steps}`);
      }
      if ((await never.call('space')).disk !== disk) throw Error('a store left alone settled to other bytes');
      await left.call('close');
      await never.call('close');
      return {wrote: paused, own, disk: Number(disk)};
    } finally { left.stop(); never.stop(); }
  }

  // A request that arrives while a store left alone settles waits for at most the call
  // under way: no call is made between a read's arrival and its answer, and the calls go on
  // after it.
  async function aloneRead(name, seed) {
    const store = worker(seed);
    const put = (at, count) => store.call('commit', {bytes: batch(edits(at, count, contents(9))), strict: true});
    try {
      // A slice is a unit, and the second commit leaves a store at rest a flush of some 870
      // calls that no debt asks for.
      await store.call('rest');
      await open(store, name, 1n, {sliceBytes: 4096, freezeBytes: 256n, levelRatio: 8n, backpressureBytes: 8n << 20n});
      // The worker's clock is stopped, so that it waits for no allowance read between calls.
      await store.call('clock', {add: 0});
      await put(0, 6400);
      await drained(store);
      await put(6400, 3000);
      let log = '';
      const read = async () => log += (await store.call('pace')).log.map(([letter]) => letter).join('').replace(/e/g, '');
      // The rest passes and the read is posted behind it, in one turn of the page: the
      // worker has made the first call of a store left alone when the read arrives.
      const [{ran}] = await Promise.all([store.call('rest', {ms: 250, now: true}), get(store, keyFor(1))]);
      if (!ran) throw Error('no rest was armed behind a commit of a store at rest');
      // The calls begin again when the rest has passed behind the read.
      await store.call('rest', {ms: 250});
      for (let i = 0; i < 100 && !/gss/.test(log); i++) {
        await new Promise(resolve => setTimeout(resolve, 10));
        await read();
      }
      const short = log.replace(/([ms])\1*/g, run => `${run[0]}${run.length}`);
      if (/a[ms]+g/.test(log)) throw Error(`a read waited for a store left alone: ${short}`);
      // Two calls at least after the read: one alone is the call of a store that owes nothing.
      if (!/s+agss+$/.test(log)) throw Error(`a read did not arrive while a store left alone settled: ${short}`);
      await store.call('close');
      return {before: log.indexOf('a') - log.indexOf('s'), after: log.length - log.indexOf('g') - 1};
    } finally { store.stop(); }
  }

  // The allowance under a burst of commits alone (INTERFACE.md, "File 0 is the lease"), on
  // an origin and a clock the page sets. The store asks the worker for its figure where its
  // own refuses, so a burst reserves against what the worker read last. Here that figure is
  // the origin's raised quota, read a second after the open; the origin's other storage
  // then takes the room back and more, and a second later the burst is posted whole. The
  // worker reads again before the call of its own that follows the first commit: the
  // commits behind it are refused with no file call, where a worker that read nothing wrote
  // into an origin that had no room and stopped the handle. A freeze the allowance does not
  // hold is then answered full and changes no file, the handle answers, and a quota raised
  // before a call of the worker's own was refused is read after it, before the next commit.
  async function fallen(name, seed) {
    const store = worker(seed);
    const put = at => store.send('commit', {bytes: batch(edits(at, 1, contents(7))), strict: true});
    const met = async reason => {
      if (await store.call('quota')) throw Error(`a call the store admitted met the quota ${reason}`);
    };
    try {
      const limit = ROOM + units;
      await store.call('quota', {limit});
      await store.call('clock', {add: 0});
      await open(store, name);
      await store.call('quota', {limit: 4 * limit});
      await store.call('clock', {add: 1000});
      await get(store, keyFor(0));
      const {allowance} = await store.call('reads', {held: true});
      if (allowance !== BigInt(4 * limit - units)) throw Error('the raised quota was not read before the burst');
      await store.call('pace');
      // The fall, a second on the worker's clock, and the burst, posted whole.
      const fall = [store.call('quota', {other: 3 * limit + DROP}), store.call('clock', {add: 1000})];
      const replies = await Promise.all(Array.from({length: 24}, (_, at) => put(at)));
      await Promise.all(fall);
      const {log, overlap} = await store.call('pace');
      const letters = log.map(([letter]) => letter).join('');
      const {started} = await store.call('reads');
      const kinds = replies.map(reply => reply.ok ? 'ok' : reply.refusal.kind);
      const refused = kinds.filter(kind => kind !== 'ok').length;
      if (kinds[0] !== 'ok') throw Error(`the burst's first commit was refused: ${kinds[0]}`);
      if (!/^qce?[ms]/.test(letters)) throw Error(`no call of the worker's own followed the burst's first commit: ${letters}`);
      await met(`the origin lowered under a burst: ${letters} ${kinds}`);
      if (!refused || kinds.some(kind => kind !== 'ok' && kind !== 'Busy' && kind !== 'Full')) throw Error(`a burst over a fallen allowance was answered ${kinds}`);
      // Reads no refusal asked for: one, for the second the worker's clock moved.
      if (started - refused !== 1) throw Error(`the worker read its allowance ${started - refused} times in a second of a burst: ${letters}`);
      if (overlap) throw Error(`${overlap} commits were served with an allowance read under way`);
      const frozen = await store.send('maintain', {count: true});
      const {write, truncate, flush} = frozen.counts.calls;
      if (frozen.refusal?.kind !== 'Full' || write || truncate || flush) {
        throw Error(`a freeze the allowance does not hold was answered ${frozen.refusal?.kind ?? frozen.value} with ${write ?? 0} writes`);
      }
      // The quota rises, and the read that follows is the last request: its reply reads
      // nothing, the clock being where the last read left it. Left alone, the worker makes
      // the call itself, is refused against the figure it holds, and reads.
      await store.call('quota', {limit: 8 * limit});
      await store.call('pace');
      if ((await get(store, keyFor(0)))?.[0] !== 7) throw Error('the handle did not answer a read after a freeze was refused');
      for (let own = 0, waited = 0; !own; waited++) {
        if (waited > 100) throw Error('a store left alone under a refused freeze made no call');
        await new Promise(resolve => setTimeout(resolve, 50));
        own = (await store.call('pace')).log.filter(([letter]) => letter === 's' || letter === 'm').length;
      }
      const again = await put(1);
      if (!again.ok) throw Error(`a raised quota was not read after a call of the worker's own was refused: ${again.refusal.kind}`);
      await met('after it was raised');
      await store.call('close');
      return {reads: started, refused};
    } finally { store.stop(); }
  }

  // The same read with the browser's own estimate and clock. A store is left alone more
  // than a second after its open: a commit's reply begins no read, and the worker reads
  // once before the call it makes when its rest has passed.
  async function ownRead(name) {
    const store = worker('none');
    const wait = time => new Promise(resolve => setTimeout(resolve, time));
    try {
      await store.call('rest');
      await open(store, name);
      // The call of a store left alone after its open leaves it at rest.
      await leftAlone(store);
      await wait(1500);
      await store.call('reads');
      const reply = await store.send('commit', {bytes: batch(edits(0, 1, contents(7))), strict: true});
      const after = (await store.call('reads')).started;
      await leftAlone(store);
      const {started} = await store.call('reads');
      if (!reply.ok || after || started !== 1) throw Error(`a store left alone a second after its open began ${after} and ${started} allowance reads`);
      if ((await get(store, keyFor(0)))?.[0] !== 7) throw Error('the handle did not answer a read after its own allowance read');
      await store.call('close');
      return started;
    } finally { store.stop(); }
  }

  // A pool step refused for room in the worker's own calls (INTERFACE.md). The origin has
  // no room for a pool file's unit, so a flush waits for a file that every hand-out is
  // refused. A call whose pool step is refused is the worker's last until a request: two
  // at most follow a commit, one that empties the pool file a refused hand-out chose and
  // one refused its unit; no rest is armed behind them; and behind a read the store left
  // alone makes two at most and then no file call. With room again the store settles,
  // and a request served behind a refused call arms the rest again.
  async function outOfRoom(name, seed) {
    const store = worker(seed);
    const put = at => store.send('commit', {bytes: batch(edits(at, 100, contents(4))), strict: true});
    try {
      await store.call('rest');
      await open(store, name);
      await store.call('pace');
      await store.call('arm');
      // 6,400 rows pass the 2 MiB of records at which a store at rest is charged.
      const replies = await Promise.all(Array.from({length: 64}, (_, at) => put(at * 100)));
      if (!replies.every(reply => reply.ok)) throw Error('a commit on an origin with no room for a pool file was refused');
      const log = letters(await drained(store));
      const behind = Math.max(...log.split('c').map(calls => calls.replace(/[^ms]/g, '').length));
      if (!log.includes('p')) throw Error(`no pool step was refused: ${summary(log)}`);
      if (behind > 2) throw Error(`a commit on an origin with no room was followed by ${behind} calls of the worker's own: ${summary(log)}`);
      if ((await store.call('rest', {ms: 250})).armed) throw Error(`a rest was armed behind a refused call of the worker's own: ${summary(log)}`);
      let files = 0;
      for (const turn of [1, 2]) {
        await get(store, keyFor(0));
        const alone = await leftAlone(store, 2);
        if (!alone.ran) throw Error('no rest was armed behind a read');
        if (alone.calls < 1 || alone.calls > 2) throw Error(`a store left alone on an origin with no room made ${alone.calls} calls at turn ${turn}: ${summary(alone.log)}`);
        if ((await store.call('rest', {ms: 250})).armed) throw Error(`a rest was armed behind a refused call of a store left alone: ${summary(alone.log)}`);
        files = alone.files;
      }
      // The origin refuses two hand-outs more and then has room: one behind the page's own
      // call, which lets the worker's calls go on, and one behind the first of two commits
      // posted together. The second waits while that call is refused and is served behind
      // it, and its own calls are accepted: a rest is armed behind it.
      await store.send('maintain');
      await store.call('arm', {after: 2});
      const last = await Promise.all([put(6400), put(6500)]);
      if (!last.every(reply => reply.ok)) throw Error('a commit was refused once the origin had room');
      const tail = letters(await drained(store));
      if (!/cp?e*m+pe*ce*m/.test(tail)) throw Error(`no call was refused while a commit waited: ${summary(tail)}`);
      const settled = await leftAlone(store);
      if (!settled.ran) throw Error(`no rest was armed behind a commit served after a refused call: ${summary(tail)}`);
      const after = await settle(store, 'a store whose origin had room again owed work');
      if (after.steps !== 1) throw Error(`a store left alone once its origin had room owed ${after.steps - 1} calls after ${settled.calls}`);
      if ((await range(store, 6601)).length !== 6600) throw Error('rows after an origin had no room');
      await store.call('close');
      return {behind, files, settled: settled.calls};
    } finally { store.stop(); }
  }

  // A commit refused for its own size (INTERFACE.md): a store at rest whose logs hold half
  // of the bound on records, sent a batch of more than the other half by a caller that
  // posts no maintenance and sends it again as soon as it is answered. It is charged with
  // what the logs hold and its own share, so the worker's calls make its room, and the
  // worker serves it again behind them: one send, where a worker that tries no refused
  // commit again needs two and a module that owes nothing for it more.
  async function ownSize(name, seed) {
    const store = worker(seed);
    const put = (at, count) => store.send('commit', {bytes: batch(edits(at, count, contents(3))), strict: false});
    try {
      await store.call('rest');
      await open(store, name);
      await store.call('pace');
      // A store just opened is at rest once a call of its own has owed nothing.
      await leftAlone(store);
      const filled = await Promise.all(Array.from({length: 45}, (_, at) => put(at * 100, 100)));
      if (!filled.every(reply => reply.ok)) throw Error('a commit under half of the bound was refused');
      if ((await drained(store)).some(([letter]) => letter === 'm')) throw Error('a store at rest under two thirds of a bound was charged');
      for (let sent = 1; ; sent++) {
        const reply = await put(4500, 4600);
        if (reply.ok && sent > 1 || sent > 8) throw Error(`a commit refused for its own size was sent ${sent} times`);
        if (reply.ok) {
          if ((await range(store, 9101)).length !== 9100) throw Error('rows after a commit refused for its own size');
          await store.call('close');
          return sent;
        }
        if (reply.refusal.kind !== 'Busy') throw Error(`a commit over half of the bound was refused: ${reply.refusal.kind}`);
      }
    } finally { store.stop(); }
  }

  // A slow estimate (INTERFACE.md), on an origin and a clock the page sets: one that takes
  // two seconds of the worker's clock is awaited once before the calls of a debt, since
  // the read is stamped when it completes; stamped when it began, it preceded every call.
  async function slowRead(name, seed) {
    const store = worker(seed);
    try {
      await store.call('rest');
      await store.call('quota', {limit: 1 << 30});
      await store.call('clock', {add: 0});
      await open(store, name, 1n, {sliceBytes: 4096, freezeBytes: 256n, levelRatio: 8n, backpressureBytes: 8n << 20n});
      await store.call('clock', {add: 1000});
      await store.call('pace');
      const reply = await store.send('commit', {bytes: batch(edits(0, 6400, contents(6))), strict: true});
      if (!reply.ok) throw Error(`a commit before a slow estimate was refused: ${reply.refusal.kind}`);
      const log = letters(await drained(store));
      const [calls, reads] = [log.replace(/[^m]/g, '').length, log.replace(/[^e]/g, '').length];
      if (calls < 100) throw Error(`calls floor: a debt of ${calls} calls: ${summary(log)}`);
      if (reads !== 1) throw Error(`the worker awaited ${reads} allowance reads in the ${calls} calls of one debt`);
      await store.call('close');
      return {calls, reads};
    } finally { store.stop(); }
  }

  // The instrument's own seed: a worker that never answers a request fails the case that
  // waits for it, with what was pending and what it answered last.
  async function unanswered() {
    const store = worker('none', 300);
    try {
      await store.call('rest');
      await store.call('mute');
    } finally { store.stop(); }
  }

  const small = {sliceBytes: 4096, freezeBytes: 256n, levelRatio: 8n, backpressureBytes: 8n << 20n};
  // The origin's other storage as the page sets it, a second on the worker's clock and a
  // read, behind whose reply the worker reads its estimate: its figure is then the origin's.
  async function origin(store, other) {
    await store.call('quota', {other});
    await store.call('clock', {add: 1000});
    await get(store, keyFor(0));
    await store.call('pace');
    return (await store.call('reads', {held: true})).allowance;
  }

  // The allowance falls between two commits under what the next freeze needs (LLP
  // 1172.026.004 §5), on an origin and a clock the page sets. A store at rest takes a
  // commit that leaves a freeze owed and no call of the worker's own; the origin's other
  // storage then takes all the room, and the worker reads that. The store asks before its
  // freeze: the freeze does not begin, no file call is made, the handle reads its row, a
  // commit is refused with no file call, and with the room back the next call freezes.
  async function fallenFreeze(name, seed) {
    const store = worker(seed);
    const put = at => store.send('commit', {bytes: batch(edits(at, 1, contents(7))), strict: true});
    try {
      await store.call('rest');
      await store.call('quota', {limit: 1 << 24});
      await store.call('clock', {add: 0});
      await open(store, name, 1n, small);
      await leftAlone(store);
      await store.call('pace');
      const first = await put(0);
      const charged = letters((await store.call('pace')).log);
      if (!first.ok || /[ms]/.test(charged)) throw Error(`a commit of a store at rest was answered ${first.refusal?.kind} with the calls ${charged}`);
      if (await origin(store, 1 << 24) !== 0n) throw Error('the worker did not read the fall of its origin');
      const frozen = await store.send('maintain', {count: true});
      const {write, truncate, flush} = frozen.counts.calls, met = await store.call('quota');
      if (frozen.refusal?.kind !== 'Full' || write || truncate || flush || met) {
        throw Error(`a freeze under an allowance that fell between two commits was answered ${frozen.refusal?.kind ?? frozen.value} with ${write ?? 0} writes, ${met} refused by the origin`);
      }
      if ((await get(store, keyFor(0)))?.[0] !== 7) throw Error('the handle did not read its row after a freeze that did not begin');
      const second = await put(1);
      if (second.ok || !['Full', 'Busy'].includes(second.refusal.kind) || await store.call('quota')) throw Error(`a commit under a fallen allowance was answered ${second.refusal?.kind ?? 'ok'}`);
      if (await origin(store, 1) === 0n) throw Error('the worker did not read the room that returned');
      const again = await store.send('maintain', {count: true});
      if (again.value !== true || !again.counts.calls.write) throw Error(`with the allowance back the next call answered ${again.refusal?.kind ?? again.value} and froze nothing`);
      await settle(store, 'a store whose allowance returned owed work');
      const third = await put(1);
      if (!third.ok || (await range(store, 3)).length !== 2 || await store.call('quota')) throw Error('a commit after the allowance returned');
      await store.call('close');
      return second.refusal.kind;
    } finally { store.stop(); }
  }

  // The worker's calls begin at an open's reply where the recovered logs are past two
  // thirds of a bound (INTERFACE.md). A worker that makes no call of its own fills the
  // logs to nine tenths of the bound on records, 82 relaxed batches of 100 rows, and
  // closes. The next worker opens with its rest held and no request posted: its calls
  // begin behind the open's reply and write the logs into a run. A commit posted with an
  // open is served before those calls, as it was. Once settled, the store is opened a
  // third time, and that open is followed by no call and no file call.
  async function opened(name, seed) {
    const stores = [worker('debt-none'), worker(seed), worker(seed), worker('none')];
    const [filler, store, beside, settled] = stores;
    const fill = async name => {
      await filler.call('rest');
      await open(filler, name);
      for (let at = 0; at < 8200; at += 100) {
        const reply = await filler.send('commit', {bytes: batch(edits(at, 100, contents(2))), strict: false});
        if (!reply.ok) throw Error(`a commit under nine tenths of the bound was refused: ${reply.refusal.kind}`);
      }
      await filler.call('close');
    };
    try {
      await fill(name);
      await store.call('rest');
      await store.call('pace');
      await open(store, name);
      const log = await drained(store);
      const [calls, wrote] = [letters(log).replace(/[^m]/g, '').length, log.reduce((sum, [, bytes]) => sum + bytes, 0)];
      if (!calls) throw Error(`no call of the worker's own followed an open over logs at nine tenths of a bound: ${summary(letters(log))}`);
      // 8,200 rows of 346 bytes are 2.8 MB: the calls wrote them into a run with no rest.
      if (wrote < 2_500_000 || (await store.call('rest', {ms: 0})).ran) throw Error(`${calls} calls behind an open wrote ${wrote} bytes`);
      await fill(`${name}-commit`);
      await beside.call('rest');
      await beside.call('pace', {replies: true});
      const [, put] = await Promise.all([open(beside, `${name}-commit`), beside.send('commit', {bytes: batch(edits(8200, 1, contents(2))), strict: true})]);
      // Both replies must precede maintenance. Observe the posts in the
      // worker because the page may resume after all the calls have finished.
      const order = letters(await drained(beside)).replace(/e/g, '');
      if (!put.ok || !/^rcrm/.test(order)) throw Error(`a commit posted with an open waited for the open's calls or was refused: ${put.refusal?.kind ?? summary(order)}`);
      // Left alone, the first store settles; opened again, it is followed by nothing.
      await leftAlone(store);
      await store.call('close');
      await settled.call('rest');
      await settled.call('pace');
      await open(settled, name);
      const idle = await drained(settled), {files} = await settled.call('pace');
      await new Promise(resolve => setTimeout(resolve, 50));
      const later = await settled.call('pace');
      const made = letters([...idle, ...later.log]).replace(/[^ms]/g, '');
      if (made || later.files !== files) throw Error(`an open of a settled store was followed by the calls ${made} and ${later.files - files} file calls`);
      if ((await range(settled, 8201)).length !== 8200) throw Error('rows after an open over logs at nine tenths of a bound');
      await settled.call('close');
      await beside.call('close');
      return {calls, wrote};
    } finally { for (const each of stores) each.stop(); }
  }

  // One more try behind a refused call (INTERFACE.md), on an origin and a clock the page
  // sets. A store at rest takes a commit that leaves a freeze owed; the origin loses its
  // room; the rest passes, and the worker's call is refused its freeze. No rest is armed
  // behind it, and one timer of 5 s is. Where the room `returns` before it fires, the
  // store settles behind it with no request. Where it does not, the worker makes exactly
  // one call more, which is refused, and arms nothing behind it.
  async function retried(name, seed, returns) {
    const store = worker(seed);
    try {
      await store.call('rest');
      await store.call('quota', {limit: 1 << 24});
      await store.call('clock', {add: 0});
      await open(store, name, 1n, small);
      await leftAlone(store);
      const first = await store.send('commit', {bytes: batch(edits(0, 1, contents(7))), strict: true});
      if (!first.ok) throw Error(`a commit of a store at rest was refused: ${first.refusal.kind}`);
      if (await origin(store, 1 << 24) !== 0n) throw Error('the worker did not read the fall of its origin');
      const refused = await leftAlone(store, 1);
      const behind = await store.call('rest', {ms: 250});
      if (refused.calls !== 1 || behind.armed) throw Error(`a store left alone on an origin with no room made ${refused.calls} calls and armed a rest: ${behind.armed}`);
      if (!behind.retry) throw Error('no retry was armed behind a refused call of the worker\'s own');
      if (returns) await store.call('quota', {other: 1});
      const {ran, calls, log} = await leftAlone(store, returns ? Infinity : 1, 20000, 5000);
      const after = ran && await store.call('rest', {ms: 5000});
      if (after.armed || after.retry) throw Error(`behind the one retry a timer was armed: ${JSON.stringify(after)}`);
      // A wait of the page's own, bounded: nothing follows the retry.
      await new Promise(resolve => setTimeout(resolve, 100));
      const quiet = (await store.call('pace')).log.length;
      if (returns) {
        const owed = await store.send('maintain');
        if (owed.value !== false || quiet) throw Error(`a store refused for room and left alone stayed unsettled though its room returned: ${summary(log)}, and a maintenance request was answered ${owed.refusal?.kind ?? owed.value}`);
      } else if (calls !== 1 || quiet || await store.call('quota')) {
        throw Error(`an origin with no room was called ${calls} times behind the refusal and ${quiet} after: ${summary(log)}`);
      }
      if ((await get(store, keyFor(0)))?.[0] !== 7) throw Error('the handle did not read its row behind a retry');
      await store.call('close');
      return calls;
    } finally { store.stop(); }
  }

  // The same retry on the worker's own timers and clock, which no test holds: the origin
  // alone is the page's. The store is left for more than a second, so that it is at rest
  // and the worker's figure is a second old. It takes a commit and its origin loses its
  // room, both posted in one turn, so the fall is the origin's before the rest that follows
  // the commit's reply: at its rest the worker reads that before its call, which is
  // refused. The room returns, and nothing is posted until the one retry has settled the
  // store. No wait here is a sample: each ends when the calls it waits for are counted, or
  // fails at `limit` ms; the one fixed wait is 300 ms in which a sound worker makes no call.
  async function retriedOnItsOwnClock(name, seed = 'quota-own', limit = 30000) {
    const store = worker(seed);
    const wait = time => new Promise(resolve => setTimeout(resolve, time));
    // The calls of the worker's own since the last asking, counted until `done` says so.
    const calls = async (done = () => true) => {
      for (let made = 0, from = performance.now(); ; await wait(20)) {
        const state = await store.call('pace');
        made += state.log.filter(([letter]) => letter === 's' || letter === 'm').length;
        if (done(made, state) || performance.now() - from > limit) return made;
      }
    };
    try {
      await store.call('quota', {limit: 1 << 24});
      await open(store, name, 1n, small);
      await wait(1300);
      await calls();
      const [first] = await Promise.all([store.send('commit', {bytes: batch(edits(0, 1, contents(7))), strict: true}), store.call('quota', {other: 1 << 24})]);
      if (!first.ok) throw Error(`a commit of a store at rest was refused: ${first.refusal.kind}`);
      // The rest's call, and a rest more in which a worker that armed one calls again.
      const refused = await calls(made => made > 0) + (await wait(300), await calls());
      await store.call('quota', {other: 1});
      // The retry's calls, until the last of them left a store left alone no other.
      const retried = await calls((made, state) => made > 0 && !state.going), owed = await store.send('maintain');
      if (refused !== 1 || !retried || owed.value !== false) throw Error(`on its own clock a store refused for room made ${refused} calls at its rest and ${retried} at its retry, and a maintenance request was then answered ${owed.refusal?.kind ?? owed.value}`);
      await store.call('close');
      return retried;
    } finally { store.stop(); }
  }

  // One more try behind a refused pool step (INTERFACE.md), on a rest and a clock the page
  // holds. A new store left alone is handed the files it asked for ahead, and its origin
  // has no room for the first unit: the call whose step is refused is the last, no rest is
  // armed behind it, and one timer of 5 s is. Where the room `returns`, the retry's steps
  // are accepted: the worker goes on as at a rest to a store that owes nothing, and the
  // reply to the next request carries no refusal. Where it does not, the retry makes the
  // call that empties the pool file the refused hand-out chose and the call refused its
  // unit, and nothing is armed behind them.
  async function stepRetried(name, seed, returns) {
    const store = worker(seed);
    try {
      await store.call('rest');
      await open(store, name);
      await store.call('clock', {add: 0});
      await store.call('pace');
      await store.call('arm', returns ? {after: 1} : {});
      const refused = await leftAlone(store, 2);
      const behind = await store.call('rest', {ms: 250});
      if (refused.log !== 'sp' || behind.armed) throw Error(`a new store left alone on an origin with no room for a pool file made the calls ${summary(refused.log)} and armed a rest: ${behind.armed}`);
      if (!behind.retry) throw Error('no retry was armed behind a refused pool step of the worker\'s own');
      // The retry's calls, until the last left a store left alone no other; a worker that
      // stops while one is left is given 2,000 polls in which it makes none.
      let log = '', state = {going: (await store.call('rest', {ms: 5000})).ran};
      for (let idle = 0; state.going && idle < 2000; idle = state.log.length ? 0 : idle + 1) log += letters((state = await store.call('pace')).log);
      const after = await store.call('rest', {ms: 5000});
      if (!log || after.armed || after.retry) throw Error(`behind the one retry of a pool step a timer was armed: ${JSON.stringify(after)} after ${summary(log)}`);
      const owed = await store.send('maintain');
      if (returns ? state.going || owed.value !== false || owed.preparation : log !== 'essp' || owed.preparation?.kind !== 'Full') {
        throw Error(`a pool step accepted behind a refused one ${returns ? 'left the worker stopped' : 'was not followed by the unit\'s call'}: the retry made the calls ${summary(log)}, and a maintenance request was answered ${owed.refusal?.kind ?? owed.value} with ${owed.preparation?.kind}`);
      }
      await store.call('close');
      return log.replace(/[^s]/g, '').length;
    } finally { store.stop(); }
  }

  // A commit behind a refused open waits for the debt as any commit does (INTERFACE.md):
  // only a commit posted with an open that was accepted is answered ahead of the worker's calls.
  // A store takes, in one turn of the page, a commit that is charged some hundred calls,
  // a second open, which is refused as busy, and a second commit, of 100 rows, which is
  // more than a light commit and waits behind the first one's held reply. Another takes the same
  // with a read in the open's place: both second commits enter the module behind as many
  // calls, the whole charge of the first.
  async function behindRefusedOpen(name, seed) {
    const between = async (store, name, second) => {
      await store.call('rest');
      await open(store, name, 1n, small);
      await store.call('clock', {add: 0});
      await store.call('pace');
      const put = (at, count) => store.send('commit', {bytes: batch(edits(at, count, contents(6))), strict: true});
      const replies = await Promise.all([put(0, 6400), store.send(second, second === 'open' ? {name, epoch: 1n} : {bytes: Uint8Array.from(keyFor(0))}), put(6400, 100)]);
      const log = letters(await drained(store)).replace(/[^cm]/g, '');
      await store.call('close');
      return {kinds: replies.map(reply => reply.ok ? 'ok' : reply.refusal.kind).join(), calls: log.indexOf('c', 1) - 1, log};
    };
    const stores = [worker(seed), worker(seed)];
    try {
      const [opened, read] = [await between(stores[0], name, 'open'), await between(stores[1], `${name}-read`, 'get')];
      if (opened.kinds !== 'ok,Busy,ok' || read.kinds !== 'ok,ok,ok') throw Error(`a commit, a second open and a commit were answered ${opened.kinds}, and with a read ${read.kinds}`);
      if (read.calls < 100) throw Error(`calls floor: a commit behind a read waited for ${read.calls} calls: ${summary(read.log)} and ${summary(opened.log)}`);
      if (opened.calls !== read.calls) throw Error(`a commit behind a refused open entered the module behind ${opened.calls} calls, and one behind a read behind ${read.calls}`);
      return opened.calls;
    } finally { for (const each of stores) each.stop(); }
  }

  // A refused request does not swallow a pool step's refusal (INTERFACE.md): the step a
  // call of the worker's own was refused is carried by the next accepted reply, whatever
  // was refused between. `held`, on a rest and a clock the page holds, a new store left
  // alone is refused its first unit by an origin with no room; a second open is answered
  // busy; and a `space`, which takes no step of its own, carries the refusal. On the
  // platform's clock and timers, a commit, a commit with no durability and a commit are
  // posted together: the seed refuses the step of the call behind the first, the second
  // is refused without entering the module, and the third carries the refusal.
  async function stepBehindRefused(name, seed, held) {
    const store = worker(seed);
    try {
      let replies;
      if (held) {
        await store.call('rest');
        await open(store, name);
        await store.call('clock', {add: 0});
        await store.call('pace');
        await store.call('arm');
        const {log} = await leftAlone(store, 2);
        if (log !== 'sp') throw Error(`no pool step of a store left alone was refused: ${summary(log)}`);
        replies = [await store.send('open', {name, epoch: 1n}), await store.send('space')];
      } else {
        await open(store, name);
        await store.call('pace');
        const put = (at, strict) => store.send('commit', {bytes: batch(edits(at, 100, contents(3))), strict});
        replies = await Promise.all([put(0, true), put(100), put(200, true)]);
        const log = letters(await drained(store));
        if (!/^c[me]*mpe*c/.test(log)) throw Error(`no pool step of the worker's own call was refused before the last commit: ${summary(log)}`);
      }
      const kinds = replies.map(reply => reply.ok ? reply.preparation?.kind ?? 'ok' : reply.refusal.kind).join();
      if (kinds !== (held ? 'Busy,Full' : 'ok,HostFailure,Full')) throw Error(`a refused request swallowed a pool step's refusal: the replies behind it were ${kinds}`);
      await store.call('close');
      return kinds;
    } finally { store.stop(); }
  }

  // A slice of a rewrite is one write (LLP 1172.026.004 §5, the slice's law). Twenty
  // batches of 100 rows are a log of 700 KB, which a freeze at 64 KiB owes flushes for.
  // The worker makes the calls each commit is charged, and the page then makes every call
  // until none is owed, counting its own: one that puts a whole slice of 32 KiB in a
  // run's file makes one write for it, beside the unit a pool step may write, and five
  // such calls at least are the page's. The seed is a module that writes a slice a block
  // at a time: eight writes.
  async function sliceWrites(name, seed) {
    const store = worker(seed), slice = 32768;
    try {
      await store.call('rest', {ms: 0});
      await open(store, name, 1n, {sliceBytes: slice, freezeBytes: 1n << 16n, levelRatio: 8n, backpressureBytes: 8n << 20n});
      for (let at = 0; at < 2000; at += 100) {
        const reply = await store.send('commit', {bytes: batch(edits(at, 100, contents(3))), strict: false});
        if (!reply.ok) throw Error(`a commit under the bounds of the logs was refused at ${at}`);
      }
      let slices = 0;
      for (let calls = 0, more = true; more; calls++) {
        if (calls > 2000) throw Error('maintenance never settled');
        const reply = await store.send('maintain', {count: true});
        if (!reply.ok) throw Error(`maintenance was refused: ${reply.refusal.kind}`);
        const {calls: made, units = 0, wrote = 0} = reply.counts, writes = (made.write ?? 0) - units;
        if (wrote - units * 4096 >= slice) {
          if (writes !== 1) throw Error(`a maintenance slice made ${writes} writes for its ${wrote - units * 4096} bytes`);
          slices++;
        }
        more = reply.value;
      }
      if (slices < 5) throw Error(`the flushes of 2,000 rows left the page ${slices} whole slices`);
      await store.call('close');
      return slices;
    } finally { store.stop(); }
  }

  // The two cases above with their seeds, run from here: `browser-cases.mjs` is at its
  // limit of lines. A worker that arms no timer behind a refused pool step is caught, one
  // that keeps a step's refusal across a step that was accepted, one whose commit goes
  // ahead of the debt behind any open, and one whose refused reply swallows a step's refusal.
  async function later(seeded, faults) {
    const step = [await stepRetried('step-retried', 'debt-pool', true), await stepRetried('step-retried-none', 'debt-pool', false)];
    faults.push(await seeded(() => stepRetried('step-untried', 'debt-pool-untried', true), 'no retry was armed behind a refused pool step'));
    faults.push(await seeded(() => stepRetried('step-kept', 'debt-pool-kept', true), 'a pool step accepted behind a refused one left the worker stopped'));
    faults.push(await seeded(() => stepRetried('step-kept-none', 'debt-pool-kept', false), 'was not followed by the unit\'s call'));
    const behind = await behindRefusedOpen('open-refused', 'none');
    faults.push(await seeded(() => behindRefusedOpen('open-refused-seed', 'debt-open-any'), 'a commit behind a refused open entered the module behind'));
    const kept = [await stepBehindRefused('step-behind-refused', 'debt-pool', true), await stepBehindRefused('step-behind-refused-own', 'debt-step', false)];
    faults.push(await seeded(() => stepBehindRefused('step-swallowed', 'debt-pool-swallows', true), 'a refused request swallowed a pool step\'s refusal: the replies behind it were Busy,ok'));
    faults.push(await seeded(() => stepBehindRefused('step-swallowed-own', 'debt-step-swallows', false), 'a refused request swallowed a pool step\'s refusal: the replies behind it were ok,HostFailure,ok'));
    const slices = await sliceWrites('slice-writes', 'none');
    faults.push(await seeded(() => sliceWrites('slice-writes-seed', 'write-blocks'), 'a maintenance slice made 8 writes'));
    return {step, behind, kept, slices, ranged: await ranged('ranged', seeded, faults)};
  }

  // A range that leaves a run owing starts its merge (INTERFACE.md, "Work in flight"). One
  // worker fills a store past the first level, 8 MiB, with rows of 100 bytes, so that a
  // run's share of the oldest run is over 2,400 deletes. `leave` is a worker that deletes
  // 2,400 rows one after another, more than a run may keep once they are known, in one
  // commit, whose reply waits for the calls it owes, some 200 of 16 KiB, makes 40 calls
  // more, which write the deletes as the newest run and begin the merge down it
  // owes, some 580 calls in all, and closes: the next worker finds that run and knows no stretch in
  // it. `over` is that worker: it opens, is sent one range across the stretch and then
  // nothing. The module's `debt` says 2 and the worker's calls, `f`, write the merge with no
  // request and no rest: the rows the stretch deleted are then in no file, by the bytes the
  // files hold, so that a second range passes none of them, and it begins no call. The
  // first leg runs on the worker's own timers and clock, the next with its rest and its
  // clock held, where the rest's timer cannot have fired; between them a module that never
  // says 2, as one whose range does not tell the debt, leaves the calls to the rest.
  async function ranged(name, seeded, faults) {
    const STRETCH = 2400, value = new Uint8Array(100).fill(7), count = (log, letter) => log.split(letter).length - 1;
    const sliced = sliceBytes => ({sliceBytes, freezeBytes: 256n, levelRatio: 8n, backpressureBytes: 8n << 20n});
    const held = async store => (({disk, reclaimable}) => Number(disk - reclaimable))(await store.call('space'));
    const filler = worker('none');
    try {
      await open(filler, name, 1n, sliced(1 << 20));
      for (let at = 0; await held(filler) < 9 << 20; at += 4000) {
        await filler.call('commit', {bytes: batch(edits(at, 4000, value)), strict: false});
        await settle(filler, 'a fill never settled');
      }
      await filler.call('close');
    } finally { filler.stop(); }
    const leave = async from => {
      // Prepare the unfinished run with just the charged work and 40 explicit
      // slices. Otherwise a paused page lets the writer finish the merge
      // before close, leaving the next worker no deletes to discover.
      const store = worker('debt-idle-waits');
      try {
        await store.call('rest', {ms: 0});
        await open(store, name, 1n, sliced(16384));
        await store.call('commit', {bytes: batch(edits(from, STRETCH, null)), strict: true});
        for (let call = 0; call < 40; call++) await store.call('maintain');
        await store.call('close');
      } finally { store.stop(); }
    };
    const callsBeforeRest = async store => letters(await store.call('rangeCalls')).replace(/e/g, '');
    const read = store => range(store, 4000, {traceRange: true});
    const over = async (seed, holds) => {
      const store = worker(seed);
      try {
        if (holds) await store.call('rest', {ms: 0});
        if (holds) await store.call('clock', {add: 0});
        // Queue the range with the open. A paused page must not give the
        // platform timer a chance to merge the run before the first read.
        const [, before, first] = await Promise.all([open(store, name), held(store), read(store)]);
        const rows = first.length;
        const log = await callsBeforeRest(store), calls = count(log, 'f');
        if (!calls || log[0] !== 'f') throw Error(`a range over a found run was followed by ${calls} calls of the worker's own before its rest: ${summary(log)}`);
        if (holds && (log.length !== calls || (await store.call('rest', {ms: 0})).ran)) throw Error(`the calls behind a range were a rest's or a charge's: ${summary(log)}`);
        const [after, second] = await Promise.all([held(store), read(store)]);
        const again = second.length, then = await callsBeforeRest(store);
        if (before - after < STRETCH * value.length) throw Error(`the deletes a range passed are still above the oldest run: the files held ${before} bytes and hold ${after}`);
        if (rows !== 4000 || again !== rows || then) throw Error(`a second range returned ${again} rows for ${rows} and began the calls ${summary(then)}`);
        await store.call('close');
        return calls;
      } finally { store.stop(); }
    };
    // A range the origin refuses midway, through the module's own `range`. The worker
    // opens over a found run with its rest held and is sent a range of 200 rows from 100
    // rows below the stretch at `from`, and the origin refuses a read of that range: the
    // first, then one read later each time, so that some refused range has passed more
    // of the run's deletes than the run may keep. The module tells the debt
    // of a range whatever it returned, so that range starts the merge: the worker's calls
    // follow it with no request, and the range after them is answered and begins none. A
    // seeded module that tells the debt only of a range it answered is refused every
    // range until the origin answers one whole, and no call follows any of them.
    const refused = async (seed, from) => {
      const store = worker(seed);
      try {
        await store.call('rest', {ms: 0});
        await open(store, name);
        await store.call('clock', {add: 0});
        for (let after = 0; ; after++) {
          await store.call('arm', {after});
          // The range's packet: its first key, no bound above, and 200 rows.
          const bytes = new Uint8Array(50), view = new DataView(bytes.buffer);
          bytes.set(keyFor(from - 100), 5);
          [[0, 1], [1, 40], [46, 200]].forEach(([at, value]) => view.setUint32(at, value, true));
          const reply = await store.send('range', {bytes, reverse: false, traceRange: true});
          if (reply.ok) throw Error(`no range refused midway was followed by a call of the worker's own: the origin answered ${after} reads and the range`);
          if (reply.refusal.kind !== 'HostFailure') throw Error(`a range whose read the origin refused was answered ${reply.refusal.kind}`);
          const log = await callsBeforeRest(store), calls = count(log, 'f');
          if (!log) continue;
          if (log.length !== calls || (await store.call('rest', {ms: 0})).ran) throw Error(`the calls behind a refused range were a rest's or a charge's: ${summary(log)}`);
          const rows = (await read(store)).length, then = await callsBeforeRest(store);
          if (rows !== 4000 || then) throw Error(`a range behind a refused one returned ${rows} rows and began the calls ${summary(then)}`);
          await store.call('close');
          return {after, calls};
        }
      } finally { store.stop(); }
    };
    await leave(1000);
    const platform = await over('debt-idle', false);
    await leave(4000);
    faults.push(await seeded(() => over('debt-idle-waits', true), 'a range over a found run was followed by 0 calls of the worker\'s own before its rest'));
    const rested = await over('debt-idle', true);
    await leave(7000);
    const midway = await refused('debt-idle', 7000);
    await leave(10000);
    faults.push(await seeded(() => refused('debt-idle-untold', 10000), 'no range refused midway was followed by a call of the worker\'s own'));
    return {platform, held: rested, refused: midway.calls, answered: midway.after};
  }

  // Work in flight is done when no request waits (INTERFACE.md). With the rest held and a
  // slice of one unit, relaxed batches of entries are posted one at a time, each once the
  // worker has gone quiet behind the last: sixteen of 1,000 and then four of 100, the last
  // of which leaves the logs past two thirds of the bound on entries, 24,576, and is
  // charged. Its charge floats: behind its reply the worker goes on with no request
  // waiting, `f`, until a call owes nothing more, and a maintenance request then finds
  // the store at rest, which no rest brought it to. The same again with a commit posted
  // behind the one that crosses, before its reply: it enters the module behind at most one
  // call made after it arrived, where a debt with no float makes it wait for the charge,
  // `m`, and it is charged with what floated. One commit more is posted while the calls that follow are made: `k`
  // is a commit's arrival, and none enters the module behind more than one call made
  // after it arrived.
  async function idle(name, seed) {
    const store = worker(seed);
    const put = async (at, count) => {
      const reply = await store.send('commit', {bytes: batch(edits(at, count, new Uint8Array(0))), strict: false});
      if (!reply.ok) throw Error(`a commit of a store under its bounds was refused at ${at}`);
    };
    // To one commit of 100 short of two thirds, at gaps, and then that commit, with one
    // more posted behind it where `pair`.
    const cross = async (from, pair) => {
      let log = '';
      for (let at = 0; at < 16300; at += at < 16000 ? 1000 : 100) {
        await put(from + at, at < 16000 ? 1000 : 100);
        log += letters(await drained(store));
      }
      await Promise.all([put(from + 16300, 100), pair && put(from + 16400, 100)]);
      return log;
    };
    const count = (log, letter) => log.split(letter).length - 1;
    try {
      await store.call('rest', {ms: 0});
      await open(store, name, 1n, {sliceBytes: 4096, freezeBytes: 1n << 20n, levelRatio: 8n, backpressureBytes: 8n << 20n});
      await store.call('clock', {add: 0});
      let log = await cross(0);
      const gap = letters(await drained(store));
      const [paid, calls] = [count(gap, 'm'), count(gap, 'f')];
      const {ran} = await store.call('rest', {ms: 0});
      const owed = await store.call('maintain');
      if (ran || owed || !(calls + paid)) throw Error(`a store past two thirds of a bound was not at rest once no request waited: behind the ${paid} calls its commit was charged the worker made ${calls} and a maintenance request found ${owed ? 'more' : 'nothing'} owed: ${summary(gap)}`);
      log += gap + await cross(20000, true);
      // Once the charge is paid and 128 calls more are made, or the calls have ended.
      let tail = '';
      for (let state = {owed: true}; state.owed && count(tail, 'f') < 128;) tail += letters((state = await store.call('pace')).log);
      // From the second commit's arrival, `k`, to its entry: a slow page's post lands among the calls in flight, which it did not wait for.
      const waited = tail => (between => count(between, 'm') + count(between, 'f'))((tail.split('c')[1] ?? '').split('k').at(-1)), crossed = waited(tail);
      if (waited('kcfffkfc') !== 1 || waited('kkcmmmc') !== 3) throw Error('the calls a commit waited for are counted from its arrival');
      if (crossed > 1) throw Error(`the commit behind the one that left the logs past two thirds of a bound waited for ${crossed} calls: ${summary(tail)}`);
      await put(36400, 100);
      tail += letters(await drained(store));
      const ahead = Math.max(...(log + tail).split('k').slice(1).map(behind => count(behind.split('c')[0], 'f') + count(behind.split('c')[0], 'm')));
      const after = tail.slice(tail.lastIndexOf('c') + 1);
      if (ahead > 1) throw Error(`a commit entered the module behind ${ahead} calls made after it arrived: ${summary(tail)}`);
      // Its charge, 128,000 bytes, is met from half of what those 128 calls wrote.
      if (count(after, 'f') && count(after, 'm')) throw Error(`a commit behind work written ahead waited for ${count(after, 'm')} calls of its charge: ${summary(tail)}`);
      await store.call('close');
      // The calls no request waited for, the most ahead of a commit, and those behind the
      // commit posted among them: of its charge, and with no request waiting.
      return {calls, crossed, ahead, charged: count(after, 'm'), behind: count(after, 'f')};
    } finally { store.stop(); }
  }

  // A read does not wait for the debt. No maintenance call is made between a read's arrival
  // and its answer, and a message arrives between two calls: a read posted with a commit, or
  // while the debt is paid, is answered with debt still owed. A commit's reply is held behind
  // the calls it owes: a read posted behind that commit is answered before it, and sees it.
  async function readsFirst(name, seed) {
    const store = worker(seed);
    const put = (at, count) => store.send('commit', {bytes: batch(edits(at, count, contents(9))), strict: true});
    const judged = async (early = []) => {
      const log = [...early, ...await drained(store)].map(([letter]) => letter).join('').replace(/[se]/g, '');
      const short = log.replace(/m+/g, run => `m${run.length}`);
      if (/am+g/.test(log)) throw Error(`a read waited for the debt after it arrived: ${short}`);
      if (!/^cm*agm+$/.test(log)) throw Error(`a read arrived only once the debt was paid: ${short}`);
      return log;
    };
    try {
      // Each commit is above the 2 MiB of log a store at rest takes before it is charged,
      // and a slice is a unit, so each commit's debt is the many calls of its rewrite.
      await open(store, name, 1n, {sliceBytes: 4096, freezeBytes: 256n, levelRatio: 8n, backpressureBytes: 8n << 20n});
      // The worker's clock is stopped: a wait for an allowance read would let the read
      // arrive, and the seeded worker lets a message arrive nowhere else.
      await store.call('clock', {add: 0});
      await put(0, 6400);
      await drained(store);
      const order = [], noted = name => reply => (order.push(name), reply);
      const [first, seen] = await Promise.all([put(6400, 6400).then(noted('commit')), get(store, keyFor(6400)).then(noted('read'))]);
      const together = await judged();
      if (order[0] !== 'read') throw Error('a read posted behind a commit that owes calls was answered behind that commit\'s reply');
      if (!seen) throw Error('a read posted behind a commit did not see it');
      // The second read is posted once a call behind the second commit's held reply was made.
      const second = put(12800, 6400), early = [];
      for (let polls = 0; !early.some(([letter]) => letter === 'm'); polls++) {
        if (polls > 20000) throw Error('no call was made behind a commit that owes them');
        early.push(...(await store.call('pace')).log);
      }
      const posted = performance.now();
      await get(store, keyFor(1));
      const wait = performance.now() - posted;
      const after = await judged(early);
      if (!first.ok || !(await second).ok) throw Error('a commit before a read was refused');
      await store.call('close');
      // The calls before each read arrived, those left behind the second, and its wait.
      return {together: together.indexOf('a') - 1, before: after.indexOf('a') - 1, behind: after.length - after.indexOf('g') - 1, ms: wait};
    } finally { store.stop(); }
  }

  return {stepRefused, alone, aloneRead, fallen, ownRead, outOfRoom, ownSize, slowRead, unanswered, fallenFreeze, opened, retried, retriedOnItsOwnClock, idle, stepRetried, behindRefusedOpen, later, readsFirst};
}
