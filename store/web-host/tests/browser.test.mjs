import { afterAll, expect, spyOn, test } from 'bun:test';
import { brotliCompressSync, constants } from 'node:zlib';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { browserMissing } from '../../../tools/browser/agent-playwright.mjs';
import { tool } from '../../../tools/browser/paths.mjs';
import { mutant, mutants, ownerSuite, stalls } from './owner-cases.mjs';
import { explore, load, sample } from './owner-model.mjs';
import { moved, told, unwhole, WHOLE, wide } from './owner-explorer.test.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const product = profile => join(target, 'wasm32-unknown-unknown', profile, 'exact_store_web_host.wasm');
const shipped = ['worker.mjs', 'session.mjs', 'file-layer.mjs'];
const scripts = new Set(['/worker.mjs', '/session.mjs', '/file-layer.mjs', '/tests/seed-worker.mjs',
  '/tests/counting-worker.mjs', '/tests/name-counts.mjs', '/tests/browser-cases.mjs', '/tests/own-cases.mjs',
  '/tests/open-cases.mjs', '/tests/queue-cases.mjs', '/tests/pool-size.mjs', '/owner.mjs', '/tests/owner-page.mjs',
  '/tests/owner-stub.mjs', '/tests/owner-eager.mjs', '/tests/memory-worker.mjs', '/tests/no-files.mjs', '/tests/flush-worker.mjs', '/tests/fresh-cases.mjs', '/tests/failing-worker.mjs']);

// How often a module was asked of any server of this file.
let fetches = 0;
function server() {
  return Bun.serve({hostname: '127.0.0.1', port: 0, async fetch({url}) {
    const path = new URL(url).pathname, seed = path.match(/^\/mutant\/(\d+)\.mjs$/);
    // A seeded owner: the owner's text with one expression changed (`owner-cases.mjs`).
    if (seed) return new Response(mutant(await Bun.file(new URL('../owner.mjs', import.meta.url)).text(), Number(seed[1])), {headers: {'Content-Type': 'text/javascript'}});
    if (path === '/') return new Response('<!doctype html><title>Byte store</title>', {headers: {'Content-Type': 'text/html'}});
    if (path === '/owner') return new Response('<!doctype html><title>Byte store owner</title><script type="module" src="/tests/owner-page.mjs"></script>', {headers: {'Content-Type': 'text/html'}});
    const dev = path.startsWith('/dev/');
    const file = dev ? path.slice(4) : path;
    if (file === '/store.wasm') fetches++;
    if (file === '/store.wasm') return new Response(Bun.file(product(dev ? 'debug' : 'web')), {headers: {'Content-Type': 'application/wasm'}});
    if (scripts.has(file)) {
      return new Response(Bun.file(new URL(`..${file}`, import.meta.url)), {headers: {'Content-Type': 'text/javascript'}});
    }
    return new Response(null, {status: 404});
  }});
}

// An engine over a profile directory of its own, removed when it closes.
async function persistent(engine, options = {}) {
  const playwright = await import('playwright-core');
  const profile = await mkdtemp(join(tmpdir(), `exact-store-${engine}-`));
  let context;
  try {
    context = await playwright[engine].launchPersistentContext(profile, {headless: true, ...options});
  } catch (error) {
    await rm(profile, {recursive: true, force: true});
    throw error;
  }
  return {
    newPage: () => context.newPage(),
    newContext: () => context,
    async close() {
      await context.close();
      await rm(profile, {recursive: true, force: true});
    },
  };
}

// Safari the application over the WebDriver protocol, through the system's `safaridriver`:
// one automation session, which is a window of Safari's own. The driver is absent off macOS
// and refuses a session where remote automation is not allowed: the engine is then missing.
async function openSafari() {
  const driver = Bun.which('safaridriver');
  if (!driver) return {missing: 'safaridriver is not on this system: Safari is driven on macOS only'};
  const probe = Bun.listen({hostname: '127.0.0.1', port: 0, socket: {data() {}}});
  const origin = `http://127.0.0.1:${probe.port}`;
  probe.stop(true);
  const child = Bun.spawn([driver, '-p', origin.split(':')[2]], {stdout: 'ignore', stderr: 'ignore'});
  const call = async (method, path, body) => {
    const response = await fetch(origin + path, {method, timeout: false, ...(body && {body: JSON.stringify(body)})});
    const {value} = await response.json();
    if (!response.ok) throw Error(`safaridriver ${method} ${path}: ${value?.error}: ${value?.message}`);
    return value;
  };
  const stop = async () => {
    child.kill();
    await child.exited;
  };
  let session;
  try {
    for (let tries = 0; ; tries++) {
      try {
        await call('GET', '/status');
        break;
      } catch (error) {
        if (tries === 50) throw error;
        await Bun.sleep(100);
      }
    }
    session = await call('POST', '/session', {capabilities: {alwaysMatch: {browserName: 'safari'}}});
  } catch (error) {
    await stop();
    return {missing: `Safari gave no automation session (${error.message}): allow it in Safari > Settings > Developer > ` +
      'Allow remote automation, or run `safaridriver --enable`'};
  }
  const path = `/session/${session.sessionId}`;
  return {
    browser: {version: () => session.capabilities.browserVersion},
    async newPage() {
      await call('POST', `${path}/timeouts`, {script: 900_000});
      return {
        goto: url => call('POST', `${path}/url`, {url}),
        // The function's source applied to the argument in the page: its promise's value,
        // as JSON, or its error's text, handed to the protocol's callback.
        async evaluate(fn, arg) {
          const {value, error} = await call('POST', `${path}/execute/async`, {args: [arg ?? null], script:
            `const done = arguments[1]; Promise.resolve(arguments[0]).then(${fn})` +
            // Safari's stack omits the assertion message.
            '.then(value => done({value}), error => done({error: [String(error), error?.stack].join("\\n")}));'});
          if (error !== undefined) throw Error(`safari: ${error}`);
          return value;
        },
      };
    },
    close: () => call('DELETE', path).finally(stop),
  };
}

// WebKit's ephemeral Playwright contexts expose the API but cannot open OPFS.
const openBrowser = engine => engine === 'webkit' ? persistent(engine) : suiteBrowser(engine);

// A private window in each engine a driver can open one in: how it is opened, what the
// window's own directory call says, and the store its open answers with (LLP 1172.026.004 §7).
// Chromium's off-the-record profile has the origin's file system. Firefox opens every
// window private under the preference. WebKit's ephemeral session is the driver's own
// context, which has no profile.
const privateWindows = {
  chromium: {directory: 'allowed', storage: 'opfs', window: () => suiteBrowser('chromium', {args: ['--incognito']})},
  firefox: {directory: 'SecurityError', storage: 'memory', window: () => persistent('firefox', {firefoxUserPrefs: {'browser.privatebrowsing.autostart': true}})},
  webkit: {directory: 'UnknownError', storage: 'memory', window: () => suiteBrowser('webkit')},
};

// Cargo names the reference example's executable, once a run: the unit's row has built it
// by then, and a run outside the row builds it here.
let named;
function reference() {
  named ??= tool(root, 'named', ['-p', 'exact-store-web-host', '--example', 'named']);
  const fixture = Bun.spawnSync([named]);
  if (fixture.exitCode !== 0) throw Error(`the named byte store reference failed: ${fixture.stderr.toString()}`);
  return JSON.parse(fixture.stdout.toString());
}

