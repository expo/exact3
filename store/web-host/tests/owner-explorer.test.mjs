// The owner under its explorer (`owner-model.mjs`; INTERFACE.md, "The owner in the page"):
// the shipped text holds its laws in every interleaving to the bound below, and each seeded
// owner, the shipped text with one expression changed or two, is refused by the law that is its own.
//
// The bound. Each row is explored whole: every order of what is pending (a reply, the lock
// manager's grant and, a step later, its callback in the page, a channel message, a timer, a
// query's answer, a lease freed behind its worker's end, the `blur` a page is owed) against
// `events` events or calls of any page, `faults` faults of a worker (a request refused, an
// open with each kind of `refusals`; failed, at a request or with nothing owed; silent from
// there) and `late` timers that run ahead of a reply their page is owed. The events are
// shown, hidden, focus, blur, pagehide, pageshow, freeze, resume and closed with no event; the
// calls a relaxed and a strict commit, a commit whose message cannot be cloned, destroy() and
// end(). A page takes the focus while another still reads it, whose `blur` comes any number
// of steps later: the overlap two windows can have, where a tab switch was read without one. A page is hidden
// behind its `blur`, with no `blur` and no focus, with `hasFocus()` still true until a
// later step ends it with no event, or ahead of its `blur`, which finds it hidden, and a
// hidden page can be told so twice. A page is shown without the focus, and its `focus` is a
// later event or none, with the page it is shown over hidden before it or after: a switch
// back to an open tab, as one browser was read to make it. A hidden page can be told of a
// `focus`, and is then shown with the focus or without it: a return to the browser, as a
// phone's was read to order it. `throws` names which calls of a page's `start` and of its
// `change` throw, which of its barriers its worker's `postMessage` throws at, and a platform
// whose `reportError` throws or is missing. Every state reached is then let come to rest
// once, and the laws of rest asked of it: where nothing is left but an owner's grace, before
// that grace is run, and where nothing is left. Beyond the rows, schedules are sampled.
//
// The two legs. The build's own unit runs `rows`, the sample and the seeds. The hourly leg
// (`browser.test.mjs`, which imports this file) runs those again, `wide`, a larger sample,
// and the floors' own check, which is registered only where this file is imported.
//
// What is not modelled. A worker answers in the order it was posted, where a light commit
// can be answered ahead of a held reply. A page has at most two of each channel message
// waiting. The focus is one page's `hasFocus()` and its two events: no document inside a
// frame, and no page shown with the focus that was told of no `focus`. "Can be seen" is the
// page's `visibilityState`: a window covered by another reads visible, and is modelled as a
// page in sight. A page that is frozen or
// cached keeps what it was posted until it runs again; none is discarded while cached. The
// lock is never stolen and its manager never fails. A fault is one worker's, once: no store
// that refuses every open. `start` and `change` are the only calls of the page's that throw,
// and an open's options are always cloned. A promise is checked where the owner owes its end:
// `end()`, `destroy()` and the replies owed when a worker ends; a `call` to a worker that
// stops answering has no deadline, and none is asked of it. States are told apart by the platform's state and by
// what the explorer follows of the owner there: its request, its lock, its worker and what
// that was posted and answered, the channel messages by what they say, its timers, its
// words, the place among the requests still queued of the relaxed commit behind no strict
// one, which page destroyed and under what, and the opens in a row with no answer. It cannot
// read the owner's variables: one that left no such trace would not tell states apart.
// Bounds are 5,000 ms of grace, 300 of closing, 120 of opening and 1,000 of silence, so a
// grant sends a `Busy` open three times. The store's rows, the bytes of a commit, the debt and
// a second store name are the worker's, and the browser unit's.
import { expect, test } from 'bun:test';
import { explore, law, load, REFUSALS, sample } from './owner-model.mjs';

