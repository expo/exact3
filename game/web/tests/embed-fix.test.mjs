import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';

const tick = async () => { for (let n = 0; n < 4; n++) await Promise.resolve(); };
async function boundary(seed = '', port = {}, mountOptions = {}) {
  let source = (await readFile('game/web/embed.mjs', 'utf8')).replace(/^import .*;$/gm, '').replaceAll('export ', '').replaceAll('EMBED_COMMAND', "'commands'");
  const mutations = {
    worldRefusal: ['options.onRefused?.(String(reason));', 'report(reason);'],
    cancelledSend: ["game.send('commands', text).catch(refuse)", "opening.then(() => game.send('commands', text)).catch(refuse)"],
    earlyAck: ['if (!calling) acknowledge?.();', 'acknowledge?.();'],
    nullWithdrawal: ['if (withdrawn)', 'if (value === null)'],
    staleHistory: ['if (history < generation)', 'if (false)'],
    noEmptySnapshot: ['(!changed && !complete)', '(!changed)'],
  };
  if (mutations[seed]) { const [from, to] = mutations[seed]; assert(source.includes(from), `seed missing: ${seed}`); source = source.replace(from, to); }
  const publication = await Bun.file('game/web/plain.mjs').exists() ? (await import('../plain.mjs')).publication : undefined;
  const frames = [], records = [], errors = [], refused = [], sends = [], acknowledgements = [];
  let receive, game, during, message;
  const open = (_, options) => { receive = options.onPacket; message = options.onMessage; options.signal.addEventListener('abort', () => sends.push('closed')); return Promise.resolve({ send: (...args) => { sends.push(args); return Promise.resolve(); }, ...port }); };
  const publications = { choice: { option: 'U32' }, count: 'U32' };
  const mount = new Function('open', 'publications', 'publication', 'requestAnimationFrame', `${source}\nreturn mount;`)(open, publications, publication, callback => frames.push(callback));
  game = mount({}, { ...mountOptions, onRecord: (record, sequence) => { during?.(); records.push([record, sequence]); }, onError: e => errors.push(e), onRefused: e => refused.push(e) });
  const packet = (rows = [], history = 1, complete = true) => receive(rows, () => acknowledgements.push(records.length), { history, complete });
  const frame = () => { frames.splice(0).forEach(fn => fn()); };
  await tick();
  return { game, packet, frame, records, errors, refused, sends, acknowledgements, message, during: f => during = f };
}
async function empty(seed) {
  const b = await boundary(seed); b.packet(); b.frame(); await tick();
  assert.deepEqual(b.records, [[{}, 1]], 'a snapshot mark delivers even an empty record');
  assert.equal(await b.game.ready, true);
}
test('an empty snapshot delivers and settles ready', () => empty());
test('seeded missing empty snapshot is refused', () => assert.rejects(empty('noEmptySnapshot'), /empty record/));
async function cancellation(seed) {
  const b = await boundary(seed); b.packet([['count', 1, false]]); b.frame(); await b.game.ready;
  b.game.post('add 1'); b.game.close(); await tick();
  assert.deepEqual(b.sends, [['commands', 'add 1'], 'closed'], 'no deferred send follows cancellation');
}
test('close cancels a deferred post', () => cancellation());
test('seeded send after cancellation is refused', () => assert.rejects(cancellation('cancelledSend'), /deferred send/));
async function callbackClose(seed) {
  const b = await boundary(seed); b.during(() => b.game.close()); b.packet([['count', 1, false]]); b.frame();
  assert.deepEqual(b.acknowledgements, [1], 'close acknowledges only after the callback returns');
}
test('close inside onRecord acknowledges after its return', () => callbackClose());
test('seeded acknowledgement inside callback is refused', () => assert.rejects(callbackClose('earlyAck'), /callback returns/));
async function option(seed) {
  const b = await boundary(seed); b.packet([['choice', null, false]]); b.frame();
  assert.deepEqual(b.records[0][0], { choice: null }, 'None is a published value');
  b.packet([['choice', null, true]]); b.frame();
  assert.deepEqual(b.records.at(-1)[0], {});
}
test('None and withdrawal are distinct', () => option());
test('seeded None withdrawal is refused', () => assert.rejects(option('nullWithdrawal'), /published value/));
async function history(seed) {
  const b = await boundary(seed); b.packet([['count', 1, false]]);
  b.packet([['count', 2, false]], 2); b.packet([['count', 0, false]], 1); b.frame();
  assert.deepEqual(b.records.map(r => r[0]), [{ count: 2 }], 'only the latest history is delivered');
}
test('held records are discarded when a history changes', () => history());
test('seeded old history is refused', () => assert.rejects(history('staleHistory'), /latest history/));
test('snapshot parts assemble before the first call', async () => {
  const b = await boundary(); b.packet([['count', 1, false]], 1, false); b.frame();
  assert.equal(b.records.length, 0); assert.equal(b.acknowledgements.length, 1);
  b.packet([['choice', null, false]], 1); b.frame();
  assert.deepEqual(b.records, [[{ count: 1, choice: null }, 1]]);
});
async function postRefusal(seed) {
  const b = await boundary(seed); assert.equal(b.game.post('add 1'), false);
  b.packet([['count', 1, false]]); b.frame(); await b.game.ready;
  assert.equal(b.game.post('x'.repeat(65537)), false);
  assert.equal(b.game.post('add 1'), true); await tick(); b.game.close();
  assert.equal(b.game.post('add 1'), false); assert.deepEqual(b.errors, [], 'a refused post is not a world failure'); assert.equal(b.refused.length, 3);
}
test('post returns a boolean and refusals never report world failure', () => postRefusal());
test('seeded post refusal reported as world failure is refused', () => assert.rejects(postRefusal('worldRefusal'), /world failure/));

test('an embedded world keeps named messages and live render scale on its own handle', async () => {
  const sent = [], received = [];
  let scale = 1;
  const b = await boundary('', {
    send(topic, payload) {
      if (!['table', 'zoom'].includes(topic)) throw Error('unknown topic');
      sent.push([topic, payload]);
      return Promise.resolve(sent.length);
    },
    renderScale(next = {}) {
      scale = next.renderScale ?? scale;
      return Promise.resolve({ ratio: scale });
    },
  }, { onMessage: (topic, value) => received.push([topic, value]) });
  await assert.rejects(b.game.send('table', {}), /not ready/);
  b.packet(); b.frame();
  assert.equal(await b.game.ready, true);
  const row = { file: 'table', gain: 2 };
  assert.deepEqual(await Promise.all([b.game.send('table', row), b.game.send('zoom', 0.5)]), [1, 2]);
  assert.deepEqual(sent, [['table', row], ['zoom', 0.5]]);
  await assert.rejects(b.game.send('unsupported', row), /unknown topic/);
  assert.deepEqual(await b.game.renderScale({ renderScale: 0.75 }), { ratio: 0.75 });
  assert.deepEqual(await b.game.renderScale(), { ratio: 0.75 });
  b.message('edit', row);
  b.game.close();
  b.message('edit', 'late');
  assert.deepEqual(received, [['edit', row]]);
  await assert.rejects(b.game.send('zoom', 1), /closed/);
  await assert.rejects(b.game.renderScale({ renderScale: 1 }), /closed/);
});
