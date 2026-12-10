// A web app signed in through a same-origin cookie session (LLP 1172.009 E5, E11, E15),
// driven in Chromium, Firefox and WebKit against a backend for the page that sets an
// `HttpOnly` session cookie. No script on the page reads a token: the cookie is absent from
// `document.cookie` and page storage stays empty. Each signed-in account gets its own
// directory in the origin private file system, keyed by the configured issuer, opened only
// after the session confirms the login and fenced the moment it changes, in this tab or
// another, before the session is asked again. Each behaviour has a seed, a mutation of the
// published page or of the backend, that the same case refuses.
import assert from 'node:assert/strict';
import {afterAll, beforeAll, test} from 'bun:test';
import {createHash} from 'node:crypto';
import {mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {policyOf} from './route-loading/publication-host.mjs';
import {staticPublication} from '../serve/static-publication.mjs';
import {suiteBrowser} from '../../tools/browser/launch.mjs';

const root = resolve(import.meta.dir, '../..');
const fixture = join(root, 'web/tests/auth-cookie');
const engines = {
  chromium: {},
  firefox: process.env.FIREFOX_BIN ? {executablePath: process.env.FIREFOX_BIN} : {},
  webkit: process.env.WEBKIT_BIN ? {executablePath: process.env.WEBKIT_BIN} : {},
};
const MANIFEST = JSON.parse(readFileSync(join(fixture, 'app.json'), 'utf8'));
const APP = MANIFEST.app.id, ISSUER = MANIFEST.auth.issuer, OTHER_ISSUER = 'https://issuer.example';
// The channel the fixture's tabs tell each other on: one per app and configured issuer.
const CHANNEL = `exact-auth:${APP}:${ISSUER}`;
// How long a wait for the page may take: generous for the real page, shorter for a seed,
// whose refusal is a wait that never ends.
let work, publisher, server, patience = 10000;
// The tabs a case opened, whose page errors a failure reports.
let tabs = [];

// Pages beside the fixture, each with the fixture's runtime: one that only reads who is
// signed in, one that only signs out (no reader), and the fixture under another issuer.
const READING = `type Account = { state: string, subject: string, error: string }
component Reader:
  resource account = exactAccount() as shape Account
  view:
    column:
      text account.state testId="state"
      text account.subject testId="subject"
`;
const LEAVING = `type AuthOutcome = { ok: bool, code: string, message: string, retryable: bool }
component Leaver:
  mutation signOutAttempt as shape AuthOutcome
  action signOut:
    send signOutAttempt = exactSignOut()
  view:
    button "Sign out" press=signOut testId="sign-out"
`;

// The backend for the page: sessions by cookie, a JSON or redirect sign-in or one continuing
// at `location`, a profile and a greeting, and a sign-out and profile whose answers the test may
// hold. A second configuration on the same origin keeps its own session under `/other/`, in
// its own cookie, signing in `otherNext`. `seeds` weakens it for a seed.
const backend = {
  sessions: new Map(), next: 'alice', otherNext: 'dana', flow: 'json', location: '', hold: null, signOutHold: null, asked: [], seeds: new Set(),
  reset() {
    this.sessions.clear();
    this.next = 'alice';
    this.otherNext = 'dana';
    this.flow = 'json';
    this.hold = this.signOutHold = null;
    this.asked = [];
    this.seeds.clear();
  },
  // Whether `method path` was asked since `mark`, an index into `asked`.
  askedSince(mark, path) {
    return this.asked.slice(mark).filter(a => a.path === path);
  },
};
// The pages the server answers, by path: the publisher's bytes, or a seed's edit of them.
let pages = {};

const json = (body, headers = {}) => new Response(JSON.stringify(body), {
  headers: {'content-type': 'application/json', 'cache-control': 'no-store', ...headers},
});
const OUTCOME = {ok: true, code: '', message: '', retryable: false};

// The session cookie of the configuration whose endpoints `path` names.
const realmOf = path => path.startsWith('/other/') ? 'exact_other' : 'exact_session';

function cookie(token, clear = false, realm = 'exact_session') {
  const flags = backend.seeds.has('script-cookie') ? '' : '; HttpOnly';
  return `${realm}=${clear ? '' : token}${flags}; SameSite=Lax; Path=/${clear ? '; Max-Age=0' : ''}`;
}

const tokenOf = (request, realm = 'exact_session') =>
  new RegExp(`(?:^|;\\s*)${realm}=([^;]+)`).exec(request.headers.get('cookie') ?? '')?.[1];
const subjectOf = (request, realm) => backend.sessions.get(tokenOf(request, realm)) ?? '';

function signIn(subject) {
  const token = crypto.randomUUID();
  backend.sessions.set(token, subject);
  return token;
}

// A credentialed write is refused unless it comes from the page's own origin with the
// account header a cross-site form cannot send.
function sameSite(request, name) {
  return request.headers.get('x-exact-account') === name
    && (request.headers.get('sec-fetch-site') ?? 'same-origin') === 'same-origin';
}

async function serve(request) {
  const url = new URL(request.url);
  backend.asked.push({method: request.method, path: url.pathname, subject: subjectOf(request)});
  const page = pages[url.pathname === '/index.html' ? '/' : url.pathname];
  if (page) {
    // The strictest policy the page can run under: its inline scripts' digests and nothing else.
    return new Response(page, {headers: {
      'content-type': 'text/html; charset=utf-8', 'content-security-policy': policyOf(page),
    }});
  }
  const realm = realmOf(url.pathname), path = url.pathname.replace(/^\/other\//, '/auth/');
  if (path === '/auth/session') {
    const subject = subjectOf(request, realm);
    return json(subject ? {state: 'signed-in', subject, error: ''} : {state: 'signed-out', subject: '', error: ''});
  }
  if (path === '/auth/sign-in' && request.method === 'POST') {
    if (!sameSite(request, 'exactSignIn')) return new Response(null, {status: 403});
    if (realm !== 'exact_session') return json(OUTCOME, {'set-cookie': cookie(signIn(backend.otherNext), false, realm)});
    if (backend.flow === 'redirect') return json({...OUTCOME, location: `/auth/provider?subject=${backend.next}`});
    if (backend.flow === 'to') return json({...OUTCOME, location: backend.location});
    return json(OUTCOME, {'set-cookie': cookie(signIn(backend.next))});
  }
  if (url.pathname === '/auth/provider') {
    const token = signIn(url.searchParams.get('subject'));
    return new Response(null, {status: 302, headers: {location: '/', 'set-cookie': cookie(token)}});
  }
  if (path === '/auth/sign-out' && request.method === 'POST') {
    if (!sameSite(request, 'exactSignOut')) return new Response(null, {status: 403});
    if (backend.signOutHold) await backend.signOutHold.promise;
    backend.sessions.delete(tokenOf(request, realm));
    return json(OUTCOME, {'set-cookie': cookie('', true, realm)});
  }
  if (url.pathname === '/api/me') {
    const subject = subjectOf(request);
    if (!subject) return new Response(null, {status: 401});
    if (backend.hold) await backend.hold.promise;
    return json({subject});
  }
  if (url.pathname === '/api/greeting') return json({subject: subjectOf(request) || 'anonymous'});
  // An ordinary send whose answer names a page on this origin: never a sign-in's continuation.
  if (url.pathname === '/api/ping' && request.method === 'POST') return json({...OUTCOME, location: `${url.origin}/ok`});
  return new Response(null, {status: 404});
}

// A promise the test releases.
function held() {
  let release;
  const promise = new Promise(resolve => { release = resolve; });
  return {promise, release};
}

// Publishes `source` with `manifest` against the backend's origin, whose declared sources name
// the origin that serves the page so the browser sends the session cookie with them, and the
// envelope the publisher records beside the site.
function publish(name, source, manifest, development = false) {
  const app = join(work, name + '-app');
  mkdirSync(app);
  writeFileSync(join(app, 'app.contract'), source.replaceAll('http://127.0.0.1:8787', server.url.origin));
  writeFileSync(join(app, 'app.json'), JSON.stringify(manifest));
  const out = join(work, name);
  const run = Bun.spawnSync([publisher, 'account_publication', '--ignored', '--exact', '--nocapture'], {
    cwd: root, env: {...process.env, EXACT_ACCOUNT_BUILD: JSON.stringify([app, out, development])},
  });
  assert.equal(run.exitCode, 0, run.stdout.toString() + run.stderr.toString());
  return out;
}

// The document a publication host serves for `/` from `out`, checked against the envelope.
const served = async out => (await staticPublication(out)('/')).found.body.toString('utf8');

const published = {};
beforeAll(async () => {
  const build = Bun.spawn(['cargo', 'test', '-p', 'exact-static-web', '--test', 'account_admission', '--no-run', '--message-format=json'], {
    cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0'}, stdout: 'pipe', stderr: 'inherit',
  });
  const messages = (await new Response(build.stdout).text()).trim().split('\n').map(line => JSON.parse(line));
  assert.equal(await build.exited, 0);
  publisher = messages.find(m => m.target?.name === 'account_admission' && m.executable)?.executable;
  work = realpathSync(mkdtempSync(join(root, 'target/auth-cookie-')));
  server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch: serve});
  const source = readFileSync(join(fixture, 'app.contract'), 'utf8');
  assert.equal(source.split('http://127.0.0.1:8787').length, 4);
  published.out = publish('release', source, MANIFEST);
  published.release = await served(published.out);
  published.development = await served(publish('development', source, MANIFEST, true));
  published['/reading'] = await served(publish('reading', READING, MANIFEST));
  published['/leaving'] = await served(publish('leaving', LEAVING, MANIFEST));
  const other = structuredClone(MANIFEST);
  other.auth.issuer = OTHER_ISSUER;
  Object.assign(other.auth.web, {session: '/other/session', signIn: '/other/sign-in', signOut: '/other/sign-out'});
  published['/issuer'] = await served(publish('issuer', source, other));
}, 300000);
afterAll(() => {
  server?.stop(true);
  if (work) rmSync(work, {force: true, recursive: true});
});

