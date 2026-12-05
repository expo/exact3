import { test, expect, mock } from 'bun:test';
import { readFileSync } from 'node:fs';
import { glueDeclarations } from '../web/tests/glue-fixture.mjs';

mock.module('./rt.js', () => ({
  journal: [], clock: { now: 0, agent: true }, nextTicket: () => 1,
  inflight: { n: 0 }, Hosts: {}, OnHooks: {}, viewId: () => 1, Views: new Map(), data: {}, painted: () => Promise.resolve(), pressFeedback: () => Promise.resolve(),
}));
mock.module('./pointer.js', () => ({ record: () => {} }));
const { inertAncestor } = await import('../web/navigation/layers.js');
const { liveById } = await import('../web/navigation/projection.js');
mock.module('./navigation.js', () => ({ inertAncestor, liveById, reportPlace: () => '' }));
// The real admission over the grant set the Rust parser writes for
// `fs.read "app:/data/a b"` (runner/src/grants.rs `normalized_json`, pinned
// byte for byte in save_file.rs's test), so a share's path check here is the
// runner's.
const { coversPath, createGrantSet, grantError } = await import('../web/grant-admission.js');
const GRANTS = createGrantSet(JSON.parse('{"version":1,"entries":[[1,"fs.read \\"app:/data/a b\\"",["fs-read","app:","data","a b"],null]],"error":null,"seal":"ed67c8ab1966767e"}'));
mock.module('./admission.js', () => ({ appGrantSet: () => GRANTS, coversPath }));

const rt = await import('./rt.js');
const { accepts, deliveredType, tokens, holds } = await import('./files.js');

test('file input accept admits any type only when unrestricted', () => {
  const absent = tokens({ getAttribute: () => null });
  const empty = tokens({ getAttribute: () => '' });
  const mixed = tokens({ getAttribute: () => 'image/jpeg, */*' });
  expect(absent).toEqual([]);
  expect(empty).toEqual([]);
  expect(mixed).toEqual(['image/jpeg', '*/*']);
  for (const name of ['archive.xyz', 'notes.txt']) {
    expect(accepts(absent, name, 'application/octet-stream')).toBe(true);
    expect(accepts(empty, name, 'application/octet-stream')).toBe(true);
    expect(accepts(['*/*'], name, 'application/octet-stream')).toBe(true);
    expect(accepts(mixed, name, 'application/octet-stream')).toBe(true);
  }
  expect(accepts(['image/jpeg', '.txt'], 'archive.xyz', 'application/octet-stream')).toBe(false);
  expect(accepts(['image/jpeg', '.txt'], 'notes.txt', 'text/plain')).toBe(true);
});

test('a wildcard in a mixed accept preserves the original HEIC type', () => {
  expect(deliveredType('image/heic', ['image/jpeg', '*/*'])).toBe('image/heic');
  expect(deliveredType('image/heif', ['image/jpeg', '*/*'])).toBe('image/heif');
  expect(deliveredType('image/heic', ['image/jpeg'])).toBe('image/jpeg');
});

// LLP 1125 D12: the JS target's share holds its files under the agent, and
// refuses a picture of an element, a file outside `fs.read`, a path that is
// no app file, and nothing to share, in the runner's words (share.rs).
test('a share holds its files under the agent and refuses what the web cannot share', () => {
  rt.journal.length = 0;
  globalThis.Element ??= class {}; // no DOM: no pressed node to anchor to
  expect(grantError(GRANTS)).toBeFalsy();
  rt.Hosts.share('T', null, null, ['app:/data/a b/n.txt']);
  expect(holds().at(-1).device).toEqual({ capability: 'share', args: { title: 'T', text: null, url: null, files: ['app:/data/a b/n.txt'], anchor: null } });
  rt.Hosts.share(null, 'x', null, undefined);
  expect(holds().at(-1).device.args.files).toEqual([]);
  rt.Hosts.share(null, 'x', null, ['#card']);
  rt.Hosts.share(null, null, null, ['app:/data/a/n.txt']);
  rt.Hosts.share(null, null, null, ['/etc/passwd']);
  rt.Hosts.share(null, null, null, []);
  expect(rt.journal.filter(l => l.includes('refused')).map(l => l.replace(/^t=\d+ /, ''))).toEqual([
    'share: refused: a picture of an element is not available on the web',
    "share: refused: app:/data/a/n.txt is outside the app's fs.read grants",
    "share: refused: /etc/passwd is neither an app:/ file nor an element's #id",
    'share: refused: needs text=, url= or files=',
  ]);
});

// One malformed line refuses the whole declaration here as in the runner
// (save_file.rs pins this JSON as `normalized_json` writes it).
test('a grant declaration with a malformed line admits no path', () => {
  const broken = createGrantSet(JSON.parse('{"version":1,"entries":[[1,"fs.read \\"app:/data/a b\\"",["fs-read","app:","data","a b"],null],[2,"fs.write relative",null,"`relative` must be an absolute, resolved path"]],"error":"the app\'s grants did not parse: line 2: `relative` must be an absolute, resolved path","seal":"3f46888c301bd92e"}'));
  expect(grantError(broken)).toBeTruthy();
  expect(coversPath(broken, 'fs.read', 'app:/data/a b/n.txt')).toBe(false);
  expect(coversPath(GRANTS, 'fs.read', 'app:/data/a b/n.txt')).toBe(true);
});