const text = await Bun.file(new URL('../owner.mjs', import.meta.url)).text();
const one = [{focused: true}], two = [{focused: true}, {}], three = [{focused: true}, {}, {}], after = [{}, {focused: true}], beside = [{focused: true}, {visible: false}];
export const rows = [
  ['one page, 4 events', {pages: one, events: 4, late: 0}],
  ['one page, 2 events, a fault and a late reply', {pages: one, events: 2, faults: 1}],
  ['one page, 2 events and a fault, each refusal of an open', {pages: one, events: 2, faults: 1, late: 0, refusals: REFUSALS}],
  ['a hidden page and a focused one, 2 events', {pages: [{visible: false}, {focused: true}], events: 2, late: 0}],
  ['two pages, 1 event', {pages: two, events: 1, late: 0}],
  ['two pages, 2 events that are hides, a blur or an end', {pages: two, events: 2, late: 0, without: [':focus', ':shown', ':freeze', ':pagehide', ':closed', ':relaxed', ':strict', ':uncloned', ':destroy']}],
  ['a page, a hidden page and a fault', {pages: beside, faults: 1, late: 0}],
  ['three pages, two of them hidden, 1 event', {pages: [{focused: true}, {visible: false}, {visible: false}], events: 1, late: 0}],
  ['a memory store, 1 event', {pages: two, events: 1, late: 0, memory: ['A0']}],
  ['a memory store and a fault', {pages: two, faults: 1, late: 0, memory: ['A0']}],
  ['opens that take 2,500 ms beside a hidden page, 1 event', {pages: beside, events: 1, slow: 2500}],
  ['a start that throws beside a hidden page, 1 event', {pages: beside, events: 1, late: 0, throws: {start: [1]}}],
  ['a destroy whose worker is started again and throws, 1 event and a fault', {pages: one, events: 1, faults: 1, throws: {start: [2]}}],
  ['two pages whose change throws at their second word, 1 event', {pages: two, events: 1, late: 0, throws: {change: [2]}}],
  ['one page whose worker throws at its first two barriers, 2 events', {pages: one, events: 2, late: 0, throws: {barrier: [1, 2]}}],
];
// Wider rows, for the hourly leg (`browser.test.mjs`). A row is explored whole, and refused by
// its name where it is not, unless it states the count of states it is capped at: such a row
// is searched to that count, breadth first, and named as capped in the line the leg prints.
// The first eleven (`moved`) are rows the build's own unit has no time for, each explored
// whole here: six of its rows with every page in sight, where a waiting page's word is one
// more thing pending in each state, and five more, among them two pages with two events of
// any kind, of which the unit keeps the hides, a blur and an end.
export const moved = ['two pages and a fault', 'a page and a focused one made after it, 1 event', 'three pages, 1 event', 'a memory store, 2 events', 'opens that take 2,500 ms, 1 event', 'a start that throws, 1 event',
  'two pages, 2 events', 'one page, 1 event and 2 faults', 'one page whose change throws at its first two words, 2 events and a fault', 'one page whose change throws at its first two words and whose report throws, 2 events and a fault',
  'one page with a memory store, 2 events and a fault'];