// The directory the runtime derives for `subject` under `issuer`, as the page computes it.
function partitionOf(subject, issuer = ISSUER) {
  const key = JSON.stringify([issuer, subject]);
  return 'account-' + createHash('sha256').update(APP + '\n' + key).digest('hex').slice(0, 32);
}

// One edit of a published page, which must find its text exactly once.
function mutate(html, from, to) {
  assert.equal(html.split(from).length, 2, from);
  return html.replace(from, to);
}

// A new tab at `path`, `before(tab)` run before it loads.
async function openTab(context, violations, path = '/', before = async () => {}) {
  const tab = await context.newPage();
  await before(tab);
  const errors = [];
  tab.on('pageerror', error => errors.push(String(error)));
  // Requests the page gave up before their answers arrived.
  const dropped = [];
  tab.on('requestfailed', request => dropped.push(new URL(request.url()).pathname));
  await tab.exposeFunction('reportViolation', v => violations.push(v));
  await tab.addInitScript(() => document.addEventListener('securitypolicyviolation',
    e => window.reportViolation(`${e.violatedDirective} ${e.blockedURI}`)));
  await tab.goto(new URL(path, server.url).href);
  tabs.push(Object.assign(tab, {errors, dropped}));
  return tab;
}

const text = (tab, id) => tab.getByTestId(id).textContent();
const until = (tab, expected, id = 'state') => tab.waitForFunction(
  ([id, text]) => document.querySelector(`[data-testid="${id}"]`)?.textContent === text, [id, expected], {timeout: patience});