// The engines a run must have are named in `EXACT_STORE_ENGINES`, as the unit's row names
// them: a required engine that is missing fails, with the command that installs it, and a run
// that names engines runs only those, so two rows that split the engines run none twice. A run
// that names none runs each engine it finds and skips by name each one missing. Safari opens a
// window on the screen, so it runs only where it is named.
const known = ['chromium', 'firefox', 'webkit', 'safari'];
const required = (process.env.EXACT_STORE_ENGINES ?? '').split(',').filter(Boolean);
for (const engine of required) {
  if (!known.includes(engine)) throw Error(`EXACT_STORE_ENGINES names ${engine}, which is none of ${known}`);
}
// A defects run names the platform whose witness it reads in `EXACT_DEFECTS_PLATFORM`; it runs
// that platform's engine alone, and not the owner explorer, which prints no platform's witness.
const defects = process.env.EXACT_DEFECTS_PLATFORM;
const platforms = {'web-chrome': 'chromium', 'web-firefox': 'firefox', 'web-safari': 'safari'};
if (defects && !platforms[defects]) throw Error(`EXACT_DEFECTS_PLATFORM names ${defects}, which is none of ${Object.keys(platforms)}`);
const engines = known.filter(engine => (required.length === 0 || required.includes(engine)) && (!defects || platforms[defects] === engine));
const passed = [];
// The one line a reader of the run looks for: each engine whose cases passed, with its version.
afterAll(() => console.log(`byte store browser unit: passed in ${passed.join(', ') || 'no engine'}; ` +
  `not passed in ${engines.filter(engine => !passed.some(ran => ran.startsWith(engine))).join(', ') || 'none'}; ` +
  `required ${required.join(', ') || 'none'}`));