const CAP = 100000;
export const wide = [
  ['two pages and a fault', {pages: two, faults: 1, late: 0}],
  ['a page and a focused one made after it, 1 event', {pages: after, events: 1, late: 0}],
  ['three pages, 1 event', {pages: three, events: 1, late: 0}],
  ['a memory store, 2 events', {pages: two, events: 2, late: 0, memory: ['A0']}],
  ['opens that take 2,500 ms, 1 event', {pages: two, events: 1, slow: 2500}],
  ['a start that throws, 1 event', {pages: two, events: 1, late: 0, throws: {start: [1]}}],
  ['two pages, 2 events', {pages: two, events: 2, late: 0}],
  ['one page, 1 event and 2 faults', {pages: one, events: 1, faults: 2, late: 0}],
  ['one page whose change throws at its first two words, 2 events and a fault', {pages: one, events: 2, faults: 1, late: 0, throws: {change: [1, 2]}}],
  ['one page whose change throws at its first two words and whose report throws, 2 events and a fault', {pages: one, events: 2, faults: 1, late: 0, throws: {change: [1, 2], report: 'throws'}}],
  ['one page with a memory store, 2 events and a fault', {pages: one, events: 2, faults: 1, late: 0, memory: ['A0']}],
  ['two pages whose worker throws at their first two barriers, 1 event', {pages: two, events: 1, late: 0, throws: {barrier: [1, 2]}}],
  ['two pages, 3 events', {pages: two, events: 3, late: 0}, CAP],
  ['two pages, 1 event and a late reply', {pages: two, events: 1}],
  ['two pages, 2 events and a late reply', {pages: two, events: 2}, CAP],
  ['two pages, 1 event and a fault', {pages: two, events: 1, faults: 1, late: 0}],
  ['two pages, 2 events and a fault', {pages: two, events: 2, faults: 1, late: 0}, CAP],
  ['two pages, 1 event and a fault, each refusal of an open', {pages: two, events: 1, faults: 1, late: 0, refusals: REFUSALS}],
  ['one page, 3 events, a fault and a late reply', {pages: one, events: 3, faults: 1}],
  ['one page, 2 events, 2 faults and a late reply', {pages: one, events: 2, faults: 2}],
  ['three pages, 2 events', {pages: three, events: 2, late: 0}, CAP],
  ['three pages with no focus, 2 events', {pages: [{}, {}, {}], events: 2, late: 0}, CAP],
  ['a memory store, 1 event and a fault', {pages: two, events: 1, faults: 1, late: 0, memory: ['A0']}],
  ['a memory store, 2 events and a fault', {pages: two, events: 2, faults: 1, late: 0, memory: ['A0']}, CAP],
  ['two pages, 4 events', {pages: two, events: 4, late: 0}, CAP],
  ['two pages, 2 events, a fault and a late reply', {pages: two, events: 2, faults: 1}, CAP],
  ['a start that throws, 2 events', {pages: two, events: 2, late: 0, throws: {start: [1]}}, CAP],
  ['a second start that throws, 1 event, a fault and a late reply', {pages: two, events: 1, faults: 1, throws: {start: [2]}}, CAP],
  ['opens that take 2,500 ms, 2 events', {pages: two, events: 2, slow: 2500}, CAP],
  ['a page and a focused one made after it, 2 events', {pages: after, events: 2, late: 0}],
  ['a change that throws at the first word, 2 events', {pages: two, events: 2, late: 0, throws: {change: [1]}}],
  ['a change that throws at the second and third words, 2 events and a fault', {pages: two, events: 2, faults: 1, late: 0, throws: {change: [2, 3]}}, CAP],
  ['a change that throws at the first three words, 3 events and a fault', {pages: one, events: 3, faults: 1, throws: {change: [1, 2, 3]}}],
  ['a change that throws at the first word on a platform with no report, 2 events', {pages: two, events: 2, late: 0, throws: {change: [1], report: 'missing'}}],
];
// What the hourly leg says of a row's search: nothing, or that a row with no cap of its own
// was cut, at its depth or at the bound a whole row is given.
export const WHOLE = 200000;
export const unwhole = (title, cap, {whole, cut, states}) => cut ? `${title}: ${cut} states were cut at the depth` : !whole && !cap ? `${title} was not explored whole: it was cut at ${states} states` : null;
export const told = found => [...found.values()].sort((a, b) => a.keys.length - b.keys.length).map(({text, keys}) => `${text}\n    after: ${keys.join(' ')}`).join('\n');

// A seed: its title, the text it changes and what replaces it, or two texts where the owner
// it names differs in two places, the row that refuses it and the sentence of the law that
// is its own: a refusal's text less what it adds in brackets, its count of steps and what
// its page was told (`law`). Four seeds have a row of their own: the two below, and the two
// whose barrier throws, at a hide and at a yield, where its worker's `postMessage` does.
// A bare report under a change that throws at a loss rejects a promise nobody holds, at which
// the test runner fails the test itself; and one open more than the bound needs one event.
const row = title => {
  const found = [...rows, ...wide].find(each => each[0] === title);
  if (!found) throw Error(`no row is titled "${title}"`);
  return found[1];
};
const REST = 'the store follows the focus: a page that is visible and focused came to rest without the store';
const GRACE = 'the store follows the focus: a page with the focus waits for the grace of an owner that was asked';
const SEEN = 'a page that can be seen has the store from one that cannot: a page that can be seen waits for the grace of an owner that cannot';
const heard = word => `a page that can be seen has the store from one that cannot: a hidden owner that heard ${word} did not begin its yield at once`, HEARD = heard('seen');
const RESTS = 'a page that can be seen has the store from one that cannot: a page that can be seen came to rest in the lock\'s queue behind a holder that is hidden';
const HEARS = '(data === \'ask\' ? focused() : visible()) || yields()', ARMS = 'clearTimeout(hidden), hidden = (barrier(), setTimeout(() => visible() || yields(), grace))';
const BARRIER = ['const barrier = () => { try { return covers(post({op: \'commit\', bytes: new Uint8Array(4), strict: true})).then(({ok}) => ok); } catch { return Promise.resolve(false); } };',
  'const barrier = () => covers(post({op: \'commit\', bytes: new Uint8Array(4), strict: true})).then(({ok}) => ok);'];