// The account handle on the app's root element, read by expressions Playwright evaluates
// outside the page's policy.
const HANDLE = "[...document.querySelectorAll('*')].find(n => n.exactAccount)?.exactAccount";
const account = (tab, call, ...args) => tab.evaluate(`${HANDLE}.${call}(...${JSON.stringify(args)})`);
// A call that settles to its value, or to the message it was refused with.
const settled = (tab, call, ...args) => {
  const result = tab.evaluate(`${HANDLE}.${call}(...${JSON.stringify(args)}).then(v => v ?? 'none', e => 'refused: ' + e.message)`);
  result.catch(() => {}); // A refused case closes the browser under it.
  return result;
};
// Waits for `tab`'s partition to be `name`, polling from outside the page: a predicate polled
// inside it would need `eval`, which the page's policy refuses.
async function opened(tab, name) {
  for (const end = Date.now() + patience; ;) {
    // A redirect sign-in navigates the tab under a poll; the next poll reads the new page.
    const partition = await tab.evaluate(`${HANDLE}?.partition()`).catch(error => {
      if (!/context was destroyed|navigat/i.test(error.message)) throw error;
    });
    if (partition === name) return;
    if (Date.now() > end) throw Error(`Timeout waiting for partition ${name}, found ${partition}`);
    await Bun.sleep(25);
  }
}
const directories = tab => tab.evaluate(async () => {
  const names = [];
  for await (const name of (await navigator.storage.getDirectory()).keys()) names.push(name);
  return names.sort();
});
const pageStorage = tab => tab.evaluate(() => ({local: localStorage.length, session: sessionStorage.length, cookie: document.cookie}));
// Holds the page's `method` on `prototype` (a global's name), past its first `skip` calls,
// until the test releases it; `window.<flag>` turns true once a call waits.
const hold = (tab, prototype, method, flag, skip = 0) => tab.evaluate(([prototype, method, flag, skip]) => {
  const proto = globalThis[prototype].prototype, original = proto[method];
  const wait = new Promise(resolve => { window['release' + flag] = resolve; });
  window[flag] = false;
  proto[method] = async function (...args) {
    if (skip-- > 0) return original.apply(this, args);
    window[flag] = true;
    await wait;
    proto[method] = original;
    return original.apply(this, args);
  };
}, [prototype, method, flag, skip]);
const release = (tab, flag) => tab.evaluate(flag => window['release' + flag](), flag);
const waiting = (tab, flag) => tab.waitForFunction(flag => window[flag] === true, flag, {timeout: patience});

async function signInAs(tab, subject) {
  backend.next = subject;
  backend.flow = 'json';
  await tab.getByTestId('sign-in').click();
  await until(tab, subject, 'subject');
  await opened(tab, partitionOf(subject));
}

// Runs `body(context, violations)` in a fresh browser with `seeds` weakening the backend and
// `html` (the page edits of a seed) applied to every page; nothing may violate the policy.
async function withBrowser(engine, edit, seeds, wait, body) {
  patience = wait;
  backend.reset();
  for (const seed of seeds) backend.seeds.add(seed);
  pages = Object.fromEntries([['/', published.release], ...['/reading', '/leaving', '/issuer'].map(p => [p, published[p]])]
    .map(([path, html]) => [path, edit(html)]));
  const browser = await suiteBrowser(engine, engines[engine]);
  const violations = [];
  tabs = [];
  try {
    const context = await browser.newContext();
    await body(context, violations);
    assert.deepEqual(violations, []);
    assert.deepEqual(tabs.flatMap(tab => tab.errors), []);
  } catch (error) {
    const errors = tabs.flatMap(tab => tab.errors);
    if (errors.length) error.message += '\npage errors: ' + errors.join('\n');
    throw error;
  } finally {
    await browser.close();
  }
}

