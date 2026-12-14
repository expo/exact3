import { assertBunVersion } from '../bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { writeFile } from 'node:fs/promises';
const { seeds } = await import('./browser.mjs');
const { pageSeeds } = await import('./inject.mjs');

/**
 * Each declared seed and the failure its check must report. A pattern is matched against the reason the
 * check reports; `{ build }` is a refusal the page build prints, the check failing at that build; `check`
 * names a check other than game/web/check.mjs.
 */
const LANTERN = 'game/fixtures/lantern-field/web/check.mjs', BELFRY = 'game/fixtures/belfry/web/check.mjs';
const HOST = 'game/fixtures/bridge/web/check.mjs';
const PLANT = 'game/fixtures/plant-life/web/check.mjs';
const GREYBOX = 'game/fixtures/greybox/web/check.mjs';
export const expectations = {
  'away-untold': { check: PLANT, reason: /a paused garden saved three times is told the time since its last save/ },
  'away-show-untold': { check: PLANT, reason: /a paused garden saved three times is told the time since its last save/ },
  'away-clock-back': { check: PLANT, reason: /a clock set back and corrected is told from the later save/ },
  'away-first-wall': { check: PLANT, reason: /a paused garden saved three times is told the time since its last save/ },
  'away-write-time': { check: PLANT, reason: /of two keeps in flight, the one written is told its own time/ },
  'away-hidden-start': { check: PLANT, reason: /(?:development|nightly|stable)\.check: deadline 60000 ms waiting for acceptance group/ },
  'away-start-show': { check: PLANT, reason: /the opening garden returns a drawn frame/ },
  'page-record-unbounded': { check: PLANT, reason: /a record over its limit is refused/ },
  'page-narrower': { check: PLANT, reason: /the first and the opening frame drawn natively/ },
  'publish-every-frame': { check: HOST, reason: /ten simulated seconds at rest call no record/ },
  'publish-change-only': { check: HOST, reason: /equal-byte load must restate/ },
  'publish-unchecked-send': { check: HOST, reason: /wrong shape refused with topic before worker/ },
  'publish-canvas-keys': { check: HOST, reason: /held key survives HUD focus/ },
  'embed-stale-values': { check: HOST, reason: /each frame reads every latest value/ },
  'embed-call-publication': { check: HOST, reason: /first packet is acknowledged after its record call/ },
  'embed-ack-early': { check: HOST, reason: /first packet is acknowledged after its record call/ },
  'embed-post-await': { check: HOST, reason: /post returns in its task/ },
  'embed-ready-early': { check: HOST, reason: /first whole record before ready/ },
  'embed-close-await': { check: HOST, reason: /close returns in its task/ },
  'encoder-token': /binding surface consumes encoder frames without tokens/,
  'queued-borrow': /queued frame commits after memory growth|queued frame owns commands and arena once/,
  'rest-wake': /first wake callback runs zero ticks/,
  'held-recovery': /held recovery submits nothing/,
  picture: /picture\/report colour/,
  'clock-picture': /held pictures repeat|picture\/report colour|explicit recovery draw preserves fractional phase|held recovery encoded frames match/,
  input: /key reaches next tick/,
  rest: /rest submissions|three seconds really at rest/,
  backlog: /live backlog cap/,
  resize: /view and screenshot dimensions|resize and pixel ratio/,
  loss: /stale generation|missing .*handle/,
  save: /save across reload|Missing expected rejection/,
  panic: /panic reported once|waitForFunction/,
  'encoder-module': /plain functions cannot mint encoder tokens/,
  'encoder-pointer': /caller cannot choose an encoder pointer/,
  'arena-borrow': /arena range|staged frame owns one (arena )?copy/,
  'arena-copy': /immediate frames copy no arena|staged frame owns one copy/,
  rate: /elapsed clock|first wake callback runs zero ticks/,
  wake: /wake waits for the first due tick/,
  'suspended-advance': /Missing expected rejection/,
  'contact-capture': /contact capture cancels once/,
  'contact-blur': /contact blur cancels once/,
  'contact-suspend': /contact suspend cancels once/,
  'atomic-resize': /Missing expected rejection/,
  'typed-refusal': /2D refusal keeps its sentence|E0003: the game stopped/,
  'panic-message': /E0003: the game stopped|E0001: game panicked|fixture panic at tick 3/,
  'one-session': /one session per wasm instance/,
  'rest-callback': /rest callbacks|three seconds really at rest/,
  'eager-table': /no request for the refusal table in a run without a refusal/,
  'table-per-refusal': /one request for the refusal table for two refusals/,
  'table-failure': /a failed fetch shows the code and says so/,
  'table-fault': /a failed fetch shows the code and says so|withoutCode: the page shows the refusal once/,
  'raise-unwritten': /2D refusal keeps its sentence|draw beyond geometry keeps its sentence/,
  'receipt-twice': /failsThenSucceeds: (the page shows the refusal once|every reply says what the page shows)/,
  'sound-drop': /held: .*the buffer the worklet wrote \(\w+\), both channels of every frame, is what Mixer::render renders/,
  'sound-master-stale': /volume: .*a muted resume leaked queued samples/,
  'sound-wait': /live: .*a gap: the quantum/,
  'sound-simulation': /once: .*(the keys the worklet started and dropped are the delivery ledger's|no cue is repeated)/,
  'sound-fast': /stall: .*(the output does not stop|the late counter rises)/,
  'sound-hidden': /lifecycle: .*no sample is rendered while hidden/,
  'sound-eager': { build: /drift's host\.mjs is not what it bundles to with its sound glue deleted/ },
  'sound-refusal': /refusal: .*timed out/,
  'sound-reopen': /lifecycle: .*timed out/,
  'sound-swap': /held: .*the buffer the worklet wrote \(\w+\)/,
  'sound-offset': /held: .*the buffer the worklet wrote \(\w+\)/,
  'sound-suspend': /owner: .*a suspended session's output renders nothing/,
  'sound-close': /owner: .*(closing the game closes its context|timed out)/,
  'sound-hidden-open': /owner: .*an opening while hidden begins its history/,
  'sound-gesture-early': /early: .*timed out/,
  'sound-take-closed': /early: .*a cue raised before the context existed is kept for it, not dropped/,
  'sound-close-waits': /close: .*close did not resolve within 10 s/,
  'sound-close-import': /close-held-(arrives|fails): .*close did not resolve within 10 s/,
  'sound-close-unguarded': /close-held-arrives: .*arrives after closing starts nothing/,
  'sound-console-unheard': /sound-console: .*said once, with its fix/,
  'sound-import-unheard': /sound-refused: .*said once, with its fix/,
  'sound-activation-unread': /activated: .*timed out/,
  'sound-gate-kept': /early: .*the gate, once served, holds no listener/,
  'sound-unhooked': { build: /registers sound \(exact_game_audio::list\(\)\) and its wasm exports no sound hook/ },
  'sound-rollback': { build: /a delivery holds what a check build alone may: sound_hold/ },
  'delivery-linked': { build: /drift makes no reader and its wasm links the delivery queue/ },
  // The proof's own build of a page's module, which `export!` gives the proof's hooks, taken for a delivery.
  'proof-exported': { build: /a delivery holds what a check build alone may: exact_scenario_drive_buffer/ },
  'cap-unwritten': { check: LANTERN, reason: /nightly steer\.hz_zero/ },
  'hook-drops-payload': { check: LANTERN, reason: /stable lantern\.moths_range/ },
  'drop-barrier-case': /unknown message/,
  // A page's start (game/web/tests/start.mjs): the host takes any early worker, or leaves a failed start's running; the head
  // is written before a base, or its worker kept when no `open` took it.
  'early-any': /elsewhere: /,
  'start-kept': /(broken|absent): .*a start that failed/,
  'early-before-base': /base: /,
  'early-unended': /idle: .*a worker no open took ends as the page is hidden/,
  'head-pattern': /authored: .*opens/,
  'rename-advance-field': /invalid tick count/,
  // A page's description seeded: the first key of its table does nothing, or its start drops an argument; or no frame reaches its canvas.
  'key-does-nothing': { check: BELFRY, reason: /Belfry after ten seconds of its script differs from its pins/ },
  'start-dropped': { check: BELFRY, reason: /invalid U16; fix: supply a finite value within the declared range/ },
  'unpresented': { check: BELFRY, reason: /Belfry's first room: \d+ of \d+ pixels of the canvas .* the frame drawn is not what the canvas shows/ },
  'device-key-dropped': { check: GREYBOX, reason: /the page's walk at tick 133 differs from the native drive/ },
  'resume-always': { check: BELFRY, build: /resume_live export linked by a page with no store/ },
};
/** Refuses a declared seed with no expectation, and an expectation that names no declared seed. */
export function assertSeedsExpected(declared = [...seeds, ...pageSeeds], expected = expectations) {
  const missing = declared.filter(seed => !Object.hasOwn(expected, seed)), unknown = Object.keys(expected).filter(seed => !declared.includes(seed));
  assert.deepEqual({ missing, unknown }, { missing: [], unknown: [] }, 'every declared seed has one expectation, and every expectation a declared seed; fix: register it in game/web/tests/seeds.mjs');
}

/** Whether a seeded run failed as expected: its last reported failure, and everything it printed. */
export function refusedAsExpected(expected, reason, printed) {
  if (expected instanceof RegExp) return expected.test(reason);
  if (expected.build) return /build\.mjs/.test(reason) && expected.build.test(printed);
  return expected.reason.test(reason);
}

if (import.meta.main) {
  assertSeedsExpected();
  // Seeds named on the command line run alone; with none, every one runs.
  const only = process.argv.slice(2), results = [];
  const unknown = only.filter(seed => !Object.hasOwn(expectations, seed));
  assert.deepEqual(unknown, [], `unknown seed selector ${unknown.join(', ')}; fix: name one of ${Object.keys(expectations).join(', ')}`);
  for (const [seed, expected] of Object.entries(expectations).filter(([seed]) => !only.length || only.includes(seed))) {
    const child = Bun.spawn([process.execPath, expected.check ?? 'game/web/check.mjs', '--seed', seed], { stdout: 'pipe', stderr: 'pipe' });
    const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
    // The check's failure is the record with a reason that is not its cleanup's; its cleanup, read apart, must have passed.
    const records = (out + '\n' + err).split('\n').filter(s => s.startsWith('{"status":')).map(s => JSON.parse(s));
    const failure = records.find(r => r.status === 'FAIL' && r.reason && !('cleanup' in r)), cleanup = records.filter(r => 'cleanup' in r);
    assert.equal(code, 1, `${seed} must fail`);
    assert(failure && refusedAsExpected(expected, failure.reason, out + '\n' + err), `${seed} failed outside its acceptance: ${failure?.reason}`);
    assert(cleanup.every(r => r.cleanup === 'PASS'), `${seed}'s check did not clean up: ${JSON.stringify(cleanup)}`);
    results.push({ seed, status: 'REFUSED', reason: failure.reason.split('\n')[0] });
    console.log(JSON.stringify(results.at(-1)));
  }
  if (!only.length) await writeFile('game/web/seeds.json', JSON.stringify(results, null, 2) + '\n');
}
