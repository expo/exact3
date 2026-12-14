import assert from 'node:assert/strict';
import { readFile, realpath } from 'node:fs/promises';
import { join, relative, resolve } from 'node:path';
import { parseAst } from 'rolldown/parseAst';
import { validName } from './store.mjs';
import { DEVICE_PAGE, deviceSeams } from './device-seams.mjs';

export const CEILING = 160 * 1024;
export const STORE = 2 * 1024, EMBED = 3 * 1024; // what a page that keeps a save, and one an app mounts (the mount reads 2,804 bytes), may add to its tier
export const DEVICES = 20 * 1024; // what a whole-game page played by its game's own bindings adds: the session's device rules (LLP 1183 D12)
/** The brotli ceilings by what a page links (LLP 1183 D12): core and 2D; sound and its page parts;
 * the capability crates; or a whole game with sound, clips and tiles. `LINKED` states what each admits. */
export const TIERS = {
  simple: { ceiling: CEILING, admits: [] },
  sound: { ceiling: CEILING + 48 * 1024, admits: ['sound'] },
  capabilities: { ceiling: 220 * 1024, admits: ['capabilities'] },
  whole: { ceiling: 300 * 1024, admits: ['sound', 'capabilities', 'whole'] },
};
/** The engine's crates of each kind a tier admits, by their rows of a delivery's ledger (`code/<crate>`). */
export const LINKED = {
  sound: ['exact-game-audio', 'exact-game-sound', 'exact-game-web-sound'],
  capabilities: ['exact-game-collide', 'exact-game-physics-kinematic', 'exact-game-steer', 'exact-game-spatial', 'exact-game-camera', 'exact-game-post'],
  whole: ['exact-game-clips', 'exact-game-tiles', 'exact-game-scene', 'exact-game-input'],
};
const FIELDS = { name: 'a short name for --game', package: 'its Cargo package', title: 'what the page is called', tier: Object.keys(TIERS).join(' | '), start: 'options => ({ ...its arguments })', keys: "{ KeyCode: 'action', ... }" };
const engine = resolve(import.meta.dir, '..');
const members = await Promise.all(Bun.TOML.parse(await readFile(join(engine, 'Cargo.toml'), 'utf8')).workspace.members.map(async member => {
  const file = join(engine, member, 'page.mjs'), page = await Bun.file(file).exists() && (await import(file)).default;
  return { dir: `game/${member}`, pkg: Bun.TOML.parse(await readFile(join(engine, member, 'Cargo.toml'), 'utf8')).package?.name, page };
}));
/** The games by their pages' names. Two pages of one name are refused: `--game NAME` would build one and say nothing of the other. */
export function gamesOf(members) {
  const paged = members.filter(m => m.page), [second, first] = paged.flatMap((m, i) => paged.slice(0, i).filter(o => o.page.name === m.page.name).map(o => [m, o]))[0] ?? [];
  assert(!second, `${first?.dir}/page.mjs and ${second?.dir}/page.mjs both name their page ${second?.page.name}, and --game ${second?.page.name} would build one and say nothing of the other; fix: give one of them another name`);
  return Object.fromEntries(paged.map(m => [m.page.name, { ...m.page, dir: m.dir }]));
}
export const games = gamesOf(members);
/** A bridge accepts a text command. A page with no bridge can still mount its assets. */
export function embedSource(source, command, messagesIn, bridge) {
  const shape = typeof command === 'string' && Object.hasOwn(messagesIn ?? {}, command) && messagesIn[command];
  assert(bridge ? shape === 'Str' || (Number.isInteger(shape?.str) && shape.str > 0) : command === undefined,
    `embed.command "${command}" must name a text input in the game's schema`);
  return source.replace('EMBED_COMMAND', () => JSON.stringify(command ?? null));
}
/** `--game` names a game in the tree or the directory of a description. */
export async function selectGame(argv) {
  const at = argv.indexOf('--game'), named = at >= 0 ? argv[at + 1] ?? '' : '', dir = games[named]?.dir ?? named.replace(/\/(?:page\.mjs)?$/, '');
  assert(named && await Bun.file(`${dir}/page.mjs`).exists(), `${named ? `unknown game ${JSON.stringify(named)}` : 'no game named'}; fix: pass --game ${Object.keys(games).join(', --game ')}, or --game <the directory of a page.mjs>`);
  const game = await readPage(dir);
  if (argv.includes('--looks')) game.looks = relative(game.own ? await realpath(game.dir) : game.dir, resolve(argv[argv.indexOf('--looks') + 1])) || '.';
  if (!argv.includes('--store')) return game;
  assert(argv.includes('--check') && game.check?.instrument && game.check.store, '--store needs --check and an instrumented game; fix: pass --game drift or --game sounding with --check --store');
  return {
    ...game,
    entry: game.check.store,
    dist: `${game.dist}-kept`,
    record: { nightly: `${game.name}-kept-nightly`, stable: `${game.name}-kept-stable` },
    store: { save: 'whole-save', settings: 'player-settings', persist: true },
    ceiling: game.ceiling + STORE,
  };
}
/** What `start`'s object cannot be evaluated with alone, where the worker pastes it: each with its line and column in `text`. */
const ALONE = ['options', 'BigInt'];
const OUTSIDE = { ThisExpression: 'this', AwaitExpression: 'await', YieldExpression: 'yield', ImportExpression: 'import()', MetaProperty: 'import.meta', Super: 'super', NewExpression: 'new', TaggedTemplateExpression: 'a call', ArrowFunctionExpression: 'a function', FunctionExpression: 'a function', ClassExpression: 'a class' };
function notAlone(object, text) {
  const found = [];
  const visit = (node, parent, key) => {
    const what = node.type === 'Identifier'
      ? !ALONE.includes(node.name) && !(['property', 'key'].includes(key) && !parent.computed) && `the name ${node.name}`
      : node.type === 'CallExpression' ? !(node.callee.type === 'Identifier' && node.callee.name === 'BigInt') && 'a call' : OUTSIDE[node.type];
    if (what) found.push({ what, at: node.start });
    if (node.type in OUTSIDE) return;
    for (const [field, value] of Object.entries(node)) for (const child of [value].flat()) if (typeof child?.type === 'string') visit(child, node, field);
  };
  visit(object);
  return found.sort((a, b) => a.at - b.at).map(({ what, at }) => { const lines = text.slice(0, at).split('\n'); return `${what} at ${lines.length}:${lines.at(-1).length + 1}`; });
}
/** A page's description, refused field by field before anything compiles. */
export async function readPage(dir) {
  const file = `${dir}/page.mjs`, text = await readFile(file, 'utf8'), page = (await import(resolve(file))).default ?? {};
  for (const [field, form] of Object.entries(FIELDS)) assert(page[field] !== undefined || (field === 'keys' && page.devices), `${file} has no ${field}; fix: add ${field}: ${form}`);
  if (page.frameRate !== undefined) assert(typeof page.frameRate === 'boolean', `${file}'s frameRate must be boolean. Set frameRate to true to offer game.onFrame on the delivered page.`);
  if (page.devices !== undefined) assert(page.devices === true && page.tier === 'whole' && page.keys === undefined && page.store === undefined && page.embed === undefined, `${file} plays by its game's own bindings (devices), which the whole-game tier alone has and which replace the table of keys; fix: write devices: true with tier: 'whole' and no keys (a store or an embedding beside them is not built yet)`);
  assert(typeof page.tier === 'string' && Object.hasOwn(TIERS, page.tier), `${file} names the tier ${JSON.stringify(page.tier)}; fix: name one of ${Object.keys(TIERS).join(', ')}`);
  const manifest = `${dir}/Cargo.toml`, toml = await Bun.file(manifest).exists() && Bun.TOML.parse(await readFile(manifest, 'utf8')), beside = toml && toml.package?.name;
  assert(page.package === beside, `${file} names the package ${page.package}, and the crate beside it (${manifest}) is ${beside || 'absent'}; fix: put page.mjs beside its game's Cargo.toml and name that crate's [package].name`);
  assert(toml.workspace || members.some(m => m.pkg === page.package), `${file} names the package ${page.package}, which no member of game/Cargo.toml is; fix: name the game's package, and list its directory in the workspace's members`);
  assert(Object.entries(page.keys ?? {}).every(([code, action]) => /^\w+$/.test(code) && /^[\w-]+$/.test(action)), `${file}'s keys are not key codes to action names; fix: write keys: ${FIELDS.keys}`);
  const { module, exports } = page.check ?? {};
  assert(!module || (Array.isArray(exports) && exports.length && exports.every(name => /^[A-Za-z_$][\w$]*$/.test(name))), `${file} has check.module and no check.exports; fix: add check.exports: ['the names the page imports from ${module}']`);
  if (page.store !== undefined) {
    const { save, settings, persist } = page.store ?? {};
    const name = value => { try { return validName(value) === value; } catch { return false; } }; // the store's own rule
    assert(name(save) && name(settings) && typeof persist === 'boolean', `${file}'s store is invalid; fix: write store: { save: 'whole-save', settings: 'player-settings', persist: true | false }`);
    assert(save !== settings, `${file}'s store save and settings names are the same; fix: give each a distinct name`);
  }
  if (page.away !== undefined) assert(typeof page.away?.topic === 'string' && page.away.topic.length > 0 && Number.isSafeInteger(page.away.most) && page.away.most > 0, `${file}'s away is invalid; fix: write away: { topic: 'a duration topic', most: positive milliseconds }`);
  if (page.embed !== undefined) assert(typeof page.embed?.html === 'string' && (page.embed.command === undefined || typeof page.embed.command === 'string'), `${file}'s embed is invalid; fix: write embed: { html: 'web/embed.html', command: 'the-message-topic' }`);
  const start = parseAst(text).body.find(s => s.type === 'ExportDefaultDeclaration')?.declaration.properties?.find(p => p.key?.name === 'start')?.value;
  assert(start?.type === 'ArrowFunctionExpression' && !start.async && start.params.map(p => p.name).join() === 'options' && start.body.type === 'ObjectExpression', `${file}'s start is not written options => ({ ... }); fix: write it so, an object of the game's arguments over the page's options`);
  const loose = notAlone(start.body, text);
  assert.deepEqual(loose, [], `${file}'s start does not stand alone: ${loose.join(', ')}; fix: write the value inline, or take it from options (the worker evaluates the object by itself, where only ${ALONE.join(' and ')} are in scope)`);
  return { ...page, dir, own: !!toml.workspace, wasm: page.package.replaceAll('-', '_'), dist: join(dir, page.dist ?? 'web/dist'), ceiling: TIERS[page.tier].ceiling + (page.store ? STORE : 0) + (page.embed ? EMBED : 0) + (page.devices ? DEVICES : 0), startText: text.slice(start.body.start, start.body.end) };
}
/** A page claims no lower tier than its compiler module's links, before optimization merges or inlines their names. */
export function assertTierLinks(page, rows) {
  const linked = Object.entries(LINKED).flatMap(([kind, crates]) => crates.filter(crate => Object.hasOwn(rows, `code/${crate}`)).map(crate => ({ crate, kind })));
  const outside = linked.filter(({ kind }) => !TIERS[page.tier].admits.includes(kind));
  const fits = Object.keys(TIERS).find(tier => linked.every(({ kind }) => TIERS[tier].admits.includes(kind)));
  assert(!outside.length, `${page.name}'s page links ${outside.map(({ crate, kind }) => `${crate} (${kind})`).join(', ')}, which its tier ${page.tier} does not admit; fix: write tier: '${fits}' in ${page.dir}/page.mjs`);
}
/** A page's seams, each written once: its keys, optional store, and encoded start arguments. */
export function pageSeams(sources, game) {
  const keys = `{ ${Object.entries(game.keys ?? {}).map(([code, action]) => `${code}: '${action}'`).join(', ')} }`;
  const setup = game.store ? `const keeper = await import('./store.mjs').then(m => m.default('page', ${keys}, ${JSON.stringify(game.store)})).catch(error => { ${game.away ? 'abort.abort(); ' : ''}worker.terminate(); throw error; }), keys = keeper.keys; ${game.embed ? `mountClose.storeClose = () => keeper.close(); if (options.signal?.aborted) { keeper.close(); throw Error('mount cancelled'); }` : ''} if (keeper.error) report(String(keeper.error));` : game.devices ? DEVICE_PAGE(game) : `const keys = ${keys};`;
  const seams = [['./host.mjs', 'PAGE_KEYS_SETUP', setup], ['./host.mjs', '/* PAGE_STORE_OPTIONS */', (game.store ? 'workerOptions.stored = keeper.stored; ' : '') + (game.away ? 'workerOptions.hidden = document.hidden;' : '')], ['./host.mjs', '/* PAGE_STORE_STARTED */', game.store ? 'if (started.storeError) { report(started.storeError); await keeper.reject(report); }' : ''], ['./host.mjs', '/* PAGE_STORE_API */', game.store ? '...keeper.controls({ request, release, held, contacts, stop: () => worker.terminate() }), record: keeper.stored?.resume?.page,' : ''], ['./host.mjs', '/* PAGE_STORE_CLOSE */', game.store ? 'keeper.close();' : ''], ['./worker.mjs', '/* PAGE_STORE_RESTORE */', game.store ? "startRefusal = await wait(import('./store.mjs').then(m => m.default('restore', options.stored, { put, invoke }))); current();" : ''], ['./worker.mjs', 'PAGE_START', game.startText]];
  if (sources['./store.mjs']) seams.push(['./store.mjs', '/* PAGE_AWAY_ENABLED */ true', String(!!game.away)]);
  seams.push(['./worker.mjs', '/* PAGE_AWAY */ null', JSON.stringify(game.away ?? null)], ['./host.mjs', '/* PAGE_SAVE */', '']);
  if (game.away) seams[0][2] = `let frozen = false, ready = false;
  const visibility = () => { if (ready) { if (document.hidden || frozen) release(); request('suspend', { value: resting() }).catch(failure); } };
  listen(document, 'visibilitychange', visibility);
  listen(document, 'freeze', () => { frozen = true; visibility(); });
  listen(document, 'resume', () => { frozen = false; visibility(); });\n  ` + setup;
  if (game.away) seams.push(['./host.mjs', 'const resting = () => suspended || document.hidden;', 'const resting = () => suspended || document.hidden || frozen;'], ['./host.mjs', "listen(document, 'visibilitychange', () => { if (document.hidden) release(); request('suspend', { value: resting() }).catch(failure); });\n  if (document.hidden || workerOptions.hidden) await request('suspend', { value: document.hidden });", "ready = true; await request('suspend', { value: resting() });"]);
  seams.push(...deviceSeams(sources, game));
  for (const [id, seam, text] of [...['./host.mjs', './worker.mjs'].flatMap(id => [[id, /\bLOOKS\b/g, String(!!game.looks)], [id, /\bFRAME_RATE\b/g, String(!!game.frameRate)]]), ...seams]) {
    if (typeof seam === 'string') assert.equal(sources[id].split(seam).length, 2, `${id} holds no single ${seam}; fix: write the seam once`);
    sources[id] = sources[id].replace(seam, () => text);
  }
}