// Cold boot signed out, sign in Alice, keep a note across a reload, a second tab's sign-out
// fencing the first's held request and write, Bob through the redirect flow isolated from
// Alice and followed by the other tab, Alice's partition intact again with no trace of the
// refused write, and a switch to Carol from the other tab asking again what both tabs asked.
const scenario = development => async (context, violations) => {
  if (development) pages['/'] = published.development;
  const tab = await openTab(context, violations);
  // 1. Cold boot: signed out, no cookie, no page storage, no partition.
  await until(tab, 'signed-out');
  assert.deepEqual(await pageStorage(tab), {local: 0, session: 0, cookie: ''});
  assert.deepEqual(await directories(tab), []);
  assert.equal(await account(tab, 'partition'), null);
  // 2. Alice signs in through the JSON flow; both readers show her; her note is kept.
  await tab.getByTestId('sign-in').click();
  await until(tab, 'signed-in');
  assert.deepEqual([await text(tab, 'subject'), await text(tab, 'who')], ['alice', 'alice']);
  await tab.getByTestId('profile').waitFor();
  await opened(tab, partitionOf('alice'));
  await account(tab, 'write', 'note-1', 'Alice: groceries');
  await account(tab, 'write', 'note-1', 'Alice: groceries');
  assert.deepEqual(await pageStorage(tab), {local: 0, session: 0, cookie: ''});
  // 3. With the profile's answer held, the page reloads and a second tab opens; both wait
  // on their profile. The second signs out while the first is writing a note: the first
  // drops its request and its write at once and shows signed out.
  backend.hold = held();
  await tab.reload();
  await opened(tab, partitionOf('alice'));
  assert.deepEqual(await account(tab, 'list'), ['note-1']);
  assert.equal(await account(tab, 'read', 'note-1'), 'Alice: groceries');
  assert.deepEqual(await directories(tab), [partitionOf('alice')]);
  const other = await openTab(context, violations);
  await until(other, 'signed-in');
  await hold(tab, 'FileSystemWritableFileStream', 'write', 'Write');
  const writing = settled(tab, 'write', 'note-2', 'Alice: late');
  await waiting(tab, 'Write');
  await other.getByTestId('sign-out').click();
  await until(tab, 'signed-out');
  await until(other, 'signed-out');
  assert.equal(await text(tab, 'who'), '');
  await release(tab, 'Write');
  assert.equal(await writing, 'refused: signed out');
  backend.hold.release();
  backend.hold = null;
  // The held profile requests, the only app requests in flight; a superseded session read
  // the fence drops is not counted.
  const apps = each => each.dropped.filter(path => path.startsWith('/api/'));
  for (let i = 0; i < 100 && !(apps(tab).length && apps(other).length); i++) await Bun.sleep(20);
  assert.deepEqual([apps(tab), apps(other)], [['/api/me'], ['/api/me']]);
  assert.equal(await account(tab, 'partition'), null);
  assert.equal(await tab.getByTestId('profile').count(), 0);
  // 4. Bob signs in through the redirect flow and sees nothing of Alice's; the other tab
  // hears of it from the returning page and follows.
  backend.next = 'bob';
  backend.flow = 'redirect';
  await tab.getByTestId('sign-in').click();
  await until(tab, 'bob', 'subject');
  await opened(tab, partitionOf('bob'));
  assert.deepEqual(await account(tab, 'list'), []);
  await until(other, 'bob', 'subject');
  await account(tab, 'write', 'note-1', 'Bob: tools');
  await tab.getByTestId('sign-out').click();
  await until(tab, 'signed-out');
  // Alice again: her note untouched, and nothing of Bob's or of the refused write.
  await signInAs(tab, 'alice');
  assert.deepEqual(await account(tab, 'list'), ['note-1']);
  assert.equal(await account(tab, 'read', 'note-1'), 'Alice: groceries');
  assert.equal(await account(tab, 'read', 'note-2'), null);
  assert.deepEqual(await directories(tab), [partitionOf('alice'), partitionOf('bob')].sort());
  assert.deepEqual(await pageStorage(tab), {local: 0, session: 0, cookie: ''});
  await tab.getByTestId('profile').waitFor();
  // 5. The other tab signs in as Carol over Alice, with no sign-out between: both tabs ask
  // again what they asked as Alice, and open Carol's partition.
  await until(other, 'alice', 'subject');
  backend.next = 'carol';
  await other.getByTestId('sign-in').click();
  for (const each of [other, tab]) await until(each, 'carol', 'profile');
  assert.equal(await text(tab, 'subject'), 'carol');
  await opened(tab, partitionOf('carol'));
  assert.deepEqual(await account(tab, 'list'), []);
  return [tab, other];
};

// Another tab's account switch through the redirect flow fences this tab at once, while its
// own session request is still held, and a failed session answer leaves it fenced. Before
// that, a malformed session answer naming Bob changes neither the page nor its partition.
const switching = async (context, violations) => {
  const tab = await openTab(context, violations);
  await until(tab, 'signed-out');
  await signInAs(tab, 'alice');
  await account(tab, 'write', 'note-1', 'Alice: groceries');
  await tab.getByTestId('profile').waitFor();
  // A session answer whose account record is malformed: refused before any login changes.
  let malformed = 0;
  await tab.route('**/auth/session', route => {
    malformed++;
    return route.fulfill({contentType: 'application/json', body: JSON.stringify({state: 'signed-in', subject: 'bob', error: 123})});
  });
  await tab.getByTestId('sign-in').click();
  for (let i = 0; i < 250 && !malformed; i++) await Bun.sleep(20);
  await Bun.sleep(300);
  assert.ok(malformed > 0);
  assert.deepEqual([await text(tab, 'state'), await text(tab, 'subject')], ['signed-in', 'alice']);
  assert.equal(await account(tab, 'partition'), partitionOf('alice'));
  await tab.unroute('**/auth/session');
  // The session is held for this tab; a read of Alice's note waits on its file.
  const asked = [];
  await tab.route('**/auth/session', route => { asked.push(route); });
  await hold(tab, 'Blob', 'text', 'Read');
  const reading = settled(tab, 'read', 'note-1');
  await waiting(tab, 'Read');
  const other = await openTab(context, violations);
  await until(other, 'alice', 'subject');
  backend.next = 'bob';
  backend.flow = 'redirect';
  await other.getByTestId('sign-in').click();
  await until(other, 'bob', 'subject');
  // Fenced before the session answers: signed out, Alice's answers gone, no partition.
  await until(tab, 'signed-out');
  assert.deepEqual([await text(tab, 'who'), await tab.getByTestId('profile').count()], ['', 0]);
  assert.equal(await account(tab, 'partition'), null);
  assert.equal(await settled(tab, 'write', 'note-2', 'Alice: late'), 'refused: signed out');
  await release(tab, 'Read');
  assert.equal(await reading, 'refused: signed out');
  // The held session request fails: the tab stays fenced.
  for (let i = 0; i < 250 && !asked.length; i++) await Bun.sleep(20);
  assert.ok(asked.length > 0);
  await Bun.sleep(200);
  for (const route of asked.splice(0)) await route.abort();
  await Bun.sleep(300);
  assert.deepEqual([await text(tab, 'state'), await tab.getByTestId('profile').count()], ['signed-out', 0]);
  assert.equal(await account(tab, 'partition'), null);
  await tab.unroute('**/auth/session');
  // Asked again, the session names Bob, whose partition holds nothing of Alice's.
  await tab.reload();
  await until(tab, 'bob', 'subject');
  await opened(tab, partitionOf('bob'));
  assert.deepEqual(await account(tab, 'list'), []);
  return [tab, other];
};