const WORD = 'channel.postMessage(focused() ? \'ask\' : \'seen\')';
const NOT_POSTED = 'Promise.resolve({ok: false, refusal: {kind: \'HostFailure\', reason: `the request was not posted: ${error}`}})';
export const seeds = [
  ['an owner that keeps the store when asked', 'data === \'ask\' ? focused() : visible()', 'data === \'ask\' || visible()', row('two pages, 2 events'), REST],
  ['an owner that never asks again after a loss', '.then(due => due && ask())', '', row('two pages and a fault'), REST],
  ['an owner that keeps its lock at a freeze', '[document, \'freeze\', leave], ', '', row('one page, 4 events'), 'the lock follows the worker: a page that is frozen holds the lock'],
  ['an owner that says a loss is flushed when it is not', '...(loose && {unflushed: true})', '', row('one page, 4 events'), 'a page is told the truth: a loss said nothing of a relaxed commit behind no strict commit that was acknowledged'],
  ['a yield with no barrier', 'barrier().then(took => took && post({op: \'close\'}))', 'post({op: \'close\'})', row('one page, 4 events'), 'a yield is its barrier: a close was posted over a relaxed commit behind no strict commit that was acknowledged'],
  ['an owner whose own strict commit covers nothing', 'return message.op === \'commit\' && message.strict ? covers(reply) : reply;', 'return reply;', row('one page, 4 events'), 'a page is told the truth: a loss said unflushed where every relaxed commit was behind an acknowledged strict one'],
  ['an owner that leaves its waits armed at its worker\'s end', 'resolve({unknown: true});\n    wake();', 'resolve({unknown: true});', row('one page, 4 events'), 'the lock follows the worker: a page that is cached holds a timer'],
  ['an owner that keeps the mark of a memory store past its loss', 'memory = false;\n    loose = 0;', 'loose = 0;', row('one page with a memory store, 2 events and a fault'), 'the lock follows the worker: a page that is frozen holds a worker'],
  ['an owner that does not double its bound on an open', 'const doubled = ms => ms * 2 ** Math.min(failures, 6);', 'const doubled = ms => ms;', row('opens that take 2,500 ms, 1 event'), 'the backoff: the bound on a reply is not `silent` doubled for each open in a row that gave no answer'],
  ['an owner that never doubles its wait', 'sleep(doubled(opening), true)', 'sleep(opening, true)', row('opens that take 2,500 ms, 1 event'), 'the backoff: the wait to ask again is not `opening` doubled for each open in a row before the last that gave no answer'],
  ['an owner granted without the focus that says nothing', 'say();\n    if (!visible()) hide();', 'if (!visible()) hide();', row('two pages, 2 events'), REST],
  ['an owner that asks without the focus', WORD, 'channel.postMessage(\'ask\')', row('two pages, 2 events'), 'the channel says what a page is: a page posted ask without the focus'],
  ['a page that says it is seen where it has the focus', WORD, 'channel.postMessage(\'seen\')', row('two pages, 2 events'), 'the channel says what a page is: a page posted seen with the focus'],
  ['a hidden owner that keeps the store from a page that can be seen', ': visible()) || yields()', ': true) || yields()', row('two pages, 2 events'), HEARD],
  ['an owner that can be seen and yields to a page without the focus', ': visible()) || yields()', ': focused()) || yields()', row('two pages, 2 events'), 'a page that can be seen has the store from one that cannot: an owner that can be seen yielded to a page without the focus'],
  ['a hidden owner that yields to a page that can be seen from a timer', HEARS, '(data === \'ask\' ? focused() || yields() : visible() || sleep(grace / 2, true).then(due => due && yields()))', row('two pages, 2 events'), HEARD],
  ['a hidden owner that yields to an ask from a timer', HEARS, '(data === \'ask\' ? focused() || !visible() && sleep(grace / 2, true).then(due => due && yields()) : visible()) || yields()', row('two pages, 2 events'), heard('ask')],
  ['an owner with no grace that ignores a page that can be seen', [ARMS, ': visible()) || yields()'], ['barrier()', ': true) || yields()'], row('two pages, 2 events'), HEARD],
  ['an owner with no grace whose page without the focus does not answer it', [ARMS, 'data === \'owned\' ? state === \'asking\' && say()'], ['barrier()', 'data === \'owned\' ? state === \'asking\' && focused() && say()'], row('two pages, 2 events'), RESTS],
  ['an owner whose hide throws where its barrier\'s post does', ...BARRIER, {pages: one, events: 1, late: 0, throws: {barrier: [1]}}, 'the owner throws: document:visibilitychange: the barrier could not be posted'],
  ['an owner whose yield throws where its barrier\'s post does', ...BARRIER, {pages: one, events: 1, late: 0, throws: {barrier: [2]}}, 'the owner throws: a timer: the barrier could not be posted'],
  ['a page without the focus that does not answer an owner', 'data === \'owned\' ? state === \'asking\' && say()', 'data === \'owned\' ? state === \'asking\' && focused() && say()', row('two pages, 2 events'), SEEN],
  ['an owner that leaves a grant that threw as it stood', 'granted().catch(error => fail(`the grant threw: ${error}`));', 'granted().catch(() => {});', row('a start that throws, 1 event'), 'the lock follows the worker: a page holds the lock with no live worker'],
  ['an owner that releases its lock at every grant', 'if ((memory = reply.value.storage === \'memory\')) release();', 'memory = reply.value.storage === \'memory\', release();', row('one page, 4 events'), 'one owner: a live worker holds the lease and its page does not hold the lock'],
  ['an owner that enters a lock it had given up', '() => request === asking && state === \'asking\' && new Promise(', '() => new Promise(', row('one page, 4 events'), 'the lock follows the worker: a page that is ended holds the lock'],
  ['an owner that answers a reply owed at its worker\'s end', 'resolve({unknown: true});', 'resolve({ok: false, refusal: {kind: \'Closed\'}});', row('one page, 4 events'), 'a page is told the truth: a reply owed at a worker\'s end was not told as unknown'],
  ['an owner that leaves a reply owed at its worker\'s end', 'for (const resolve of [...pending.values()]) resolve({unknown: true});', '', row('one page, 4 events'), 'nothing hangs: a reply owed at a worker\'s end was not answered'],
  ['an owner that asks as it ends', 'if (!visible() || over) return;', 'if (!visible()) return;', row('two pages, 2 events'), 'an ended owner asks for nothing: an owner that was ending or ended asked for the lock'],
  ['an owner that sends its destroy to a worker whose close was refused', '?.ok && state === \'destroying\') (stop(), begin());', '&& state === \'destroying\') (stop(), begin());', row('one page, 2 events, a fault and a late reply'), 'destroy: a destroy was posted to a worker that holds the store open, which can only answer Busy'],
  ['an owner that answers a destroy that took as refused', 'await sends({op: \'destroy\', name})', '(await sends({op: \'destroy\', name}), {ok: false, refusal: {kind: \'Busy\'}})', row('one page, 4 events'), 'destroy: a destroy was answered with a refusal and a worker of the page had destroyed the store'],
  ['an owner that asks again behind a refusal its worker answered', 'reply.refusal.kind === \'Busy\' && ask()', 'ask()', row('one page, 2 events and a fault, each refusal of an open'), 'a refusal ends the asking: an owner asked for the lock behind an open its worker refused, with no signal of its page between'],
  ['an owner that tells every refusal of an open as the host\'s failure', '(lose(reply.refusal), ', '(lose({kind: \'HostFailure\'}), ', row('one page, 2 events and a fault, each refusal of an open'), 'a page is told the truth: an open was refused and its page was not told that refusal'],
  ['an owner that reads the focus of a hidden page', 'const focused = () => visible() && document.hasFocus();', 'const focused = () => document.hasFocus();', row('two pages, 2 events'), GRACE],
  ['a hidden owner that says nothing', '(hide(), say())', 'hide()', row('two pages, 2 events'), SEEN],
  ['an owner that arms a second grace', 'clearTimeout(hidden), hidden = (barrier(),', 'hidden = (barrier(),', row('one page, 4 events'), 'one grace: a page holds two timers of the grace'],
  ['an owner that hides a throw of its page\'s change', 'catch (error) { try { reportError(error); } catch { setTimeout(() => { throw error; }); } }', 'catch (error) {}', row('two pages whose change throws at their second word, 1 event'), 'a change that throws is the page\'s to see: a throw of the page\'s own change was not reported to it once'],
  ['a destroy that is rejected where its worker does not start', '} catch (error) { return {ok: false, refusal: {kind: \'HostFailure\', reason: `the destroy threw: ${error}`}}; } finally { finish(); }', '} finally { finish(); }', row('a destroy whose worker is started again and throws, 1 event and a fault'), 'the owner throws: destroy() was rejected: the worker did not start'],
  ['an owner whose destroy waits out its sending behind a worker that failed', 'resolve({unknown: true});\n    wake();', 'resolve({unknown: true});', row('one page, 2 events, a fault and a late reply'), 'the lock follows the worker: a page holds the lock with no live worker'],
  ['an owner that rejects a call whose message cannot be cloned', NOT_POSTED, 'Promise.reject(error)', row('one page, 4 events'), 'the owner throws: call() was rejected: a function could not be cloned'],
  ['an owner that leaves a call whose message cannot be cloned unanswered', NOT_POSTED, 'new Promise(() => {})', row('one page, 4 events'), 'nothing hangs: a request whose message could not be cloned was not answered'],
  ['an owner that answers a call whose message cannot be cloned as unknown', NOT_POSTED, 'Promise.resolve({unknown: true})', row('one page, 4 events'), 'a page is told the truth: a request whose message could not be cloned was not answered as the host\'s failure, with its reason'],
  ['an owner that counts a relaxed commit it could not post', 'catch (error) { return Promise.resolve(', 'catch (error) { loose = serial; return Promise.resolve(', row('one page, 4 events'), 'a page is told the truth: a loss said unflushed where every relaxed commit was behind an acknowledged strict one'],
  ['an owner whose report of a throw can throw into it', 'try { reportError(error); } catch { setTimeout(() => { throw error; }); }', 'reportError(error);', {pages: one, events: 1, faults: 1, late: 0, throws: {change: [1], report: 'throws'}}, 'the owner throws: onerror: the platform\'s report threw'],
  ['an owner that drops an error its platform has no report for', 'catch { setTimeout(() => { throw error; }); }', 'catch {}', row('a change that throws at the first word on a platform with no report, 2 events'), 'a change that throws is the page\'s to see: a throw of the page\'s own change was not reported to it once'],
  ['a destroy cut between two sendings that answers the Busy it had', 'return state === \'destroying\' ? reply : {unknown: true};', 'return reply || {unknown: true};', row('one page, 2 events, a fault and a late reply'), 'destroy: a destroy in flight at a freeze or a pagehide was not answered as unknown'],
  ['an owner that a refusal its worker answered ends for good', 'reply.refusal.kind === \'Busy\' && ask()', '(reply.refusal.kind === \'Busy\' ? ask() : over = true)', row('one page, 2 events and a fault, each refusal of an open'), REST],
  ['an owner that posts one open more than its bound', '(await sleep(50), worker === mine && performance.now() < until)', 'performance.now() < until && (await sleep(50), worker === mine)', {pages: two, events: 1, late: 0}, 'an open is sent again within its bound: a grant posted 4 opens, where one for each 50 ms begun of its bound is 3'],
];
export function seeded(index) {
  const [title, from, to] = seeds[index];
  return [from].flat().reduce((owner, each, at) => {
    const found = owner.split(each).length - 1;
    if (found !== 1) throw Error(`the seed "${title}" changes a text the owner holds ${found} times: ${each}`);
    return owner.replace(each, () => [to].flat()[at]);
  }, text);
}