// The web glue (picker-glue.js) reads each app file into a File named by
// its last segment and typed by its extension, and shares where
// `navigator.canShare` takes them; a fake navigator stands in.
test('app files reach navigator.share as typed Files, guarded by canShare', async () => {
  globalThis.exact ??= {};
  await import(`../web/picker-glue.js?share=${Date.now()}`);
  const api = globalThis.exact.picker({ appId: 'test.share', dispatch() {}, pickedPath: async () => 'app:/tmp/picked/1.png', log() {} });
  await api.answer(5, [{ name: 'card.png', bytes: btoa('png') }]);
  const was = Object.getOwnPropertyDescriptor(globalThis, 'navigator'), shared = [];
  let takes = true, fails = null;
  Object.defineProperty(globalThis, 'navigator', { configurable: true, writable: true, value: {
    canShare: d => takes && d.files.every(f => f instanceof File),
    share: async d => { if (fails) throw Object.assign(new Error(fails), { name: fails }); shared.push(d); },
  } });
  try {
    const picked = [{ path: 'app:/tmp/picked/1.png' }];
    expect(await api.share({ title: 'T', text: null, url: null }, picked)).toBe('share: shared');
    expect(Object.keys(shared[0])).toEqual(['title', 'files']);
    expect(shared[0].files.map(f => [f.name, f.type, f.size])).toEqual([['1.png', 'image/png', 3]]);
    fails = 'AbortError';
    expect(await api.share({ title: 'T' }, picked)).toBe('share: dismissed');
    fails = 'NotAllowedError';
    expect(await api.share({ title: 'T' }, picked)).toBe('share: refused: NotAllowedError');
    takes = false;
    expect(await api.share({ title: 'T' }, picked)).toBe('share: refused: this browser cannot share these files');
    expect(await api.share({}, [{ path: 'app:/data/missing.txt' }])).toBe('share: refused: this page has no app files');
    expect(shared.length).toBe(1);
  } finally { Object.defineProperty(globalThis, 'navigator', was); }
});

// These tables run in separate Rust, bundled-JS and lazy-glue artifacts.
// Check every entry in both directions so adding a type to only one fails.
test('picker admission and delivery agree on every filename MIME type', async () => {
  const rust = readFileSync(new URL('../../runner/src/runner/picker.rs', import.meta.url), 'utf8');
  // The runner declares extension/MIME pairs in one table.
  const body = rust.slice(rust.indexOf('const MIME_TYPES:'), rust.indexOf('/// Whether `accept`'));
  const native = Object.fromEntries([...body.matchAll(/\("([a-z0-9]+)",\s*"([^\"]+)"\)/g)].map(([, ext, mime]) => [ext, mime]));
  const js = readFileSync(new URL('./files.js', import.meta.url), 'utf8');
  const table = new Function(glueDeclarations(js, ['MIME']) + '; return MIME;')();
  const source = readFileSync(new URL('../web/picker-glue.js', import.meta.url), 'utf8');
  const bodyJS = glueDeclarations(source, ['typeFor']);
  const typeFor = new Function(bodyJS + '; return typeFor;')();
  const delivered = Object.fromEntries([...bodyJS.matchAll(/\b(\w+): '/g)].map(([, ext]) => [ext, typeFor('file.' + ext)]));
  expect(Object.keys(native).length).toBeGreaterThan(30);
  expect(table).toEqual(native);
  expect(delivered).toEqual(native);
  globalThis.exact ??= {};
  await import('../web/picker-glue.js');
  const sent = [];
  const picker = exact.picker({appId: 'mime-test', pickedPath: name => 'app:/tmp/picked/' + name,
    dispatch: (id, kind, payload) => sent.push(payload), log() {}});
  for (const [ext, mime] of Object.entries(native)) {
    const name = 'file.' + ext.toUpperCase();
    await picker.answer(1, [{name, bytes: btoa('fixture')}]);
    expect(sent.at(-1).split('\t')[2].split(';', 1)[0], name).toBe(mime);
    expect(accepts([mime], name, table[ext])).toBe(true);
    expect(accepts([mime.split('/')[0] + '/*'], name, table[ext])).toBe(true);
  }
  for (const name of ['unknown.xyz', 'png', 'file.constructor', 'file.__proto__'])
    expect(typeFor(name)).toBe('application/octet-stream');
});

test('agent TIFF and Markdown picks deliver the type admitted by their names', async () => {
  globalThis.exact ??= {};
  await import('../web/picker-glue.js');
  const sent = [];
  const picker = exact.picker({appId: 'mime-test', pickedPath: name => 'app:/tmp/picked/' + name,
    dispatch: (id, kind, payload) => sent.push(payload), log() {}});
  await picker.answer(1, ['scan.tiff', 'scan.TIF', 'notes.markdown'].map(name => ({name, bytes: btoa('fixture')})));
  expect(sent[0].split('\n').map(line => line.split('\t')[2])).toEqual(['image/tiff', 'image/tiff', 'text/markdown']);
});