// A sign-out asks nothing of an account-scoped source until its request settles and the
// session confirms the login: no greeting or profile request leaves with Alice's cookie, the
// answers she was shown are cleared, and a failed session answer keeps them cleared. A write
// fenced just before it commits leaves no file.
const leaving = async (context, violations) => {
  const tab = await openTab(context, violations);
  await until(tab, 'anonymous', 'greeting');
  await signInAs(tab, 'alice');
  await until(tab, 'alice', 'greeting');
  await until(tab, 'alice', 'profile');
  const peer = await openTab(context, violations);
  await until(peer, 'alice', 'greeting');
  await until(peer, 'alice', 'profile');
  await account(tab, 'write', 'note-1', 'Alice: groceries');
  await hold(tab, 'FileSystemWritableFileStream', 'close', 'Close');
  const writing = settled(tab, 'write', 'note-3', 'Alice: late');
  await waiting(tab, 'Close');
  backend.signOutHold = held();
  const mark = backend.asked.length;
  await tab.getByTestId('sign-out').click();
  await until(tab, 'signed-out');
  await until(peer, 'signed-out');
  assert.deepEqual([await text(tab, 'greeting'), await tab.getByTestId('profile').count()], ['', 0]);
  assert.equal(await account(tab, 'partition'), null);
  assert.equal(await account(peer, 'partition'), null);
  await release(tab, 'Close');
  assert.equal(await writing, 'refused: signed out');
  // Another tab names Alice's session, and an overlapping third tab starts and settles its own
  // sign-out first while this tab's sign-out POST is still pending: both the signing-out tab
  // and its peer keep the fence, ask nothing, open no partition, and send nothing.
  await tab.evaluate(([name, subject]) => {
    const c = new BroadcastChannel(name);
    c.postMessage({tab: 'another', subject, sure: true});
    c.postMessage({tab: 'third', subject: '', sure: false});
    c.postMessage({tab: 'third', subject, sure: true});
    c.close();
  }, [CHANNEL, 'alice']);
  await tab.getByTestId('ping').click();
  await peer.getByTestId('ping').click();
  await Bun.sleep(300);
  for (const path of ['/api/greeting', '/api/me', '/auth/session', '/api/ping']) assert.deepEqual(backend.askedSince(mark, path), [], path);
  assert.equal(await account(tab, 'partition'), null);
  assert.equal(await account(peer, 'partition'), null);
  assert.ok(!tab.dropped.includes('/auth/sign-out'), 'sign-out dropped');
  await peer.close();
  const failed = [];
  await tab.route('**/auth/session', route => { failed.push(route.request().url()); return route.abort(); });
  backend.signOutHold.release();
  for (let i = 0; i < 250 && !failed.length; i++) await Bun.sleep(20);
  assert.ok(failed.length > 0);
  await Bun.sleep(300);
  assert.deepEqual([await text(tab, 'state'), await text(tab, 'greeting'), await tab.getByTestId('profile').count()], ['signed-out', '', 0]);
  for (const path of ['/api/greeting', '/api/me']) assert.deepEqual(backend.askedSince(mark, path), [], path);
  await tab.unroute('**/auth/session');
  // Alice again: the fenced write left neither its name nor its stage.
  await signInAs(tab, 'alice');
  await until(tab, 'alice', 'greeting');
  assert.deepEqual(await account(tab, 'list'), ['note-1']);
  assert.equal(await account(tab, 'read', 'note-3'), null);
  const files = () => tab.evaluate(`(async () => { const names = []; for await (const name of (await (await navigator.storage.getDirectory()).getDirectoryHandle(${JSON.stringify(partitionOf('alice'))})).keys()) names.push(name); return names.sort(); })()`);
  assert.deepEqual(await files(), ['note-1']);
  // A write fenced while it moves into place, or, without `move`, while it writes or closes
  // the named file, is refused and leaves no file.
  const moves = await tab.evaluate(() => typeof FileSystemFileHandle.prototype.move === 'function');
  const races = [['FileSystemFileHandle', 'move', 0], ['FileSystemWritableFileStream', 'write', 1], ['FileSystemWritableFileStream', 'close', 1]];
  for (const [n, [prototype, method, skip]] of races.entries()) {
    if (method === 'move' && !moves) continue;
    if (method !== 'move') await tab.evaluate(() => { window.keptMove = FileSystemFileHandle.prototype.move; FileSystemFileHandle.prototype.move = undefined; });
    await hold(tab, prototype, method, 'Race', skip);
    const racing = settled(tab, 'write', `note-${4 + n}`, 'Alice: raced');
    await waiting(tab, 'Race');
    await tab.getByTestId('sign-out').click();
    await until(tab, 'signed-out');
    await release(tab, 'Race');
    assert.equal(await racing, 'refused: signed out', method);
    if (method !== 'move') await tab.evaluate(() => { FileSystemFileHandle.prototype.move = window.keptMove; });
    await signInAs(tab, 'alice');
    assert.deepEqual(await files(), ['note-1']);
    // Overwriting an existing note while fenced during move/write/close must preserve the original note.
    if (method !== 'move') await tab.evaluate(() => { window.keptMove = FileSystemFileHandle.prototype.move; FileSystemFileHandle.prototype.move = undefined; });
    await hold(tab, prototype, method, 'Race', skip);
    const overwriting = settled(tab, 'write', 'note-1', 'Alice: overwritten late');
    await waiting(tab, 'Race');
    await tab.getByTestId('sign-out').click();
    await until(tab, 'signed-out');
    await release(tab, 'Race');
    assert.equal(await overwriting, 'refused: signed out', `overwrite ${method}`);
    if (method !== 'move') await tab.evaluate(() => { FileSystemFileHandle.prototype.move = window.keptMove; });
    await signInAs(tab, 'alice');
    assert.deepEqual(await files(), ['note-1']);
    assert.equal(await account(tab, 'read', 'note-1'), 'Alice: groceries', `preserved ${method}`);
  }
  return [tab];
};