// The floor: each outcome the laws are about is reached, by the step that reaches it, in at
// least `FLOOR` schedules of the rows. `crippled` is the floors' own check: a row, what its
// generator is left without, and the outcomes that row reaches and then reaches in no state.
const FLOOR = 20;
const outcomes = ['a grant', 'a handover to the page that asked', 'a handover to the page that was seen', 'a handover at the grace', 'a handover at an end', 'a memory grant', 'a yield to an ask',
  'a yield to an ask whose page no longer waits with the focus', 'a yield to a page that can be seen', 'a yield to a page seen that no longer waits in sight', 'a yield at the grace', 'a yield at an end', 'a plain loss', 'a loss that says unflushed', 'a grant refused as Busy',
  'a grant refused as HostFailure', ...REFUSALS.map(kind => `a grant refused as ${kind} by its worker`), 'a call answered ok', 'a call refused by the worker', 'a call refused as NotOwner',
  'a call whose message could not be cloned', 'a destroy cut between two sendings', 'a reply that is unknown', 'an end of an owner', 'an end with no store', 'a destroy answered ok', 'a destroy answered as unknown', 'a destroy answered Busy', 'a destroy answered HostFailure',
  'a destroy answered Busy behind its worker\'s failure', 'a lock granted to a page that cannot run', 'a blur that finds its page hidden', 'a focus that finds its page hidden'];