for (const engine of engines) {
  test(`${engine} browser byte store and seeded file faults`, async () => {
    const named = engine !== 'safari' || required.includes(engine);
    const safari = named && engine === 'safari' ? await openSafari() : null;
    const missing = !named ? 'it is not named in EXACT_STORE_ENGINES' : safari ? safari.missing : await browserMissing(engine);
    if (missing && required.includes(engine)) {
      throw Error(`${engine} is required (EXACT_STORE_ENGINES=${required}) and did not run: ${missing}`);
    }
    if (missing) {
      console.log(`${engine}: skipped, ${missing}`);
      return;
    }
    let site, browser = safari;
    try {
      for (const profile of ['web', 'debug']) if (!await Bun.file(product(profile)).exists()) {
        throw Error(`build the ${profile} store WebAssembly publication first`);
      }
      site = server();
      browser ??= await openBrowser(engine);
      const page = await browser.newPage();
      await page.goto(site.url.href);
      const started = performance.now();
      const result = await page.evaluate(async ({expected, measure, fill}) => {
        const release = await import('/tests/browser-cases.mjs');
        const dev = await import('/dev/tests/browser-cases.mjs');
        const checks = {release: await release.browserCases(expected), development: await dev.browserCases(expected)};
        const law = await dev.workLaw();
        return {checks, law, ...(measure ? {costs: await release.poolCosts(), takeBacks: await release.takeBacks(), readings: await release.readings(), openRates: await release.openRates()} : {}),
          ...(fill ? {fill: await release.fill(64000)} : {})};
      // The fill of 64,000 rows is read in Chromium alone: it is some 2,700 flushes.
      }, {expected: reference(), measure: process.env.EXACT_STORE_READINGS === '1',
        fill: process.env.EXACT_STORE_READINGS === '1' && engine === 'chromium'});
      // The superseded writer is refused over the origin's files on both builds: six claims
      // with its handles gone, five with them returned, and the seeded worker is caught.
      for (const build of ['release', 'development']) {
        const {gone, returned} = result.checks[build].writers;
        expect([gone.claims, returned.claims]).toEqual([6, 5]);
        expect(result.checks[build].faults).toContain('a superseded writer was acknowledged');
        if (result.checks[build].faults.includes('reopen lost an acknowledged strict row')) {
          if (engine === 'chromium') console.info(`seed refused: offset/chromium :: reopen lost an acknowledged strict row (${build})`);
          if (engine === 'firefox') console.info(`seed refused: offset/firefox :: reopen lost an acknowledged strict row (${build})`);
          if (engine === 'safari') console.info(`seed refused: offset/safari :: reopen lost an acknowledged strict row (${build})`);
        }
        // A module that lacks `debt`, and one that lacks `maintain`, were each refused at open
        // with all four requests answered; a worker that does not look is caught. After a
        // call of the worker's own that trapped, nine requests were answered and the module
        // was not entered again, and five after a file call that threw; a loop that lets
        // the throw out answered one of four, and one that forgets the failure a success.
        expect(result.checks[build].answered).toBe(8);
        expect(result.checks[build].own).toEqual({trap: {answered: 9, entered: 0}, file: {answered: 5, entered: 0}});
        // An open refused for its options, by the worker and by the module, and one for a
        // module without `debt`, each over a store that exists, left the lease free: the
        // next open in that worker was accepted, with the lease taken as it comes and 30 ms
        // after the module. A worker that releases before the lease's handle arrives is caught.
        const refusedOptions = ['TypeError: sliceBytes must be a u32', 'invalid byte store request'];
        expect(result.checks[build].refusedOpen).toEqual({shipped: refusedOptions, 'lease-late': refusedOptions,
          'lease-late-debt': ['Error: store.wasm has no debt export: publish it with this worker']});
        expect(result.checks[build].faults).toContain('an open after a refused open was answered Busy');
        // An open took no pool step and eight reads none: the store closed at once held its
        // first log alone. Left a second with no request, the worker's rest took the two
        // steps the open left, though the store owed no maintenance. A worker that never
        // rests is caught.
        expect(result.checks[build].left).toEqual([[2], [2, 3, 4]]);
        // An open said the store was new at a first open, after a destroy, after the
        // origin's files were removed, over names with no manifest, and in each new worker
        // of a memory store; and not new over a store opened before, committed to and
        // emptied, or in the same worker's memory. A window that refuses its directory as a
        // private one does was given the memory store, and that worker's store of the name
        // stayed its memory where the window then allowed the call: its destroy emptied the
        // memory and left the origin's store whole. A worker whose first open took the
        // origin's files was refused its destroy and its next open where the window then
        // refused the call, and so was a destroy in a worker that had opened nothing. A
        // window that refuses otherwise was refused, and so was one whose first file call is
        // refused. A worker that says new by the names it made is caught, and one that
        // answers every failure with memory.
        expect(result.checks[build].said).toEqual({
          told: {first: [true, 14], reopened: [false, 0], emptied: [false, 0], destroyed: [true, 0], removed: [true, 14], unwritten: [true, 0],
            memory: [true, false, true, false]},
          refused: {SecurityError: 'memory', 'once SecurityError': ['memory', 'memory', true], 'later SecurityError': ['opfs', 'HostFailure', 'HostFailure', 'HostFailure'],
            UnknownError: 'memory', 'once UnknownError': ['memory', 'memory', true], 'later UnknownError': ['opfs', 'HostFailure', 'HostFailure', 'HostFailure'], QuotaExceededError: 'Full', InvalidStateError: 'HostFailure',
            NotFoundError: 'HostFailure', AbortError: 'HostFailure', 'file SecurityError': 'HostFailure', 'file UnknownError': 'HostFailure'}});
        expect(result.checks[build].faults).toContain('an open after a destroy: [false,0] != [true,0]');
        expect(result.checks[build].faults).toContain('a refused first file call opened the memory store');
        expect(result.checks[build].faults).toContain('a store read and left a second holds the files [[2],[2]]');
        // A commit behind a pool step refused in a call of the worker's own was served
        // after the allowance was read again; a worker that reads after its reply is caught.
        // A burst wrote the same with and without the worker's settling, a store left alone
        // settled in the calls a page's maintenance makes, and a read during it waited for
        // no call; workers that never settle, settle in a burst's pauses or let no message
        // arrive between two calls are caught.
        for (const fault of ['a store left alone made 0 calls', 'bytes for its pauses',
          'a read did not arrive while a store left alone settled', 'reserved against the allowance read before it']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // A burst of 24 commits alone, posted a second after the origin's room fell under the
        // figure the worker held: one was accepted and 23 refused with no file call, after
        // one allowance read that no refusal asked for, and the browser's own estimate was
        // read once before the call of a store left alone a second after its open. A worker
        // that reads nothing before its own call, or after its own refused call, is caught.
        expect(result.checks[build].pace.fallen).toEqual({reads: 24, refused: 23, platform: 1});
        // Bursts of 96 and of 1,100 commits read the allowance at most once a second,
        // whatever calls the worker made; one whose every read looks a second old is caught.
        for (const fault of ['met the quota the origin lowered under a burst', 'the worker read its allowance',
          'a raised quota was not read after a call of the worker\'s own was refused']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // On an origin with no room for a pool file's unit, two calls at most followed a
        // commit and no rest was armed behind them, and one was armed behind the commit
        // served after the last refusal; a commit of more than half of a bound
        // over logs that held half was accepted the first time it was sent, the worker
        // having served it again behind the calls it was charged; and an estimate
        // that took two seconds of the worker's clock was awaited once in the calls of a
        // debt. A worker that does not see a refused pool step, left alone or behind a
        // request, one whose module says no debt is owed, one whose read is stamped at its
        // start and one that answers nothing are caught.
        expect(result.checks[build].pace.room.behind).toBeLessThanOrEqual(2);
        expect(result.checks[build].pace.size).toBe(1);
        expect(result.checks[build].pace.slow.reads).toBe(1);
        for (const fault of ['a store left alone on an origin with no room made', 'a rest was armed behind a refused call',
          'no rest was armed behind a commit served after a refused call',
          'a commit refused for its own size was sent', 'allowance reads in the',
          'the worker answered nothing for 300 ms with 1 requests pending (mute) after rest ok']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // An allowance that fell between two commits was read before the freeze, which did
        // not begin and made no file call; the calls of a worker opened over logs at nine
        // tenths of a bound began behind its open's reply, a commit posted with the open
        // was served before them, and an open of the settled store was followed by none;
        // and behind a refused call one call was tried again, which settled the store
        // where its room had returned, on the page's timer and on the worker's own five
        // seconds, and was the last where it had not. A worker that
        // answers the figure of its open, one that waits for its rest, one whose commit
        // waits for an open's calls, one that never tries again and one that tries
        // again for ever are caught.
        const {freeze, opened, retried} = result.checks[build].pace.room1;
        expect([freeze, retried[1]]).toEqual(['Full', 1]);
        expect(Math.min(opened.calls, retried[0], retried[2])).toBeGreaterThan(1);
        for (const fault of ['a freeze under an allowance that fell between two commits was answered',
          'no call of the worker\'s own followed an open', 'a commit posted with an open waited for the open\'s calls',
          'stayed unsettled though its room returned', 'behind the one retry a timer was armed']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // Behind a refused pool step one retry is armed: it makes the two calls of an
        // origin with no room, and goes on to a settled store, whose next reply carries no
        // refusal, where the room returned. A commit behind a refused open waits for the
        // whole charge of the commit before it. A worker that arms no retry there, one
        // that keeps a refusal across an accepted step and one whose commit goes ahead
        // behind any open are caught.
        const {step, behind, kept, ranged, slices} = result.checks[build].pace.later;
        // Each whole slice of a flush was one write of the run's file; a module that writes
        // a slice a block at a time is caught at eight.
        expect(slices).toBeGreaterThanOrEqual(5);
        expect(result.checks[build].faults).toContain('a maintenance slice made 8 writes');
        // One range over a run an earlier worker left unmerged began the worker's calls
        // with no request, on its own timers and with its rest held, and they wrote the
        // merge down; a module that never says work is in flight left them to the rest.
        expect(Math.min(ranged.platform, ranged.held)).toBeGreaterThan(0);
        expect(result.checks[build].faults).toContain('a range over a found run was followed by 0 calls of the worker\'s own before its rest');
        // A range whose read the origin refused midway, through the module's own export,
        // began those calls too, behind reads the origin had answered; a module that tells
        // the debt only of a range it answered began none until a range was answered whole.
        expect(Math.min(ranged.refused, ranged.answered)).toBeGreaterThan(0);
        expect(result.checks[build].faults).toContain('no range refused midway was followed by a call of the worker\'s own');
        expect([step[1], step[0] > 2, behind >= 100]).toEqual([2, true, true]);
        // A pool step refused in a call of the worker's own was carried by the next accepted
        // reply behind a request that was itself refused: a `space` behind a second open, on
        // a clock the page holds, and a commit behind a commit with no durability, on the
        // platform's. A worker whose refused reply swallows the step's refusal is caught.
        expect(kept).toEqual(['Busy,Full', 'ok,HostFailure,Full']);
        for (const replies of ['Busy,ok', 'ok,HostFailure,ok']) {
          expect(result.checks[build].faults).toContain(`a refused request swallowed a pool step's refusal: the replies behind it were ${replies}`);
        }
        for (const fault of ['no retry was armed behind a refused pool step', 'a pool step accepted behind a refused one left the worker stopped',
          'was not followed by the unit\'s call', 'a commit behind a refused open entered the module behind']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // Past two thirds of a bound, the worker's calls with no request waiting left the
        // store at rest with its rest held, and no commit entered the module behind more
        // than one of them; a worker that waits for its rest is caught.
        const {idle} = result.checks[build].pace;
        expect(idle.calls).toBeGreaterThan(0);
        expect(idle.ahead).toBeLessThanOrEqual(1);
        expect(idle.crossed).toBeLessThanOrEqual(1);
        expect(result.checks[build].faults).toContain('charged the worker made 0 and a maintenance request found more owed');
        expect(result.checks[build].faults).toContain('the commit behind the one that left the logs past two thirds of a bound waited for');
        // A commit whose reply was held, a close, an open and a read were answered in the
        // order posted, on the shipped worker and the instrumented one. A question of the
        // debt that threw behind a commit left all three requests answered, the commit
        // acknowledged and in the files. A commit of more than an open's logs left was
        // accepted behind the open's calls, and one the allowance held no flush for was
        // tried again behind the one call and answered `Busy`. A loop of light commits
        // under an allowance was answered `Busy` only while the module said no commit
        // waited. A worker that serves a close ahead of a held reply, one whose loop lets
        // the debt's throw out and one that tries no refused commit again are caught.
        const {queue} = result.checks[build].pace;
        expect([queue.close, queue.debt]).toEqual([[4, 4], 3]);
        expect(Math.min(...queue.calls, queue.allowed.accepted - 39, queue.allowed.busy)).toBeGreaterThan(0);
        for (const fault of ['were answered in the order close,commit,open,get', 'the worker answered 0 of 3 requests',
          'a commit of more than is left were answered ok,ok,Busy',
          'a commit refused where an open owed calls entered the module behind them: cm']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        for (const fault of ['a module without debt', 'the worker answered 1 of 4 requests',
          'after its own call failed the worker answered "a success"']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // An open of a whole store asked for the origin's directory once, listed its own once
        // and began its two storage reads before it held the lease, touched no file before
        // that, and opened fourteen handles;
        // it held the lease before the module's load settled, asked each file its length
        // once, read seven times, flushed its log and wrote and cut nothing. A refused second
        // writer made eight calls, the origin's directory, the module's load begun and settled,
        // the listing, the storage reads and the lease asked and refused, none on a file. A worker that reads
        // a slot before the lease is caught, and so are one that waits for the module before
        // it looks for its directory, one that asks each length again for its allowance and
        // one whose open flushes a pool file.
        expect(result.checks[build].order).toEqual({listings: 1, storage: 2, storageRoot: 1, handles: 14, sizes: 14, reads: 7, writes: 0, cuts: 0, flushes: 1, refused: 8});
        for (const fault of ['a file was touched before the lease was held: handle 1,handle 1 settled,file read',
          'the lease waited for the module', 'the calls of an open: {"cuts":0,"flushes":1,"handles":14,"listings":1,"reads":7,"sizes":28',
          'the calls of an open: {"cuts":0,"flushes":2']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // Without handles the writer's host could not read. With them it reads the epoch.
        expect(gone.twoHandles ? [] : gone.refusals).toEqual(gone.twoHandles ? [] : ['HostFailure', 'HostFailure']);
        expect(returned.refusals).toEqual(['Superseded', 'Superseded']);
        // A pool of four files was busy at its bound and recovered after a take-back, with
        // no name made. The two names made late are the ones the page itself removed.
        expect(result.checks[build].names).toMatchObject({late: 2, removed: 0});
        expect(result.checks[build].names.busy).toBeGreaterThan(0);
        expect(result.checks[build].names.admitted).toBeGreaterThanOrEqual(40);
        for (const fault of ['the pool at its bound did not recover after the take-back',
          'an admitted call met the quota', 'a raised quota was never seen',
          'a raised quota was not read between calls', 'an allowance read began on a commit\'s path',
          'an accepted commit\'s reply began an allowance read',
          'the origin\'s other usage was not seen a second after the last read']) {
          expect(result.checks[build].faults).toContain(fault);
        }
        // In 64 commits, each followed by a maintenance call, no allowance read began on a
        // commit's path, with the browser's own estimate and with the page's, on a clock
        // the page holds still.
        expect(result.checks[build].reads.platform.run.pending).toBe(0);
        expect(result.checks[build].reads.set).toEqual({opened: 1, run: {started: 0, pending: 0}});
      }
      console.log(`${engine} browser checks ${JSON.stringify(result)} ${(performance.now() - started).toFixed(1)} ms`);
      passed.push(`${engine} ${browser.browser?.version() ?? await page.evaluate(() => navigator.userAgent)}`);
    } finally {
      await browser?.close();
      site?.stop(true);
    }
  // Firefox on Linux syncs its name database in fourteen transactions at an open and
  // sixteen to twenty at a close (LLP 1172.026.004.000 §1), about a second for the pair,
  // and the paced fills flush each of their one-row commits.
  }, 900_000);
}

// One page owns the store and yields it (INTERFACE.md, "The owner in the page"): two pages of
// one profile in each engine, on the release and the development module. Every case passes,
// each seed is refused by its case in the words of its own fault, and the stub owner, which
// opens and never yields, is refused by every case that needs an owner. A seed and the stub
// are refused behind an event: one refused only where a wait hung to its guard fails by name.
// No case takes a bound from the engine's clock, which is read first and printed as the least, the middle and the
// most of its readings in ms, over `EXACT_STORE_OWNER_CLOCK` workers where that is set, behind
// the profile's first open, which is printed and is none of them.
// Safari's automation session is one window, so it runs none of this.
// `EXACT_STORE_OWNER_STALL=ms,one,seed` runs them on a machine that stalls (`stalls` in
// `owner-cases.mjs`): one in `one` (500 unless stated) of the test's calls to a page, of a
// worker's replies and of its ends is held back `ms`, behind a clock that read no stall. The
// verdicts are the same; the line printed says the seed, of the hour unless stated, and how
// many were held.
const ownerModule = process.env.EXACT_STORE_OWNER ?? '/owner.mjs';
const [stallMs, stallOne, stallSeed] = (process.env.EXACT_STORE_OWNER_STALL ?? '').split(',').map(Number);
for (const engine of engines.filter(engine => engine !== 'safari')) {
  test(`${engine} pages hand the byte store over, and seeded owners are refused`, async () => {
    const missing = await browserMissing(engine);
    if (missing && required.includes(engine)) {
      throw Error(`${engine} is required (EXACT_STORE_ENGINES=${required}) and did not run: ${missing}`);
    }
    if (missing) {
      console.log(`${engine}: skipped, ${missing}`);
      return;
    }
    const stall = stallMs > 0 ? stalls(stallMs, stallOne || 500, stallSeed || Date.now() % 2 ** 31) : undefined;
    let site, browser;
    try {
      site = server();
      browser = await openBrowser(engine);
      const context = await browser.newContext(), origin = site.url.href, result = {};
      // Every seed's text is in the owner exactly once, or the check fails here, by its name.
      const text = await Bun.file(new URL('../owner.mjs', import.meta.url)).text();
      mutants.forEach((_, index) => mutant(text, index));
      // A refusal is behind an event. A wait that hung to its guard is none: it is refused here.
      const refused = (suite, name, kinds) => suite.run(name, kinds).then(() => 'passed', error => {
        if (error.hung) throw Error(`${name} refused ${JSON.stringify(kinds)} only by a wait that hung: ${error.message}`);
        return error.message;
      });
      // Chromium says why a page was not kept in its back/forward cache, over its protocol.
      const reasons = engine !== 'chromium' ? undefined : async page => {
        const session = await context.newCDPSession(page), said = [];
        session.on('Page.backForwardCacheNotUsed', event => said.push(...event.notRestoredExplanations.map(each => each.reason)));
        await session.send('Page.enable');
        return () => said;
      };
      for (const dev of [false, true]) {
        const suite = ownerSuite({context, origin, dev, tag: engine, module: ownerModule, stall, reasons, fetched: () => fetches, samples: Number(process.env.EXACT_STORE_OWNER_CLOCK ?? 2)});
        const sound = {}, seeds = {}, stub = {}, clock = (await suite.clock()).readings;
        for (const name of suite.names) sound[name] = await suite.run(name);
        const quick = ownerSuite({context, origin, dev, tag: `${engine}-seeded`, module: ownerModule, stall});
        for (const [title, name, kinds, words] of suite.seeds) {
          seeds[title] = await refused(quick, name, kinds);
          if (!seeds[title].includes(words)) throw Error(`${title} was not refused by ${name} for its own reason: ${seeds[title]}`);
        }
        for (const name of dev ? [] : suite.stubbed) {
          stub[name] = await refused(quick, name, {a: {module: '/tests/owner-stub.mjs'}});
          if (stub[name] === 'passed') throw Error(`the stub owner, which never yields, passed ${name}`);
        }
        // The seed of that refusal: a case that reads nothing behind the stub's not yielding
        // refuses it only where its wait hangs, here to a guard of 300 ms, and says so.
        const short = ownerSuite({context, origin, dev, tag: `${engine}-hung`, module: ownerModule, hang: 300, stall});
        const hung = await short.run('refusedBarrier', {a: {module: '/tests/owner-stub.mjs'}}).then(() => 'passed', error => error.hung ?? error.message);
        if (hung !== true) throw Error(`the stub owner in a case that orders nothing was not refused by a wait that hung: ${hung}`);
        result[dev ? 'development' : 'release'] = {clock, sound, seeds, stub};
      }
      if (stall) result.stall = {ms: stall.ms, one: stall.one, seed: stall.seed, held: stall.held + stall.pages};
      console.log(`${engine} owner checks ${JSON.stringify(result)}`);
    } catch (error) {
      if (stall) error.message += ` (EXACT_STORE_OWNER_STALL=${stall.ms},${stall.one},${stall.seed}, ${stall.held + stall.pages} held)`;
      throw error;
    } finally {
      await browser?.close();
      site?.stop(true);
    }
  // The timeout ends a hang in a call that has no guard of its own, and is no budget: an
  // hour, as below, where the three engines take one to four minutes each.
  }, 3_600_000);
}

// The owner's explorer beyond its own unit's bound (`owner-explorer.test.mjs`, whose three
// checks run here too): wider rows to schedules of 200 steps, which the longest of them, two
// pages that take turns at a `Busy` open while a lease lags, is under; and 20,000 schedules of
// three pages sampled from a seed of the hour, which is printed. A row is explored whole, and
// refused by its name where it is cut, unless the list states its cap: the line printed names
// each row with its states, whole or capped. The rows of `moved` are whole, each by name, and
// a row cut at a cap it does not state is seen refused. The timeout ends a hang and is no
// budget: an hour, seven times the 475 s the check takes beside a load of twice a machine's
// cores, and the least the hourly tier gives a whole row before it ends one.
// It needs no engine, so of two runs that split the engines only the one with Chromium runs it.
test.if(!defects && (required.length === 0 || required.includes('chromium')))('the owner holds its laws in wider interleavings', async () => {
  const make = load(await Bun.file(new URL('../owner.mjs', import.meta.url)).text()), sum = {states: 0, interleavings: 0}, whole = {}, capped = {}, faults = [];
  for (const [title, scenario, cap] of wide) {
    const began = performance.now(), result = await explore(make, scenario, {states: cap ?? WHOLE, depth: 200}), fault = unwhole(title, cap, result);
    if (result.found.size) throw Error(`${title}:\n${told(result.found)}`);
    if (fault) faults.push(fault);
    sum.states += result.states;
    sum.interleavings += result.runs;
    (result.whole ? whole : capped)[title] = [result.states, Math.round((performance.now() - began) / 1000)];
  }
  for (const title of moved) if (!whole[title]) faults.push(`${title} is a row the build's own unit has no time for, and was not explored whole`);
  const [title, scenario] = wide.find(row => row[0] === moved[0]);
  expect(unwhole(title, undefined, await explore(make, scenario, {states: 100}))).toBe(`${title} was not explored whole: it was cut at 100 states`);
  const seed = Number(process.env.EXACT_STORE_OWNER_SEED ?? Date.now() % 2 ** 31);
  const sampled = await sample(make, {pages: [{focused: true}, {}, {}], events: 10, faults: 2, late: 3, memory: seed % 2 ? ['B0'] : []}, {seed, walks: 20000, steps: 80});
  console.log(`store owner explorer, wider ${JSON.stringify({...sum, rows: wide.length, whole, capped, seed, walks: sampled.walks, steps: sampled.taken})}`);
  if (faults.length) throw Error(faults.join('\n'));
  if (sampled.found.size) throw Error(`seed ${seed}:\n${told(sampled.found)}`);
  expect(sum.states).toBeGreaterThan(100000);
}, 3_600_000);

// A name is made only once the module and the options are accepted (INTERFACE.md), in the
// memory fallback as in the origin's files: a refused open of a new name leaves nothing
// for an open that makes none to find. A file system that makes its directory before it
// waits for the acceptance is caught.
for (const [engine, {directory, storage, window}] of Object.entries(privateWindows).filter(([engine]) => engines.includes(engine))) {
  test(`${engine} private window is given the store its directory call allows`, async () => {
    const missing = await browserMissing(engine);
    if (missing && required.includes(engine)) throw Error(`${engine} is required (EXACT_STORE_ENGINES=${required}) and did not run: ${missing}`);
    if (missing) return console.log(`${engine} private window: skipped, ${missing}`);
    const site = server();
    let browser;
    try {
      browser = await window();
      const context = browser.newContext ? await browser.newContext() : browser, page = await context.newPage();
      await page.goto(site.url.href);
      const answers = await page.evaluate(async () => {
        const release = await import('/tests/browser-cases.mjs'), dev = await import('/dev/tests/browser-cases.mjs');
        return {release: await release.privateWindow(), development: await dev.privateWindow()};
      });
      // The first open is new, the second in its worker is not, and a new worker's is new
      // where the store is that worker's memory. A destroy in a worker that opened no store
      // of the name is the origin's, and fails where the window refuses its directory.
      const wanted = {directory, storage, fresh: [true, false, storage === 'memory'], unopened: storage === 'memory' ? 'HostFailure' : 'ok'};
      expect(answers).toEqual({release: wanted, development: wanted});
      // The owner in a window whose store is its worker's memory holds it as one: two
      // pages of the window, the shipped worker, no lock and no yield.
      for (const dev of storage === 'memory' ? [false, true] : []) {
        expect(await ownerSuite({context, origin: site.url.href, dev, tag: `${engine}-private`}).run('memory', {window: true})).toBe('memory');
      }
      // Its `destroy()` ends that worker's memory with nothing posted, in a window whose
      // directory call the driver refuses once: the origin's store of that name is whole.
      for (const dev of storage === 'opfs' ? [false, true] : []) {
        expect(await ownerSuite({context, origin: site.url.href, dev, tag: `${engine}-private`}).run('memoryDestroy')).toEqual({answered: 'ok', posted: 'open,commit'});
      }
      console.log(`${engine} private window: ${JSON.stringify(wanted)}`);
    } finally {
      await browser?.close();
      site.stop(true);
    }
  }, 120_000);
}

test('a refused open of a new name leaves no memory store, and one made early is caught', async () => {
  const {fileSystem} = await import('../file-layer.mjs');
  const left = async directory => {
    const refused = Promise.reject(Error('the options were refused'));
    // The session's open: the directory, then its load, and the refusal ends one of them.
    const open = async () => (await directory('new', refused))?.load(refused);
    await expect(open()).rejects.toThrow('the options were refused');
    return directory('new', false);
  };
  const sound = fileSystem({navigator: {}});
  expect(await left(sound)).toBe(null);
  expect(await sound('new', Promise.resolve(12))).not.toBe(null);
  expect(await sound('new', false)).not.toBe(null);
  // The same in a window that has the directory call and refuses it as a private one does.
  // With no memory store of the name, a call that makes none, as a destroy's is, fails with
  // the directory's refusal; an accepted open takes the memory store, and no call for that
  // name asks the directory again. A call refused under another name is the open's failure.
  let asked = 0;
  const refusing = name => fileSystem({FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
    navigator: {storage: {getDirectory: () => Promise.reject(new DOMException(`call ${++asked}`, name))}}});
  for (const name of ['SecurityError', 'UnknownError']) {
    const refused = refusing(name), before = asked;
    await expect(left(refused)).rejects.toThrow(`call ${before + 2}`);
    expect((await refused('new', Promise.resolve(12))).info.storage).toBe('memory');
    expect(await refused('new', false)).not.toBe(null);
    expect((await refused('new', Promise.resolve(12))).info.storage).toBe('memory');
    expect(asked - before).toBe(3);
    await expect(refused('other', false)).rejects.toThrow(`call ${before + 4}`);
  }
  const next = `call ${asked + 1}`;
  await expect(refusing('NotAllowedError')('new', Promise.resolve(12))).rejects.toThrow(next);
  // A store's kind is taken where the open's module and options are accepted, as its name
  // is made: an open the window allowed its directory and the options refused leaves no
  // record, and the next open, which the window refuses, takes the memory store. Behind an
  // accepted open the same refusal is the open's failure.
  for (const accepted of [false, true]) {
    let calls = 0;
    const absent = async () => { throw new DOMException('no such directory', 'NotFoundError'); };
    const later = fileSystem({FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}}, navigator: {storage: {getDirectory: () =>
      calls++ ? Promise.reject(new DOMException('refused later', 'SecurityError')) : Promise.resolve({getDirectoryHandle: (name, options) => options ? {} : absent()})}}});
    const first = later('kind', accepted ? Promise.resolve(12) : Promise.reject(Error('the options were refused')));
    if (accepted) expect((await first).info.storage).toBe('opfs');
    else await expect(first).rejects.toThrow('the options were refused');
    const second = later('kind', Promise.resolve(12));
    if (accepted) await expect(second).rejects.toThrow('refused later');
    else expect((await second).info.storage).toBe('memory');
  }
  const early = fileSystem({navigator: {}});
  const seeded = async (name, create) => {
    const files = await early(name, create && Promise.resolve(12));
    await create;
    return files;
  };
  expect(await left(seeded)).not.toBe(null);
});

test('the optional store fits its source and shipped byte ceilings, including seeded growth', async () => {
  const texts = await Promise.all(shipped.map(name => Bun.file(new URL(`../${name}`, import.meta.url)).text()));
  const wasm = Buffer.from(await Bun.file(product('web')).arrayBuffer());
  const brotli = bytes => brotliCompressSync(bytes, {params: {
    [constants.BROTLI_PARAM_QUALITY]: 11,
    [constants.BROTLI_PARAM_LGWIN]: 22,
  }}).byteLength;
  const js = texts.map(text => Buffer.from(text));
  const lines = texts.reduce((count, text) => count + (text.match(/\n/g)?.length ?? 0) + Number(text.length > 0 && !text.endsWith('\n')), 0);
  const size = {
    lines, wasmRaw: wasm.byteLength, wasmBrotli: brotli(wasm),
    jsRaw: js.reduce((count, file) => count + file.byteLength, 0),
    jsBrotli: js.reduce((count, file) => count + brotli(file), 0),
  };
  const check = ({lines, wasmBrotli, jsBrotli}) => {
    if (lines > 500) throw Error('JavaScript exceeds 500 lines');
    if (wasmBrotli + jsBrotli > 65536) throw Error('store publication exceeds 64 KiB Brotli');
  };
  expect(() => check({...size, lines: 501})).toThrow('JavaScript exceeds 500 lines');
  expect(() => check({...size, wasmBrotli: 65537 - size.jsBrotli})).toThrow('store publication exceeds 64 KiB Brotli');
  // The working budget, under the ceiling. The pool of files and its unit cost 2,711 bytes
  // against the build before them, which was 40,808. The writer check before a rewrite
  // slice and before a pool step, the pool step retried in its own file, the refusal of a
  // lost slot name and the allowance read again after a reply cost 1,058 more. A run's
  // index as a tree of pages read on demand costs 3,031 more: the page rule, the path a
  // read holds, the cache of pages and the writer's levels (LLP 1172.026.004.000 §7). A
  // list of up to four runs costs 3,248 more: the list in the manifest and its order at
  // open, deletes in a run, the filter in each leaf entry, the merge of every listed run
  // in a range and in a job, and a job over a stretch of the list. The policy over that
  // list costs 1,596 more, which raises the share from 51 KiB to 52: the freeze's three
  // constants, a run's level, the flush's and the merge's choice, a second job in flight,
  // the bound on what an open replays, the deletes that owe a merge down and the open
  // from manifests already read. The pace of maintenance costs 540 more, which raises the
  // share from 52 KiB to 53: the debt and its export, what the store reports for it, and
  // the worker's queue with its own calls (LLP 1172.026.004 §5). An open's refusal of a
  // module without an export that queue calls costs 115 more. A replay that gathers its
  // handles and orders them once costs 1,219 more, which raises the share to 54 KiB: the
  // merge of rising runs beside the first eight bytes of each key, the leaves cut from the
  // result, and a checksum step of sixteen tables where it was eight. A worker that answers
  // every request after a call of its own did not return, and an open that lists its names
  // while it takes the lease, cost 294 more, which raises the share to 55 KiB; the module's
  // bytes differ by a few tens between the hosts that build it. A charge that grows with
  // the store, the pool's count of the bytes it holds, the refusals the debt keeps, the
  // worker's settling of a store left alone and its read of the allowance behind a refused
  // step cost 757 more, inside that share (LLP 1172.026.004 §5). Its reads of the allowance
  // before a call of its own and after one that was refused cost 105 more, inside it. A
  // refused pool step taken as a refused call, the charge of a commit refused for its own
  // size, a rest that is not armed behind a refused call and an allowance read stamped
  // when it completes, one at a time, cost 362 more, which raises the share to 56 KiB. A
  // pool file's record kept through the pool's own calls, a refused open that waits for
  // its files' load and a memory directory made after acceptance cost 163 more, inside it.
  // The allowance asked before a freeze and a merge begin, an open that owes a flush where
  // its logs are past two thirds of a bound, and the one call tried again behind a refused
  // one cost 207 more, inside it: 14 fewer in the module and 221 in the worker. Work in
  // flight that is done when no request waits, half of it counted against the charges
  // behind it, costs 92 more, which raises the share to 57 KiB. A header of a later build
  // of format 1 refused as a format, an allowance asked again where the host stated none,
  // the files handed back counted from its first figure and the one ask before a
  // maintenance call is routed cost 100 more, in the module, inside that share
  // (LLP 1172.026.004.000 §4; LLP 1172.026.004 §5). A destroy that reads the header of
  // each file the manifest names, a commit that carries its one ask of the host and a
  // step's refusal kept across a refused reply cost 372 more, inside it: 336 in the
  // module and 36 in the worker (LLP 1172.026.004.000 §6). The merge down a run owes by
  // its stretch of deletes and by its share of the run below, and a range that starts
  // the merge it left owed, raise the share to 58 KiB: the range's part, with a run's
  // figure held to the deletes it holds and the pace's word that maintenance owes work,
  // costs 166 more, in the module (LLP 1172.026.004 §5). A list of up to six runs, a
  // flush that writes a run of its own and the join of the newest level's runs, with a
  // slice's one write and the tables a job checks its blocks by, cost 582 more, in the
  // module, which raises the share to 59 KiB (LLP 1172.026.004 §5). A reply held behind
  // the calls its commit owes and a light commit that does not wait cost 346 more, inside
  // it: 103 in the module and 243 in the worker (LLP 1172.026.004 §5).
  const workingBudget = 59255;
  const lean = ({wasmBrotli, jsBrotli}) => {
    if (wasmBrotli + jsBrotli > workingBudget) throw Error(`store publication exceeds ${workingBudget} Brotli bytes`);
  };
  expect(() => lean({...size, wasmBrotli: workingBudget + 1 - size.jsBrotli})).toThrow(`exceeds ${workingBudget} Brotli bytes`);
  console.log(`store publication ${JSON.stringify(size)}`);
  check(size);
  lean(size);
  // The owner is a page's module, outside the worker's lines and the publication's bytes,
  // within 172 lines of its own (INTERFACE.md, "The owner in the page").
  const text = await Bun.file(new URL('../owner.mjs', import.meta.url)).text();
  const owner = {lines: text.split('\n').length - Number(text.endsWith('\n')), raw: Buffer.byteLength(text), brotli: brotli(Buffer.from(text))};
  const small = ({lines}) => {
    if (lines > 172) throw Error('the owner exceeds 172 lines');
  };
  expect(() => small({lines: 173})).toThrow('the owner exceeds 172 lines');
  console.log(`store owner ${JSON.stringify(owner)}`);
  small(owner);
  // A seed of the owner is its text with one expression changed (`owner-cases.mjs`): each
  // seed's text is in the owner once, and one that is absent or found twice is refused by name.
  mutants.forEach((_, index) => mutant(text, index));
  expect(() => mutant(text.replace(mutants[0][2], ''), 0)).toThrow('holds 0 times');
  expect(() => mutant(text + mutants[0][2], 0)).toThrow('holds 2 times');
});

test('namesOf refuses negative, fractional, and non-finite foreign filenames', async () => {
  const {fileSystem} = await import('../file-layer.mjs');
  const makeScope = initial => {
    const entries = new Map(initial.map(name => [name, new Uint8Array(0)]));
    let listCalls = 0;
    const fileHandle = name => ({
      kind: 'file',
      async createSyncAccessHandle() {
        return {
          getSize: () => entries.get(name).byteLength,
          read(out, {at}) { const b = entries.get(name); const n = Math.min(out.byteLength, Math.max(0, b.byteLength - at)); out.set(b.subarray(at, at + n)); return n; },
          write(bytes, {at}) { const prev = entries.get(name); const next = new Uint8Array(Math.max(prev.byteLength, at + bytes.byteLength)); next.set(prev); next.set(bytes, at); entries.set(name, next); return bytes.byteLength; },
          truncate(len) { entries.set(name, entries.get(name).slice(0, len)); },
          flush() {}, close() {},
        };
      },
    });
    const dir = {
      async *entries() { listCalls++; for (const name of entries.keys()) yield [name, fileHandle(name)]; },
      async getFileHandle(name, opts) {
        if (!entries.has(name)) {
          if (!opts?.create) throw new DOMException('not found', 'NotFoundError');
          entries.set(name, new Uint8Array(0));
        }
        return fileHandle(name);
      },
    };
    const scope = {
      FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
      navigator: {storage: {getDirectory: async () => ({getDirectoryHandle: async () => dir}), persisted: async () => false, estimate: async () => ({quota: 1 << 24, usage: 0})}},
    };
    return {scope, entries, lists: () => listCalls};
  };
  const valid = ['0', '1', ...Array.from({length: 12}, (_, i) => `p${i}`)];
  const invalid = ['-1', '0.5', '1.5', '-Infinity', 'p0.5', 'p11.5'];
  for (const bad of invalid) {
    // Alone in directory.
    const alone = makeScope([bad]);
    const filesAlone = await fileSystem(alone.scope)('store', Promise.resolve(12));
    await expect(filesAlone.load(Promise.resolve(12))).rejects.toEqual({kind: 'NotAByteStore'});
    // Alongside a complete set of valid store files.
    const mixed = makeScope([...valid, bad]);
    const filesMixed = await fileSystem(mixed.scope)('store', Promise.resolve(12));
    await expect(filesMixed.load(Promise.resolve(12))).rejects.toEqual({kind: 'NotAByteStore'});
    // Missing p11 alongside a bad name must be refused as NotAByteStore (not inflate found.size).
    const partial = makeScope([...valid.slice(0, -1), bad]);
    const filesPartial = await fileSystem(partial.scope)('store', Promise.resolve(12));
    await expect(filesPartial.load(Promise.resolve(12))).rejects.toEqual({kind: 'NotAByteStore'});
  }
});

const existingNames = ['0', '1', ...Array.from({length: 12}, (_, index) => `p${index}`)];
const afterTurn = () => new Promise(resolve => setTimeout(resolve, 0));

async function heldOpen(listed, {onList = () => {}, gates = new Map(), deny = null,
  missLease = false, nonFile = null} = {}) {
  const {fileSystem} = await import('../file-layer.mjs');
  const module = Promise.withResolvers();
  const names = new Set(listed);
  const acquired = [], closed = [], made = [], enumerated = [];
  let lists = 0, touches = 0;
  const touch = () => { touches++; };
  const entry = name => ({
    kind: name === nonFile ? 'directory' : 'file',
    async createSyncAccessHandle() {
      acquired.push(name);
      await gates.get(name);
      if (deny === name) {
        deny = null;
        throw new DOMException('handle refused', 'InvalidStateError');
      }
      return {getSize() { touch(); return 1; }, read: touch, write: touch, truncate: touch,
        flush: touch, close() { closed.push(name); }};
    },
  });
  const directory = {
    async *entries() {
      const snapshot = [...names];
      onList(++lists, names);
      for (const name of snapshot) {
        enumerated.push(name);
        yield [name, entry(name)];
      }
    },
    async getFileHandle(name, options) {
      if (missLease && name === '0') {
        missLease = false;
        throw new DOMException('lease was not listed', 'NotFoundError');
      }
      if (options?.create) {
        names.add(name);
        made.push(name);
      }
      if (!names.has(name)) throw new DOMException('missing name', 'NotFoundError');
      return entry(name);
    },
  };
  const scope = {
    FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
    navigator: {storage: {getDirectory: async () => ({
      getDirectoryHandle: async () => directory,
    })}},
  };
  const files = await fileSystem(scope)('store', module.promise);
  const result = files.load(module.promise).finally(() => files.release());
  result.catch(() => {});
  return {module, result, acquired, closed, made, enumerated, touches: () => touches, lists: () => lists};
}

test('existing handles open under the lease while the module loads', async () => {
  const wasm = await loadWasm('web', () => { throw Error('reading the pool count touched files'); });
  const pool = wasm.pool();
  const listed = ['0', '1', ...Array.from({length: pool}, (_, index) => `p${index}`)];
  const lease = Promise.withResolvers();
  const open = await heldOpen(listed, {gates: new Map([['0', lease.promise]])});
  await afterTurn();
  expect(open.acquired).toEqual(['0']);
  lease.resolve();
  await afterTurn();
  expect(open.acquired).toEqual(listed);
  expect(open.touches()).toBe(0);
  open.module.resolve(pool);
  await open.result;
  expect(open.made).toEqual([]);
  expect(open.closed.at(-1)).toBe('0');
  expect(open.closed.slice().sort()).toEqual(listed.slice().sort());
  expect(open.lists()).toBe(1);
});

test('a census must not pass a lease that its first lookup missed', async () => {
  const lease = Promise.withResolvers();
  const open = await heldOpen(existingNames, {missLease: true, gates: new Map([['0', lease.promise]])});
  await afterTurn();
  expect(open.acquired).toEqual([]);
  open.module.resolve(12);
  await afterTurn();
  expect(open.acquired).toEqual(['0']);
  lease.resolve();
  await open.result;
  expect(open.acquired).toEqual(existingNames);
  expect(open.made).toEqual([]);
});

test('a refused module keeps the lease until every early acquisition settles', async () => {
  const handle = Promise.withResolvers();
  const open = await heldOpen(existingNames, {gates: new Map([['p11', handle.promise]])});
  await afterTurn();
  expect(open.acquired).toEqual(existingNames);
  open.module.reject(Error('module refused'));
  await afterTurn();
  expect(open.closed).toEqual([]);
  handle.resolve();
  await expect(open.result).rejects.toThrow('module refused');
  expect(open.touches()).toBe(0);
  expect(open.closed.at(-1)).toBe('0');
  expect(open.closed.slice().sort()).toEqual(existingNames.slice().sort());
});

test('early listing is bounded and checked against the accepted module count', async () => {
  const tooMany = ['0', '1', ...Array.from({length: 100}, (_, index) => `p${index}`)];
  const large = await heldOpen(tooMany);
  await afterTurn();
  expect(large.enumerated).toEqual(tooMany.slice(0, 15));
  expect(large.acquired).toEqual(['0']);
  large.module.resolve(12);
  await expect(large.result).rejects.toEqual({kind: 'NotAByteStore'});
  expect(large.enumerated).toEqual(tooMany.slice(0, 15));

  for (const names of [existingNames, existingNames.slice(1)]) {
    const narrow = await heldOpen(names);
    narrow.module.resolve(4);
    await expect(narrow.result).rejects.toEqual({kind: 'NotAByteStore'});
    expect(narrow.made).toEqual([]);
    expect(narrow.touches()).toBe(0);
  }

  const refreshed = await heldOpen(existingNames.slice(0, 5), {
    onList(list, names) { if (list === 1) names.add('p4'); },
  });
  refreshed.module.resolve(4);
  await expect(refreshed.result).rejects.toEqual({kind: 'NotAByteStore'});
  expect(refreshed.lists()).toBe(2);
  expect(refreshed.acquired).toEqual(['0']);
  expect(refreshed.made).toEqual([]);
});

test('a complete group refuses an alias or a directory named for a pool file', async () => {
  for (const [names, nonFile] of [[existingNames.concat('p00'), null], [existingNames, 'p11']]) {
    const open = await heldOpen(names, {nonFile});
    open.module.resolve(12);
    await expect(open.result).rejects.toEqual({kind: 'NotAByteStore'});
    expect(open.acquired).toEqual(['0']);
    expect(open.made).toEqual([]);
  }
});

test('an incomplete listing acquires the checked names after the census is refreshed', async () => {
  for (const extra of [[], ['p12']]) {
    const open = await heldOpen([...existingNames.slice(0, -1), ...extra], {
      onList(list, names) { if (list === 1) names.add('p11'); },
    });
    open.module.resolve(12 + extra.length);
    await open.result;
    expect(open.lists()).toBe(2);
    expect(open.made).toEqual([]);
    expect(open.acquired).toEqual([...existingNames, ...extra]);
  }
});

test('an early handle refusal is reported without a second acquisition or a file call', async () => {
  const open = await heldOpen(existingNames, {deny: 'p11'});
  await afterTurn();
  expect(open.acquired).toEqual(existingNames);
  open.module.resolve(12);
  await expect(open.result).rejects.toEqual({kind: 'Busy'});
  expect(open.acquired).toEqual(existingNames);
  expect(open.made).toEqual([]);
  expect(open.touches()).toBe(0);
  expect(open.closed.at(-1)).toBe('0');
  expect(open.closed.slice().sort()).toEqual(existingNames.filter(name => name !== 'p11').sort());
});

const crc32c = bytes => {
  let crc = -1;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0x82f63b78 & -(crc & 1));
  }
  return ~crc >>> 0;
};
const makeHandles = () => {
  const data = new Map(Array.from({length: 14}, (_, i) => [i, new Uint8Array(0)]));
  const handles = new Map(Array.from({length: 14}, (_, i) => [i, {
    getSize: () => data.get(i).byteLength,
    read(out, {at}) { const b = data.get(i); const n = Math.min(out.byteLength, Math.max(0, b.byteLength - at)); out.set(b.subarray(at, at + n)); return n; },
    write(bytes, {at}) { const prev = data.get(i); const next = new Uint8Array(Math.max(prev.byteLength, at + bytes.byteLength)); next.set(prev); next.set(bytes, at); data.set(i, next); return bytes.byteLength; },
    truncate(len) { data.set(i, data.get(i).slice(0, len)); },
    flush() {}, close() {},
  }]));
  return {data, files: {handles, first: [], info: {allowance: null}}};
};
const loadWasm = async (profile, getFiles) => {
  const {fileImports} = await import('../file-layer.mjs');
  const bytes = await Bun.file(product(profile)).arrayBuffer();
  let wasm;
  const view = (ptr, len) => new Uint8Array(wasm.memory.buffer, ptr >>> 0, len >>> 0);
  const {instance} = await WebAssembly.instantiate(bytes, {
    host: {...fileImports(getFiles, view), visit: () => 1},
  });
  wasm = instance.exports;
  return wasm;
};

test('a session answers a refused open after releasing every acquired handle', async () => {
  const {serve} = await import('../session.mjs');
  const wasm = await loadWasm('web', () => { throw Error('reading the pool count touched files'); });
  const names = ['0', '1', ...Array.from({length: wasm.pool()}, (_, index) => `p${index}`)];
  const lateName = names.at(-1), deniedName = 'p0';
  const late = Promise.withResolvers(), requested = Promise.withResolvers(), reply = Promise.withResolvers();
  const acquired = [], closed = [], sent = [], touched = [];
  let census = 0;
  const entry = name => ({
    kind: 'file',
    async createSyncAccessHandle() {
      acquired.push(name);
      if (name === deniedName) throw new DOMException('handle refused', 'InvalidStateError');
      if (name === lateName) {
        requested.resolve();
        await late.promise;
      }
      return {
        close() { closed.push(name); },
        getSize() { touched.push(['size', name]); return 0; },
        read() { touched.push(['read', name]); return 0; },
        write() { touched.push(['write', name]); return 0; },
        truncate() { touched.push(['truncate', name]); },
        flush() { touched.push(['flush', name]); },
      };
    },
  });
  const directory = {
    // The initial listing misses one name, so the open refreshes the inventory under the lease.
    async *entries() {
      for (const name of census++ ? names : names.slice(0, -1)) yield [name, entry(name)];
    },
    async getFileHandle(name, options) {
      if (options?.create) touched.push(['create', name]);
      if (!names.includes(name)) throw new DOMException('file missing', 'NotFoundError');
      return entry(name);
    },
  };
  const scope = {
    FileSystemFileHandle: {prototype: {createSyncAccessHandle() {}}},
    navigator: {storage: {getDirectory: async () => ({getDirectoryHandle: async () => directory})}},
    postMessage(message) {
      sent.push({message, closed: closed.slice()});
      reply.resolve();
    },
  };
  const fetchModule = spyOn(globalThis, 'fetch').mockImplementation(async url => {
    expect(String(url)).toBe(new URL('../store.wasm', import.meta.url).href);
    return new Response(Bun.file(product('web')), {headers: {'Content-Type': 'application/wasm'}});
  });
  try {
    serve(scope);
    scope.onmessage({data: {id: 1, op: 'open', name: 'store', epoch: 1n}});
    await requested.promise;
    await Bun.sleep(0);
    expect(acquired.slice().sort()).toEqual(names.slice().sort());
    expect(sent).toEqual([]);
    expect(closed).toEqual([]);
    late.resolve();
    await reply.promise;
    expect(sent.map(answer => answer.message)).toEqual([
      {id: 1, ok: false, refusal: {kind: 'Busy', duringRepair: false}},
    ]);
    expect(sent[0].closed.at(-1)).toBe('0');
    expect(sent[0].closed.slice().sort()).toEqual(names.filter(name => name !== deniedName).sort());
    expect(touched).toEqual([]);
  } finally {
    late.resolve();
    fetchModule.mockRestore();
  }
});

test('store.wasm keeps one store in a session: a second open is busy until a close', async () => {
  for (const profile of ['web', 'debug']) {
    if (!await Bun.file(product(profile)).exists()) continue;
    const {files} = makeHandles();
    const wasm = await loadWasm(profile, () => files);
    const session = wasm.session_new();
    expect(wasm.open(session, 1n)).toBe(0);
    // Busy is 5. The session refuses before it reads a file, at any epoch.
    expect(wasm.open(session, 1n)).toBe(5);
    expect(wasm.open(session, 2n)).toBe(5);
    expect(wasm.close(session)).toBe(0);
    expect(wasm.close(session)).not.toBe(0);
    expect(wasm.open(session, 1n)).toBe(0);
    expect(wasm.close(session)).toBe(0);
    wasm.session_drop(session);
  }
});

test('store.wasm refuses overflowing 32-bit log entry length headers without trapping', async () => {
  for (const profile of ['web', 'debug']) {
    if (!await Bun.file(product(profile)).exists()) continue;
    const {data, files} = makeHandles();
    const wasm = await loadWasm(profile, () => files);
    const s1 = wasm.session_new();
    expect(wasm.open(s1, 1n)).toBe(0);
    expect(wasm.close(s1)).toBe(0);
    wasm.session_drop(s1);

    // Append a valid-CRC record at log offset 4096 (pool file 2 offset 8192) with key=10, val=u32::MAX-1.
    const p0 = data.get(2);
    const firstUnit = p0.subarray(4096, 8192);
    const previous = crc32c(firstUnit);
    const record = new Uint8Array(28 + 14 + 4);
    const dv = new DataView(record.buffer);
    dv.setUint32(0, 14, true);
    dv.setUint32(4, ~14 >>> 0, true);
    dv.setBigUint64(8, 1n, true);
    dv.setBigUint64(16, 0n, true);
    dv.setUint32(24, previous, true);
    dv.setUint16(28, 10, true);
    dv.setUint32(30, 0xfffffffe, true);
    record.fill(0x41, 34, 42);
    dv.setUint32(42, crc32c(record.subarray(0, 42)), true);
    const grown = new Uint8Array(8192 + record.byteLength);
    grown.set(p0);
    grown.set(record, 8192);
    data.set(2, grown);

    const s2 = wasm.session_new();
    try {
      // Tag 10 is CannotRecover; before the fix, wasm32 traps with RuntimeError: unreachable.
      expect(wasm.open(s2, 1n)).toBe(10);
    } finally {
      wasm.session_drop(s2);
    }
  }
});