// A page with no reader numbers its session asks: a delayed answer naming Alice, asked as it
// loaded, never overrides a newer one naming Bob, nor opens Alice's directory.
const delayed = async (context, violations) => {
  const tab = await openTab(context, violations);
  await until(tab, 'signed-out');
  await signInAs(tab, 'alice');
  const asked = held();
  let late;
  const leaver = await openTab(context, violations, '/leaving', async page => {
    await page.addInitScript(() => {
      const open = FileSystemDirectoryHandle.prototype.getDirectoryHandle;
      window.openedDirectories = [];
      FileSystemDirectoryHandle.prototype.getDirectoryHandle = function (name, ...rest) {
        window.openedDirectories.push(name);
        return open.call(this, name, ...rest);
      };
    });
    let first = true;
    await page.route('**/auth/session', async route => {
      if (!first) return route.continue();
      first = false;
      const response = await route.fetch();
      late = () => route.fulfill({response});
      asked.release();
    });
  });
  await asked.promise;
  // Bob signs in in the first tab, which tells the page: it asks again and opens his partition.
  await signInAs(tab, 'bob');
  await opened(leaver, partitionOf('bob'));
  await late();
  await Bun.sleep(300);
  assert.equal(await account(leaver, 'partition'), partitionOf('bob'));
  assert.deepEqual(await leaver.evaluate(() => window.openedDirectories), [partitionOf('bob')]);
  return [tab, leaver];
};

// Pages beside the fixture's: one that only reads the account follows the session and
// fences on another tab's sign-out; one that only signs out (no reader) asks the session
// itself, opens the partition, and fences every other tab before its request settles. A
// configuration with another issuer and session on the same origin keeps its own subject and
// partition, and neither configuration fences the other.
const variants = async (context, violations) => {
  const tab = await openTab(context, violations);
  await until(tab, 'signed-out');
  await signInAs(tab, 'alice');
  await account(tab, 'write', 'note-1', 'Alice: groceries');
  const reader = await openTab(context, violations, '/reading');
  await until(reader, 'alice', 'subject');
  await opened(reader, partitionOf('alice'));
  const leaver = await openTab(context, violations, '/leaving');
  await opened(leaver, partitionOf('alice'));
  const issuer = await openTab(context, violations, '/issuer');
  await until(issuer, 'signed-out');
  const signInOther = async () => {
    await issuer.getByTestId('sign-in').click();
    await until(issuer, 'dana', 'subject');
    await opened(issuer, partitionOf('dana', OTHER_ISSUER));
  };
  await signInOther();
  assert.deepEqual(await account(issuer, 'list'), []);
  // The other configuration's sign-out, held, fences none of this one's tabs.
  backend.signOutHold = held();
  await issuer.getByTestId('sign-out').click();
  await until(issuer, 'signed-out');
  await Bun.sleep(300);
  for (const each of [tab, reader]) assert.equal(await text(each, 'subject'), 'alice');
  for (const each of [tab, reader, leaver]) assert.equal(await account(each, 'partition'), partitionOf('alice'));
  backend.signOutHold.release();
  await signInOther();
  assert.deepEqual(await account(tab, 'list'), ['note-1']);
  // This configuration's sign-out-only page fences its tabs before its request settles, and
  // none of the other configuration's.
  backend.signOutHold = held();
  await leaver.getByTestId('sign-out').click();
  for (const each of [tab, reader]) await until(each, 'signed-out');
  assert.deepEqual([await text(tab, 'subject'), await text(tab, 'who')], ['', '']);
  for (const each of [tab, reader, leaver]) assert.equal(await account(each, 'partition'), null);
  backend.signOutHold.release();
  await Bun.sleep(300);
  for (const each of [tab, reader]) assert.equal(await text(each, 'state'), 'signed-out');
  assert.equal(await text(issuer, 'subject'), 'dana');
  assert.equal(await account(issuer, 'partition'), partitionOf('dana', OTHER_ISSUER));
  return [tab, reader, leaver, issuer];
};