export const under = marks => outcomes.filter(mark => !(marks.get(mark) >= FLOOR)).map(mark => `the explorer reached ${mark} in ${marks.get(mark) ?? 0} schedules, under its floor of ${FLOOR}`);
const crippled = [
  ['two pages, 2 events', {without: [':heard:ask']}, ['a yield to an ask', 'a yield to an ask whose page no longer waits with the focus', 'a handover to the page that asked']],
  ['two pages, 2 events', {without: [':heard:seen']}, ['a yield to a page that can be seen', 'a yield to a page seen that no longer waits in sight', 'a handover to the page that was seen']],
  ['two pages, 2 events', {without: [':timer:5000']}, ['a yield at the grace', 'a handover at the grace']],
  ['two pages, 2 events', {without: [':end']}, ['a yield at an end', 'a handover at an end', 'an end of an owner', 'an end with no store']],
  ['one page, 2 events, a fault and a late reply', {without: [':destroy']}, ['a destroy answered ok', 'a destroy answered as unknown', 'a destroy answered Busy', 'a destroy answered HostFailure', 'a destroy answered Busy behind its worker\'s failure']],
  ['one page, 2 events, a fault and a late reply', {without: ['idle:failed']}, ['a destroy answered Busy behind its worker\'s failure']],
  ['one page, 2 events, a fault and a late reply', {without: [':freeze', ':pagehide']}, ['a destroy cut between two sendings']],
  ['one page, 2 events, a fault and a late reply', {without: [':uncloned']}, ['a call whose message could not be cloned']],
  ['one page, 2 events, a fault and a late reply', {without: [':relaxed', ':strict', ':uncloned']}, ['a loss that says unflushed', 'a call answered ok', 'a call refused by the worker', 'a call refused as NotOwner', 'a reply that is unknown']],
  ['one page, 2 events and a fault, each refusal of an open', {without: [':refused']}, [...REFUSALS.map(kind => `a grant refused as ${kind} by its worker`), 'a call refused by the worker']],
  ['one page, 2 events and a fault, each refusal of an open', {without: [':failed', ':silent']}, ['a grant refused as HostFailure']],
  ['one page, 4 events', {without: [':freeze', ':pagehide']}, ['a lock granted to a page that cannot run']],
  ['one page, 4 events', {without: [':granted']}, ['a grant', 'a plain loss']],
  ['one page, 4 events', {without: [':hidden:early']}, ['a blur that finds its page hidden']],
  ['one page, 4 events', {without: [':focus:hidden']}, ['a focus that finds its page hidden']],
  ['a memory store, 2 events', {memory: []}, ['a memory grant']],
  ['two pages, 1 event and a late reply', {without: [':timer:50']}, ['a grant refused as Busy']],
];

test('the owner holds its laws in every interleaving to the bound', async () => {
  const make = load(text), began = performance.now(), sum = {states: 0, interleavings: 0}, marks = new Map();
  for (const [title, scenario] of rows) {
    const result = await explore(make, scenario);
    if (result.found.size) throw Error(`${title}:\n${told(result.found)}`);
    if (!result.whole || result.cut) throw Error(`${title} was not explored whole: ${result.cut} states were cut at the depth`);
    sum.states += result.states;
    sum.interleavings += result.runs;
    for (const [mark, count] of result.marks) marks.set(mark, (marks.get(mark) ?? 0) + count);
  }
  console.log(`store owner explorer ${JSON.stringify({...sum, ms: Math.round(performance.now() - began), reached: Object.fromEntries([...marks].sort())})}`);
  if (under(marks).length) throw Error(under(marks).join('\n'));
  expect(sum.states).toBeGreaterThan(20000);
}, 120000);

// Run by the hourly leg, where this file is imported: each row named, whole and crippled.
// A crippled generator is explored whole, since no schedule of an outcome is a claim about
// every state it reaches and a search cut short reads none of what it had not come to; its
// row as it stands is explored once, for the outcome it must reach to show anything. The
// timeout ends a hang and is no budget: twenty times the 42 s the check takes beside a
// load of twice a machine's cores, so its verdict is not the machine's speed.
(import.meta.main ? test.skip : test)('a generator that cannot reach an outcome is under that outcome\'s floor', async () => {
  const make = load(text), faults = [], named = new Set(), reached = new Map();
  for (const [title, less, marks] of crippled) {
    if (!reached.has(title)) reached.set(title, (await explore(make, row(title))).marks);
    const whole = reached.get(title), {marks: left} = await explore(make, {...row(title), ...less});
    for (const mark of marks) {
      named.add(mark);
      if (!whole?.get(mark)) faults.push(`${title} does not reach ${mark}, so it shows nothing of a generator without ${JSON.stringify(less)}`);
      if (!under(left).some(line => line.startsWith(`the explorer reached ${mark} in 0 schedules`))) faults.push(`${title} without ${JSON.stringify(less)} still reaches ${mark}, in ${left.get(mark)} schedules`);
    }
  }
  for (const mark of outcomes) if (!named.has(mark)) faults.push(`no crippled generator is named for ${mark}`);
  if (faults.length) throw Error(faults.join('\n'));
}, 840000);