// Only a sign-in that succeeded continues at another page, and only on the page's origin or
// the configured issuer's, at an HTTPS or loopback HTTP URL: an ordinary send's answer naming
// a page on this origin, a sign-in's naming an unconfigured origin, or a `blob:` URL inside
// the issuer's origin, navigates nowhere.
const continuing = async (context, violations) => {
  const elsewhere = [];
  await context.route('https://evil.example/**', route => {
    elsewhere.push(route.request().url());
    return route.fulfill({contentType: 'text/html', body: 'elsewhere'});
  });
  const tab = await openTab(context, violations);
  await until(tab, 'signed-out');
  await signInAs(tab, 'alice');
  const mark = backend.asked.length;
  await tab.getByTestId('ping').click();
  for (let i = 0; i < 250 && !backend.askedSince(mark, '/api/ping').length; i++) await Bun.sleep(20);
  await Bun.sleep(500);
  assert.deepEqual(backend.askedSince(mark, '/ok'), [], 'continued an ordinary send');
  assert.equal(tab.url(), server.url.href);
  // An unconfigured origin; a `blob:` URL whose inner origin is the configured issuer's; one
  // the page made itself, which the browser would open.
  const own = await tab.evaluate(() => URL.createObjectURL(new Blob(['<title>blob</title>'], {type: 'text/html'})));
  backend.flow = 'to';
  for (const location of ['https://evil.example/steal', `blob:${ISSUER}/7d1c0de0-0000-4000-8000-000000000000`, own]) {
    backend.location = location;
    const from = backend.asked.length;
    await tab.getByTestId('sign-in').click();
    for (let i = 0; i < 250 && !backend.askedSince(from, '/auth/sign-in').length; i++) await Bun.sleep(20);
    await Bun.sleep(500);
    assert.deepEqual(elsewhere, [], location);
    assert.equal(tab.url(), server.url.href, location);
  }
  await until(tab, 'alice', 'subject');
  return [tab];
};

// A partition that cannot open is reported as storage unavailable, not as a sign-out.
const unavailable = async (context, violations) => {
  await context.addInitScript(() => {
    StorageManager.prototype.getDirectory = () => Promise.reject(new DOMException('denied', 'SecurityError'));
  });
  const tab = await openTab(context, violations);
  await until(tab, 'signed-out');
  backend.next = 'alice';
  await tab.getByTestId('sign-in').click();
  await until(tab, 'alice', 'subject');
  assert.match(await settled(tab, 'list'), /^refused: account storage is unavailable: denied/);
  assert.equal(await account(tab, 'partition'), null);
  return [tab];
};

const cases = {
  'keeps the session in an HttpOnly cookie and each account in its own partition': scenario(false),
  'fences a tab at once when another switches account through the redirect flow': switching,
  'asks no account-scoped source between a sign-out and the session confirming it': leaving,
  'keeps a newer session answer over a delayed one on a page with no reader': delayed,
  'fences pages that only read the account or only sign out, keyed by the configured issuer': variants,
  'continues a sign-in only on the page origin or the configured issuer': continuing,
  'reports a partition that cannot open as storage unavailable': unavailable,
};

for (const engine of Object.keys(engines)) {
  for (const [name, body] of Object.entries(cases)) {
    test(`${engine} ${name}`, () => withBrowser(engine, html => html, [], 10000, body), 90000);
  }
  test(`${engine} development keeps the session in an HttpOnly cookie and each account in its own partition`,
    () => withBrowser(engine, html => html, [], 10000, scenario(true)), 90000);

  // The publication host serves only the bytes the publisher's envelope records, and a script
  // changed in flight under the policy of the recorded document never runs.
  test(`${engine} refuses a tampered script against the publisher's record`, async () => {
    backend.reset();
    const document = join(published.out, 'index.html'), recorded = readFileSync(document);
    const envelope = JSON.parse(readFileSync(published.out + '.json', 'utf8'));
    const revision = envelope.artifacts.find(a => a.path.endsWith('/index.html')).revision;
    assert.equal(createHash('sha256').update(recorded).digest('hex'), revision);
    const tampered = mutate(recorded.toString('utf8'), 'const accountApp=', 'const accountApp=0||');
    try {
      writeFileSync(document, tampered);
      assert.throws(() => staticPublication(published.out), /Publication file has changed: index\.html/);
    } finally {
      writeFileSync(document, recorded);
    }
    const policy = policyOf(await served(published.out));
    const browser = await suiteBrowser(engine, engines[engine]);
    try {
      const context = await browser.newContext();
      const tab = await context.newPage();
      const violations = [];
      await tab.exposeFunction('reportViolation', v => violations.push(v));
      await tab.addInitScript(() => document.addEventListener('securitypolicyviolation',
        e => window.reportViolation(e.violatedDirective)));
      await tab.route(server.url.href, route => route.fulfill({
        body: tampered, headers: {'content-type': 'text/html; charset=utf-8', 'content-security-policy': policy},
      }));
      await tab.goto(server.url.href);
      await Bun.sleep(500);
      assert.notEqual(await tab.getByTestId('state').textContent(), 'signed-out');
      assert.ok(violations.some(v => v.startsWith('script-src')), violations.join('\n'));
      assert.deepEqual(backend.askedSince(0, '/auth/session'), []);
    } finally {
      await browser.close();
    }
  }, 30000);

  // Each seed weakens one behaviour, and the case that passes on the real page refuses it at
  // the step that checks that behaviour: the case, the seed's page edit, the backend seeds it
  // adds, and what the refusal names.
  const edit = (...pairs) => html => {
    for (let i = 0; i < pairs.length; i += 2) html = mutate(html, pairs[i], pairs[i + 1]);
    return html;
  };
  const seeds = {
    // (a) A token a script can read: the backend drops HttpOnly, or the page keeps a token.
    'script-readable cookie': [scenario(false), edit(), ['script-cookie'], /exact_session=/],
    'token in page storage': [scenario(false), edit('function accountSeen(raw){',
      "function accountSeen(raw){if(raw&&raw.subject)localStorage.setItem('exact.token',raw.subject);"), [], /local: 1/],
    // (b) Every account in the first account's directory, or the page origin for the issuer.
    'shared partition': [scenario(false), edit("encode(accountApp+'\\n'+key)",
      "encode(accountApp+'\\n'+JSON.stringify([accountIssuer,'alice']))"), [], /Timeout/],
    'partition keyed by the page origin': [variants, edit('JSON.stringify([accountIssuer,subject])',
      'JSON.stringify([location.origin,subject])'), [], /Timeout/],
    // (c) No cross-tab fence; a write or read that completes after the login changed; a write
    // that names its file before it commits; answers kept across a switch.
    'no cross-tab fence': [scenario(false), edit('c.onmessage=e=>accountHeard(e.data);', ''), [], /Timeout/],
    'unfenced write': [scenario(false), edit('try{await out.write(text);accountStill(gen);await out.close();}',
      'try{await out.write(text);await out.close();}', 'await put(file);\n      accountStill(gen);', 'await put(file);',
      '\n      }\n      accountStill(gen);\n    }catch', '\n      }\n    }catch'), [], /none/],
    'unchecked once in place': [leaving, edit('\n      }\n      accountStill(gen);\n    }catch', '\n      }\n    }catch'), [], /move|close/],
    'empty file left by a refused write': [leaving, edit('placed=prior===null;',
      'placed=false;'), [], /note-5/],
    'unfenced read': [switching, edit('accountStill(gen);\n    return text;', 'return text;'), [], /read|Alice: groceries/],
    'refused write keeps its name': [leaving, edit('const file=await part.dir.getFileHandle(stage,{create:true});',
      'await part.dir.getFileHandle(name,{create:true});const file=await part.dir.getFileHandle(stage,{create:true});'), [], /note-3/],
    'kept answers across a switch': [scenario(false), edit('if(accountKey!==null)accountFence();else ', ''), [], /Timeout/],
    // (d) A returning redirect sign-in told to no tab; a heard switch that waits on the session.
    'redirect unannounced': [switching, edit('tell:moved||held', 'tell:held'), [], /Timeout/],
    'heard switch unfenced': [switching, edit("turn(()=>{accountFence();accountKey=key?null:'';accountWait=key;});",
      "if(!key)turn(()=>{accountFence();accountKey='';accountWait='';});"), [], /Timeout/],
    // (e) Account-scoped sources asked again before the sign-out settles; one reader reset of
    // two; a sign-out told to no tab until it settles.
    'sources asked during a sign-out': [leaving, edit('accountOpening=Promise.resolve(null);accountHold=true;',
      'accountOpening=Promise.resolve(null);for(const i of accountScoped)forced.add(i);'), [], /greeting|'alice'/],
    'one reader fenced': [variants, edit('for(const i of accountRows)Object.assign(', 'for(const i of accountRows.slice(0,1))Object.assign('),
      [], /alice/],
    'sign-out unannounced': [variants, edit("accountWait=null;accountChannel?.postMessage({tab:accountTab,subject:'',sure:false});}",
      'accountWait=null;}'), [], /Timeout/],
    // A tab whose sign-out is in flight fenced again by what another tab heard, or sending an
    // account-scoped request; a page with no reader applying an obsolete session answer.
    'heard during a sign-out': [leaving, edit('||accountLeaving())return;', ')return;'), [], /\/api\/|\/auth\/session|sign-out dropped/],
    'sends during a sign-out': [leaving, edit('function accountSend(){if(accountHold)', 'function accountSend(){if(0)'), [], /\/api\/ping/],
    'obsolete session answer': [delayed, edit('if(!raw||ask<=accountApplied)return;', 'if(!raw)return;'), [], /account-/],
    // One channel for every configuration on the origin.
    'one channel across issuers': [variants, edit("new BroadcastChannel('exact-auth:'+accountApp+':'+accountIssuer)",
      "new BroadcastChannel('exact-auth:'+accountApp)"), [], /alice|signed out/],
    // (f) An account answer applied before its record is checked.
    'unchecked account answer': [switching, edit('try{return {value:row.decode(parsed),raw:parsed};}',
      "if(row.source==='exactAccount')accountSeen(parsed);try{return {value:row.decode(parsed),raw:parsed};}"), [], /signed-out|bob|account-/],
    // (g) A continuation from any send, to any origin, or at any scheme, each check alone.
    'continuation from any send': [continuing, edit('&&(entry.source===accountSignIn||entry.source===accountSignOut)){', '){',
      'if(entry.source===accountSignIn&&!answer.failure)', 'if(!answer.failure)'), [], /continued an ordinary send/],
    'continuation to any origin': [continuing, edit('(next.origin===location.origin||next.origin===issuer.origin)', '(true)'), [], /evil/],
    'continuation at any scheme': [continuing, edit("const web=next.protocol==='https:'||", 'const web=true||'), [], /blob/],
    // (h) A partition that cannot open, reported as a sign-out.
    'storage failure as sign-out': [unavailable, edit("}catch(error){throw Error('account storage is unavailable: '",
      "}catch(error){return null;throw Error('account storage is unavailable: '"), [], /signed out/],
  };
  for (const [name, [body, page, weakened, named]] of Object.entries(seeds)) {
    test(`${engine} refuses the seed: ${name}`, async () => {
      await assert.rejects(withBrowser(engine, page, weakened, 5000, body), error => named.test(String(error.message)));
    }, 90000);
  }
}