test('schedules sampled beyond the bound hold the laws', async () => {
  const seed = Number(process.env.EXACT_STORE_OWNER_SEED ?? 20261122), make = load(text);
  const result = await sample(make, {pages: three, events: 8, faults: 2, late: 2, refusals: REFUSALS}, {seed, walks: 1000});
  console.log(`store owner sample ${JSON.stringify({seed, walks: result.walks, steps: result.taken})}`);
  if (result.found.size) throw Error(`seed ${seed}:\n${told(result.found)}`);
  expect(result.taken).toBeGreaterThan(20 * result.walks);
}, 120000);

test('seeded owners are refused, each by the law that is its own', async () => {
  const refused = {}, faults = [];
  for (const [index, [title, , , scenario, words]] of seeds.entries()) {
    const {found, states} = await explore(load(seeded(index)), scenario, {until: text => law(text) === words});
    if (!found.has(words)) faults.push(`${title} was ${found.size ? `refused only as:\n${told(found)}` : `not refused in ${states} states`}`);
    refused[title] = states;
  }
  if (faults.length) throw Error(faults.join('\n'));
  console.log(`store owner seeds ${JSON.stringify(refused)}`);
  // A text the explorer cannot bind, or a seed whose text is absent, is refused by name.
  expect(() => load(text.replace('export function owner(', 'function owner('))).toThrow('holds "export function owner(" 0 times');
  expect(() => load(`${text}\n${text}`)).toThrow('2 times');
}, 120000);

test('call refuses colliding op/id envelope fields and keeps dispatch and durability tracking aligned', async () => {
  const posted = [], events = [];
  const make = load(text);
  const target = () => ({ addEventListener() {}, removeEventListener() {} });
  class StubChannel {
    postMessage() {}
    close() {}
  }
  const platform = {
    BroadcastChannel: StubChannel,
    document: { ...target(), hasFocus: () => true, visibilityState: 'visible' },
    window: target(),
    navigator: {
      locks: {
        request(_name, _opts, cb) {
          return Promise.resolve(cb({ mode: 'exclusive' }));
        },
      },
    },
    performance: { now: () => 0 },
    setTimeout,
    clearTimeout,
    reportError: error => { throw error; },
  };
  let worker;
  const api = make(
    platform.BroadcastChannel,
    platform.document,
    platform.window,
    platform.navigator,
    platform.performance,
    platform.setTimeout,
    platform.clearTimeout,
    platform.reportError,
  )('envelope-check', () => {
    worker = {
      onmessage: null,
      onerror: null,
      postMessage(message) {
        posted.push({ ...message });
        const value = message.op === 'open' ? { storage: 'opfs', fresh: true, made: 0 } : null;
        queueMicrotask(() => worker.onmessage?.({ data: { id: message.id, ok: true, value } }));
      },
      terminate() {},
    };
    return worker;
  }, { change: word => events.push(word) });

  for (let i = 0; i < 10 && !events.some(e => e.owned); i++) {
    await new Promise(resolve => queueMicrotask(resolve));
  }
  expect(events.at(-1)?.owned).toBe(true);

  // Relaxed commit sets `loose`.
  const relaxed = await api.call('commit', { bytes: new Uint8Array(8), strict: false });
  expect(relaxed.ok).toBe(true);

  // Attempt to smuggle owner-reserved lifecycle operations or overwrite `op`/`id` via fields.
  for (const [op, fields] of [
    ['space', { op: 'close' }],
    ['space', { op: 'destroy', name: 'envelope-check' }],
    ['space', { op: 'open', name: 'other', epoch: 1n }],
    ['commit', { op: 'space', strict: true, bytes: new Uint8Array(8) }],
    ['space', { id: 999 }],
    ['space', null],
  ]) {
    const beforeCount = posted.length;
    const reply = await api.call(op, fields);
    expect(reply.ok).toBe(false);
    expect(reply.refusal.kind).toBe('HostFailure');
    expect(posted.length).toBe(beforeCount);
  }

  // Verify the smuggled strict commit with colliding `op: 'space'` did NOT clear `loose`:
  // a `destroy()` reports `unflushed: true` because no real strict commit covered the relaxed one.
  await api.destroy();
  const loss = events.find(e => e.owned === false);
  expect(loss?.unflushed).toBe(true);
  // Worker only saw open, relaxed commit, destroy's close, and destroy — never a smuggled op.
  expect(posted.map(m => m.op)).toEqual(['open', 'commit', 'close', 'destroy']);
});
