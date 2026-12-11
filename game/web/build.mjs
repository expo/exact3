import { assertBunVersion } from './bun-pin.mjs';
import assert from 'node:assert/strict';
import { copyFile as copyDisk, lstat, mkdir, readFile, readdir, realpath, rename, rm, stat, statfs, writeFile as writeDisk } from 'node:fs/promises';
import { basename, delimiter, dirname, extname, isAbsolute, join, posix, relative, resolve, sep } from 'node:path';
import { homedir } from 'node:os';
import { brotliCompressSync, gzipSync } from 'node:zlib';
import { inspectWasm } from '../../gpu/ring/tests/wasm-bytes.mjs';
import { assertNoPost } from '../post/tests/linked.mjs';
import { demangle, stripNames, ledger, compareLedger, assertNoOrderedMap } from './build-ledger.mjs';
import { placeStart } from './head.mjs';
import { publication } from './plain.mjs';
import { assertNoDevelopment } from './development-scan.mjs';
import { cargoEnv } from '../dev/line.mjs';
import { placeOf, seedHeld, withPageContent } from '../dev/place.mjs';

assertBunVersion();
const { rolldown } = await import('./bundler-pin.mjs');
const { parseAst } = await import('rolldown/parseAst');
const { minifySync } = await import('rolldown/utils');
const pages = await import('./pages.mjs');
export const { CEILING, TIERS, LINKED, games, selectGame, readPage, pageSeams, assertTierLinks } = pages;
export const NIGHTLY = 'nightly-2026-08-21';
export const NIGHTLY_CARGO = ['-Zbuild-std=std,panic_abort', '-Zbuild-std-features=optimize_for_size'];
export const NIGHTLY_RUSTC = ['-Zunstable-options', '-Cpanic=immediate-abort', '-Zlocation-detail=none'];
export const sourcePathFlags = sysroot => [[homedir(), '/home'], [resolve('.'), '/src'], [sysroot, '/rust/sysroot']].map(([a, b]) => `--remap-path-prefix=${a}=${b}`);
import { pageWasm } from '../scripts/artifact.mjs';
import { optimizeWasm, OPTIMIZER_VERSION, ownCopy, resolveOptimizer } from '../scripts/optimizer.mjs';
export { optimizeWasm, OPTIMIZER_VERSION, assertOptimizerVersion } from '../scripts/optimizer.mjs';
import { assertDeviceExports, assertNoDeviceRules, assertOneCallDriver } from './tests/devices.mjs';
const named = 'fix: pass --toolchain stable or --toolchain nightly-YYYY-MM-DD, or set EXACT_GAME_WEB_TOOLCHAIN to one';
export function selectToolchain(argv, env) {
  const at = argv.indexOf('--toolchain');
  const name = at >= 0 ? argv[at + 1] : 'EXACT_GAME_WEB_TOOLCHAIN' in env ? env.EXACT_GAME_WEB_TOOLCHAIN : NIGHTLY;
  if (name === 'stable') return { name, nightly: false, kind: 'stable' };
  if (/^nightly(-\d{4}-\d{2}-\d{2})?$/.test(name ?? '')) return { name, nightly: true, kind: 'nightly' };
  throw Error(`toolchain ${JSON.stringify(name ?? '')} is neither stable nor a nightly; ${named}`);
}
export function toolchainEnv(toolchain, env) {
  const { RUSTUP_TOOLCHAIN: _, ...native } = env;
  return { native, wasm: toolchain.nightly ? { ...native, RUSTUP_TOOLCHAIN: toolchain.name } : native };
}
export function assertSeed(seed, known) {
  assert(known.includes(seed), `--seed ${JSON.stringify(seed ?? '')} names no seeded failure; fix: name one of ${known.join(', ')}`);
}
export function assertToolchainsAgree(miriUnit, cargoCheck) {
  const miri = miriUnit.match(/rustup run (nightly-[\d-]+) /)?.[1], web = cargoCheck.match(/WEB_TOOLCHAIN = '([^']+)'/)?.[1];
  assert.deepEqual({ miri, web }, { miri: NIGHTLY, web: NIGHTLY }, `the pinned nightly differs; fix: name ${NIGHTLY} in all three, or move all three together`);
}
const RECORD = 'game/web/bytes-recorded.json';
export const recordKindFor = (game, kind) => kind && (game.record?.[kind] || `${game.name}-${kind}`);
export function recordedRow(records, kind, command, file = RECORD) {
  const row = records[kind];
  assert(row, `${file} has no "${kind}" row; fix: run ${command}, which records this reading as its row`);
  assert(Number.isInteger(row.total) && row.total > 0 && Array.isArray(row.grow), `the ${kind} row of ${file} needs a positive integer total and a grow list`);
  assert(row.tierAllowance === undefined || allowanceValid(row.tierAllowance), `the ${kind} tierAllowance needs whole kibibytes and a reason; fix: write "tierAllowance": {"bytes": <a multiple of 1024>, "for": "what exceeds the tier"}`);
  for (const g of row.grow) assert(Number.isInteger(g.bytes) && g.bytes > 0 && typeof g.for === 'string' && g.for.trim(), `a ${kind} grow entry needs a positive integer of bytes and a sentence: ${JSON.stringify(g)}`);
  return row;
}
/** The brotli total only falls and stays under its reached ceiling; growth says what it buys.
 * `SLACK` covers checkout-path differences in symbol hashes. A row over its tier states a fixed
 * `tierAllowance` in whole kibibytes with its reason; its tier's limit is the ceiling, that and `SLACK`. */
export const SLACK = 512;
const allowanceValid = a => Number.isInteger(a?.bytes) && a.bytes > 0 && a.bytes % 1024 === 0 && typeof a.for === 'string' && !!a.for.trim();
export const tierLimit = (ceiling, row) => ceiling + (row?.tierAllowance?.bytes ?? 0) + SLACK;
export function assertRecorded(bytes, row, kind, ceiling = CEILING, allowance = 0, file = RECORD) {
  const limit = row.total + row.grow.reduce((n, g) => n + g.bytes, 0);
  const room = allowance ? `${allowance} are allowed for the page's optional parts, and ${SLACK} for where the tree is checked out` : `${SLACK} are allowed for where the tree is checked out`;
  assert(bytes <= limit + allowance + SLACK, `the ${kind} delivery is ${bytes} bytes under brotli, ${bytes - limit} over its record of ${limit} (${room}); fix: remove the bytes, or add {"bytes": ${bytes - limit}, "for": "what they buy"} to ${kind}.grow in ${file}`);
  assert(bytes >= limit - 1024, `the ${kind} delivery is ${bytes} bytes under brotli, ${limit - bytes} under its record of ${limit}; fix: write "total": ${bytes}, "grow": [] for ${kind} in ${file}`);
  const over = bytes - tierLimit(ceiling, row);
  assert(over <= 0, `the ${kind} delivery is ${bytes} bytes under brotli, ${over} byte${over === 1 ? '' : 's'} over its tier's limit: the ceiling of ${ceiling}${row.tierAllowance ? `, its tierAllowance of ${row.tierAllowance.bytes}` : ''} and ${SLACK} for where the tree is checked out; fix: remove the bytes`);
}
export const deliveryRefusalMarkers = [
  ['unsupported save version', "the save's format is version"],
  ['bad argument', 'encode game arguments'],
  ['past tick input', 'stamp it with a tick that has not run'],
  ['draw beyond geometry', 'draw a range inside the geometry registered'],
  ['geometry vertices', 'pass whole vertices of the layout'],
  ['integer atlas refusal', 'pass four bytes a pixel'],
  ['float radius refusal', 'must be positive'],
  ['collide shear refusal', "scale a collider's chain"],
  ['kinematic pairs refusal', 'raise `Limits::PAIRS`'],
  ['steer rotation refusal', 'normalize the rotation before steering'],
  ['camera bounds refusal', 'bounds require camera rotation'],
  ['audio batch refusal', 'a batch is missing'],
  ['audio ratio refusal', 'is a finite ratio from 0 up to 256'],
  ['unlisted effect refusal', 'to its Post registration'],
];
/** A marker for each piece of three words or more between a store fallback refusal's arguments, so a delivery that keeps any piece of one is refused. */
export const storeRefusalMarkers = source => Object.entries(refusalTable(source, 6)).flatMap(([code, { template }]) => template.split(/\{\w+\}/).filter(piece => (piece.match(/[a-z]+/g) ?? []).length >= 3).map(piece => [`store fallback ${code} refusal`, piece]));
export function assertNoRefusalSentences(wasm, markers = deliveryRefusalMarkers) {
  const found = markers.filter(([, text]) => wasm.includes(Buffer.from(text))).map(([name]) => name);
  assert.deepEqual(found, [], `delivery wasm retains refusal sentences: ${found.join(', ')}`);
}
export const DESCRIPTIVE = [/(?:^|[<\s])exact_game_core::authoring::describe(?:d::|::|$)/, /(?: as exact_game_data::Data>|^exact_game_data::Data)::about(?:::|$)/];
export const DESCRIBED = Buffer.from('exact-described\x7f', 'latin1');
export function assertNothingDescriptive(names, wasm) {
  const found = [...new Set(names.filter(n => DESCRIPTIVE.some(p => p.test(n))))];
  if (wasm?.includes(DESCRIBED)) found.push('the data of a type\'s notes for tools (its marker)');
  assert.deepEqual(found, [], `a delivery holds the authoring description: ${found.join(', ')}; fix: call \`authoring::describe\` from a native program alone, and walk an \`Authored\` list in a delivery with a \`Listing\` that takes no name or shape`);
}
export function assertNoNames(wasm, names, held) {
  const found = [...new Set(Object.values(names))].filter(name => name.length >= 4 && wasm.includes(Buffer.from(name))).sort();
  assert.deepEqual(found, held, `delivery wasm holds names the sidecar owns: ${found.join(', ')}, against the list ${held.join(', ')}; fix: reach a name through data::shown, or remove one gone from the page's namesHeld`);
}
export const AUDIO_LIST = 'exact-game-audio::exact_game_audio', POST_LISTS = 'exact-game-post::', HEARD_SET = /^<exact_game_audio::sound::heard::Heard>::set\b/;
export const frameMipCommands = names => names.some(name => /(?:Registrar>?::mip_array|Renderer>?::write_layer_mip)/.test(name));
export const frameComputeCommands = names => names.some(name => /(?:Registrar>?::(?:compute_pipeline|storage_texture|mip_view)|Renderer>?::(?:compute_pass|read_buffer)|::compute_histogram_pass\b)/.test(name));
export const wireMode = (source, reading) => source.replace(/const strict = .+; let offset = 0;/, `const strict = ${reading}, sizing = false, reading = ${reading}; let offset = 0;`).replace('function encode(value, shape, bytes)', reading ? 'function encode(value, shape, bytes)' : 'function encode(value, shape)');
export const soundGate = (source, sounds, assets = false, embed = false, bridge = false, gamepad = false, osText = false) => `const SOUND = ${sounds}, ASSETS = ${assets}, EMBED = ${embed}, BRIDGE = ${bridge}, GAMEPAD = ${gamepad}, OS_TEXT = ${osText};\n${source}`;
export function startEarly(html, say = reason => console.error(`the page's head is not read with confidence (${reason}), so its worker starts at open; fix: end what the head leaves open`), place = placeStart) {
  assert(html.includes('<meta charset="utf-8">'), 'a page\'s HTML has no <meta charset="utf-8">; fix: begin it with one, which the start\'s head follows');
  const { at, unsure } = place(html);
  if (unsure) return (say(unsure), html);
  return `${html.slice(0, at)}<link rel="modulepreload" href="./host.mjs"><script data-worker>{const s=document.currentScript,u=new URL('./worker.mjs',document.baseURI).href,w=s.worker=new Worker(u,{type:'module'});w.url=u;w.onerror=e=>{e.preventDefault();w.failed=e};const h=()=>{s.worker?.terminate();delete s.worker};s.end=()=>removeEventListener('pagehide',h);addEventListener('pagehide',h)}</script>${html.slice(at)}`;
}
export const marked = code => code.replace(/\bMARKS\b/g, 'true');
export const CHECK_ONLY = { exports: ['sound_hold', 'sound_rewind', 'sound_confirm', 'drift_hash', 'adopt_staged', 'probe_fork', 'forked_save', 'commit_staged', 'save_with_content', 'reconcile_actions', 'holding_actions'], proof: 'exact_scenario_', messages: ['rollback'] };
export function assertNoCheckOnly(exports, code) {
  const found = [...CHECK_ONLY.exports.filter(n => exports.includes(n) || code.includes(n)), ...exports.filter(n => n.startsWith(CHECK_ONLY.proof)), ...(code.includes(CHECK_ONLY.proof) ? [`the proof's ${CHECK_ONLY.proof} exports`] : []), ...CHECK_ONLY.messages.filter(m => new RegExp(`['"\`]${m}['"\`]|\\b${m}:`).test(code)), ...(/\bperformance\.mark\b|\bMARKS\b/.test(code) ? ['the start\'s timing marks'] : [])];
  assert.deepEqual(found, [], `a delivery holds what a check build alone may: ${found.join(', ')}; fix: export test and architecture hooks only in their check builds`);
}
export const protocolOf = (table, capabilities = []) => Object.fromEntries(Object.entries(table)
  .filter(([, row]) => !row['@capability'] || capabilities.includes(row['@capability'])).map(([name, { '@capability': _, ...fields }]) => [name, Object.fromEntries(Object.entries(fields).map(([key, kind]) => [key, typeof kind === 'string' ? kind : capabilities.reduce((value, cap) => kind[cap] ?? value, kind.default)]))]));
export function assertHeard(game, names, exports) {
  const registered = Object.values(names).includes(AUDIO_LIST);
  assert(!registered || exports.includes('sound_new'), `${game} registers sound (exact_game_audio::list()) and its wasm exports no sound hook, so it would play nothing; fix: add exact_game_web_sound::export!(<the game's sounds>); beside exact_game_web::export!`);
  return registered;
}
export function assertKindCeilings(kinds, allow = {}) {
  const orderedLimit = allow.ordered ?? 12_000, ordered = kinds['ordered map']?.bytes ?? 0;
  assert(ordered <= orderedLimit, `ordered map function bodies are ${ordered} bytes; the ceiling is ${orderedLimit}`);
  const sortLimit = allow.sort ?? 9_000, sorts = kinds['slice sort']?.bytes ?? 0;
  assert(sorts <= sortLimit, `slice sort function bodies are ${sorts} bytes; the ceiling is ${sortLimit}`);
  const floatLimit = allow.float ?? 0, floats = kinds['float formatting']?.bytes ?? 0;
  assert(floats <= floatLimit, `float formatting function bodies are ${floats} bytes; the ceiling is ${floatLimit}`);
}
export const refusalSources = game => [
  ['game/data/src/refusal.rs', 8], ['game/session/src/refusal.rs', 77], ['game/2d/src/refusal.rs', 38],
  ['game/render-core/src/refusal.rs', 73], ['game/collide/src/refusal.rs', 18], ['game/kinematic/src/refusal.rs', 8],
  ['game/steer/src/refusal.rs', 18], ['game/camera/src/refusal.rs', 21], ['game/clips/src/refusal.rs', 45], ['game/replay/src/refusal.rs', 119],
  ['game/store/src/lending.rs', 1], ['game/store/src/refusal.rs', 6], ['game/core/src/scratch.rs', 1], ['game/core/src/present/scopes.rs', 5], ['game/core/src/content.rs', 10], ['game/scene/src/refusal.rs', 18], ['game/input/src/refusal.rs', 3], ['game/input/src/errors.rs', 8], ['game/mesh/src/refusal.rs', 1],
  ['game/core/src/save/migration.rs', 2], ['game/render-core/src/lit.rs', 2],
  ['game/core/src/development.rs', 2],
  ...(game.store ? [['game/durable/src/refusal.rs', 4]] : []), ...(game.devices ? [['game/session/src/devices.rs', 11]] : []),
  ...(game.refusals ? [[join(game.dir, game.refusals.file), game.refusals.count]] : []), ['game/audio/src/refusal.rs', 34],
];
export const refusalCheckSources = game => refusalSources({ ...game, store: game.store ?? {} });
export function refusalTable(source, expected = 14) {
  const rows = [...source.matchAll(/(\w+)\(([^)]*)\) = "(E\d{4})": "((?:[^"\\\n]|\\.)+)";/g)];
  assert.equal(rows.length, expected, `expected ${expected} refusals, found ${rows.length}`);
  assert.equal(new Set(rows.map(r => r[3])).size, rows.length, 'refusal codes are unique');
  return Object.fromEntries(rows.map(([, , args, code, template]) => [code, {
    template: JSON.parse(`"${template}"`),
    arguments: args.trim() ? args.split(',').map(a => a.trim().split(':')[0].trim()) : [],
  }]));
}
export function assertNoDeliveryQueue(game, names) {
  const found = names.filter(name => name.includes('exact_game_session::deliver::'));
  assert.deepEqual(found, [], `${game} makes no reader and its wasm links the delivery queue (${found.length} functions); fix: reach the queue only from Session::reader`);
}
export function withoutGate(source, gate) {
  const out = source.replace(new RegExp(`(?:const|let) \\w+ = ${gate}\\b[^;]*;\\s*`, 'g'), '').replace(new RegExp(`if \\(${gate}\\b[^)]*\\) [^;]*;\\s*`, 'g'), '').replace(new RegExp(`\\b${gate} && [^;]*;\\s?`, 'g'), '').replace(new RegExp(`\\b${gate} \\? \\{[^}]*\\} : `, 'g'), '');
  assert(!new RegExp(`(?<!\`)\\b${gate}\\b(?!\`)`).test(out), `an engine ${gate} gate has no deletable form; fix: write it as a guarded call, statement, value or object`);
  return out;
}
export const withoutSound = source => withoutGate(source, 'SOUND');
export function withoutAssets(source) {
  const out = source.replace(/if \(ASSETS\) ([^;]+);\s*else \{ ([^}]*) \}/g, '$2').replace(/if \(ASSETS\) [^;]+;\s*/g, '').replace(/const assets = ASSETS && [^;]+;\s*/g, '').replace(/const (\w+) = ASSETS \? ([^;]+) : ([^;]+);/g, 'const $1 = $3;').replace(/\bASSETS \? \{[^}]*\} : /g, '');
  assert(!/(?<!`)\bASSETS\b(?!`)/.test(out), 'an engine ASSETS gate has no deletable form; fix: write it as a guarded statement, value or object');
  return out;
}
/** Deletes engine-only embed branches before any authored text is inserted. */
export function withoutEmbed(source) {
  const edits = [];
  const value = node => {
    if (node?.type === 'Identifier' && node.name === 'EMBED') return false;
    if (node?.type === 'UnaryExpression' && node.operator === '!' && value(node.argument) !== undefined) return !value(node.argument);
    if (node?.type === 'LogicalExpression') {
      const a = value(node.left), b = value(node.right);
      if (node.operator === '&&' && (a === false || b === false)) return false;
      if (node.operator === '||' && (a === true || b === true)) return true;
    }
  };
  const walk = node => {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'IfStatement' && value(node.test) === false) { edits.push([node.start, node.end, node.alternate ? source.slice(node.alternate.start, node.alternate.end) : '']); return; }
    const folded = value(node);
    if (folded !== undefined) { edits.push([node.start, node.end, String(folded)]); return; }
    for (const child of Object.values(node)) if (Array.isArray(child)) child.forEach(walk); else if (child && typeof child === 'object') walk(child);
  };
  walk(parseAst(source));
  for (const [start, end, text] of edits.sort((a, b) => b[0] - a[0])) source = source.slice(0, start) + text + source.slice(end);
  return source;
}
/** Deletes opt-in GPU feature branches and helpers guarded by `flag` and optional `/* TAG * /` blocks. */
function withoutFlag(source, flag, tag) {
  source = source.replace(new RegExp(`/\\* ${tag} \\*/[\\s\\S]*?/\\* ${tag}_END \\*/\\s*`, 'g'), '');
  const edits = [];
  const value = node => {
    if (node?.type === 'Identifier' && node.name === flag) return false;
    if (node?.type === 'UnaryExpression' && node.operator === '!' && value(node.argument) !== undefined) return !value(node.argument);
    if (node?.type === 'LogicalExpression') {
      const a = value(node.left), b = value(node.right);
      if (node.operator === '&&' && (a === false || b === false)) return false;
      if (node.operator === '||' && (a === true || b === true)) return true;
    }
  };
  const walk = node => {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'ExportNamedDeclaration' && node.declaration?.declarations?.some(d => d.id.name === flag)) { edits.push([node.start, node.end, `export const ${flag} = false;`]); return; }
    if (node.type === 'IfStatement') {
      const v = value(node.test);
      if (v === false) { edits.push([node.start, node.end, node.alternate ? source.slice(node.alternate.start, node.alternate.end) : '']); return; }
      if (v === true) { edits.push([node.start, node.end, source.slice(node.consequent.start, node.consequent.end)]); return; }
    }
    if (node.type === 'ConditionalExpression') {
      const v = value(node.test);
      if (v === false) { edits.push([node.start, node.end, source.slice(node.alternate.start, node.alternate.end)]); return; }
      if (v === true) { edits.push([node.start, node.end, source.slice(node.consequent.start, node.consequent.end)]); return; }
    }
    if (node.type === 'LogicalExpression') {
      const a = value(node.left), b = value(node.right);
      if (node.operator === '&&' && (a === false || b === false)) { edits.push([node.start, node.end, 'false']); return; }
      if (node.operator === '&&' && a === true) { edits.push([node.start, node.end, source.slice(node.right.start, node.right.end)]); return; }
      if (node.operator === '||' && a === false) { edits.push([node.start, node.end, source.slice(node.right.start, node.right.end)]); return; }
      if (node.operator === '||' && b === false) { edits.push([node.start, node.end, source.slice(node.left.start, node.left.end)]); return; }
    }
    for (const child of Object.values(node)) if (Array.isArray(child)) child.forEach(walk); else if (child && typeof child === 'object') walk(child);
  };
  walk(parseAst(source));
  for (const [start, end, text] of edits.sort((a, b) => b[0] - a[0])) source = source.slice(0, start) + text + source.slice(end);
  return source;
}
/** Resolves whether GPU timestamp queries are enabled for a web build. */
export function resolveTimestamps(game, development, argv = []) {
  const on = argv.lastIndexOf('--timestamps'), off = argv.lastIndexOf('--no-timestamps');
  return on !== off ? on > off : typeof game.timestamps === 'boolean' ? game.timestamps : development;
}
/** Deletes opt-in GPU timestamp query branches and helpers when timestamps are disabled. */
export function withoutTimestamps(source) {
  const out = withoutFlag(source, 'gpuTimestamps', 'TIMESTAMPS');
  assert(!/timestamp-query|createQuerySet|resolveQuerySet|timestampWrites/.test(out), 'a timestamps gate was not removed; fix: guard timestamp code behind gpuTimestamps');
  return out;
}
/** Deletes opt-in GPU compute branches and helpers when compute is disabled. */
export function withoutCompute(source, checkRing = true) {
  const out = withoutFlag(source, 'computeCommands', 'COMPUTE');
  if (checkRing) assert(!/createComputePipelineAsync|beginComputePass|dispatchWorkgroups|BufferReadback|CreateTextureViewMip|StorageReadWrite|STORAGE_BINDING/.test(out), 'a compute gate was not removed; fix: guard compute code behind computeCommands');
  else assert(!/STORAGE_BINDING|commandReaders\[3[1-9]\]/.test(out), 'a compute reader gate was not removed; fix: guard compute readers behind computeCommands');
  return out;
}
/** Declares gates before authored seams, retaining each deletion-equivalent variant. */
export function gateSeams(sources, game, sound, assets, bridge = false) {
  const bare = { sound: {}, assets: {}, embed: {}, gamepad: {}, osText: {}, timestamps: {} }, names = ['./host.mjs', './worker.mjs'], osText = !!game.osText;
  for (const name of names) {
    bare.sound[name] = soundGate(withoutGate(sources[name], 'SOUND'), false, assets, !!game.embed, bridge, !!game.gamepad, osText);
    bare.assets[name] = soundGate(withoutAssets(sources[name]), sound, false, !!game.embed, bridge, !!game.gamepad, osText);
    bare.embed[name] = soundGate(withoutEmbed(sources[name]), sound, assets, false, bridge, !!game.gamepad, osText);
    bare.gamepad[name] = soundGate(withoutGate(sources[name], 'GAMEPAD'), sound, assets, !!game.embed, bridge, false, osText);
    bare.osText[name] = soundGate(withoutGate(sources[name], 'OS_TEXT'), sound, assets, !!game.embed, bridge, !!game.gamepad, false);
    bare.timestamps[name] = soundGate(withoutTimestamps(sources[name]), sound, assets, !!game.embed, bridge, !!game.gamepad, osText);
    sources[name] = soundGate(sources[name], sound, assets, !!game.embed, bridge, !!game.gamepad, osText);
  }
  for (const variant of [sources, ...Object.values(bare)]) pageSeams(variant, game);
  for (const kind of Object.keys(bare)) for (const name of names) bare[kind][name] = [sources[name], bare[kind][name]];
  if ('./ring/ring.mjs' in sources) bare.timestamps['./ring/ring.mjs'] = [sources['./ring/ring.mjs'], withoutTimestamps(sources['./ring/ring.mjs'])];
  bare.compute = {};
  if ('./ring/ring.mjs' in sources) bare.compute['./ring/ring.mjs'] = [sources['./ring/ring.mjs'], withoutCompute(sources['./ring/ring.mjs'])];
  if ('./ring/command-reader.mjs' in sources) bare.compute['./ring/command-reader.mjs'] = [sources['./ring/command-reader.mjs'], withoutCompute(sources['./ring/command-reader.mjs'], false)];
  return bare;
}
export function functionKind(name) {
  if (name.includes('alloc::collections::btree')) return 'ordered map';
  if (name.includes('core::slice::sort')) return 'slice sort';
  if (name.includes('core::num::imp::flt2dec') || name.includes('core::fmt::float')) return 'float formatting';
  if (name.includes('core::ptr::drop_glue')) return 'drop glue';
  const crate = name.match(/^<?(exact_(?:game|gpu)_\w+?)::/)?.[1];
  if (crate) return crate.replaceAll('_', '-');
  if (/(?:^|::)(?:fmt|panicking|panic|unwrap_failed|expect_failed|assert_failed)(?:::|$)|rust_(?:begin_unwind|panic)|__rg_oom/.test(name)) return 'formatting, strings and panics';
  if (/^(?:<)?(?:alloc|core)::/.test(name)) return 'standard generics';
  return 'other';
}
function normId(from, spec) {
  const id = spec.startsWith('.') && posix.join(posix.dirname(from ?? './entry'), spec);
  return id && !id.startsWith('..') ? './' + id : null;
}
export async function bundleJs(entry, sources, { minify = true, marks = false } = {}) {
  const b = await rolldown({
    input: entry, logLevel: 'silent', transform: { define: { MARKS: String(marks) } },
    plugins: [{
      name: 'virtual-game-web',
      resolveId(s, i) { const id = i ? normId(i, s) : s; return id && id in sources ? id : null; },
      load(id) { return id in sources ? sources[id] : null; },
    }],
  });
  try {
    const { output } = await b.generate({ format: 'es', minify, comments: false, entryFileNames: '[name].mjs', chunkFileNames: '[name].mjs' });
    const chunks = output.map(c => ({ file: c.fileName, code: c.code, modules: [...c.moduleIds], isEntry: c.isEntry }));
    return { main: chunks.find(c => c.isEntry), chunks };
  } finally { await b.close(); }
}
export function stripRingFixture(source) {
  const out = source.replace('\n  #module;\n', '\n').replace(/\n  \/\*\*[^*]*\*\/\n  async encode_fixture\([^)]*\) \{[\s\S]*?\n  \}\n/, '\n');
  assert(out !== source && !out.includes('encode_fixture') && !out.includes('fixture.wasm'), 'ring.mjs encode_fixture strip missed; fix: update stripRingFixture');
  return out;
}
export function assertWorkerWasmUrl(code, check = false) {
  assert(!code.includes('encode_fixture'), 'worker bundle retains dead ring encode_fixture path; fix: strip it when folding ring.mjs');
  const urls = [...code.matchAll(/new URL\(([^,)]*fixture\.wasm[^,)]*),\s*import\.meta\.url\)/g)].map(m => m[1]);
  assert.equal(urls.length, 1, `expected one fixture.wasm URL in worker bundle, found ${urls.length}`);
  assert(check ? urls[0].includes('../fixture.wasm') : /^['"`]\.\/fixture\.wasm['"`]$/.test(urls[0]), `wrong worker fixture.wasm URL: ${urls[0]}`);
}
export function assertMinifiedJs(file, code, emitted = [file]) {
  const graph = new Set(emitted);
  for (const m of code.matchAll(/(?:\bfrom\s*|\bimport\s*\(\s*|(?:^|[;}\s])import\s*)(['"`])([^'"`]+)\1/g)) {
    const spec = m[2], target = normId('./' + file, spec)?.slice(2);
    assert(target && graph.has(target), `${file} contains an unbundled or external import (${spec}) outside [${emitted.join(', ')}]; fix: bundle delivery JavaScript through rolldown`);
  }
  const shrunk = minifySync(file, code, { module: true }).code;
  assert(code.length <= shrunk.length + 16, `${file} is not minified (${code.length} bytes vs ${shrunk.length} minified); fix: minify delivery JavaScript through rolldown`);
}
export function assertUnbundledDev(files, expected) {
  const missing = expected.filter(f => !files.includes(f));
  assert.deepEqual(missing, [], `development build must stay unbundled; missing: ${missing.join(', ')}`);
}
export function assertNoSubscriber(file, code, commands = []) {
  const bytes = Buffer.from(code);
  assert(!['tune/page.mjs', 'tuneFollowed', 'tune/stream'].some(mark => bytes.includes(Buffer.from(mark))), `${file} holds the tuning subscriber; fix: attach page.mjs only in the serving build`);
  assertNoDevelopment(file, bytes, commands);
}
/** Every entry is inspected without following links, including hidden and empty directories. */
async function outputEntries(root, at = '') {
  const found = [], info = await lstat(join(root, at));
  assert(!info.isSymbolicLink(), `${at || root} is a symbolic link; fix: remove the link from the delivery directory`);
  if (!info.isDirectory()) {
    assert(info.isFile(), `${at} is not a regular file; fix: remove it from the delivery directory`);
    return [[at, false]];
  }
  if (at) found.push([at, true]);
  for (const name of (await readdir(join(root, at))).sort()) found.push(...await outputEntries(root, join(at, name)));
  return found;
}
/** Checks the whole directory against this run's successful writes before reading any content. */
async function checkOutput(root, written, commands) {
  const entries = await outputEntries(root);
  for (const [name, directory] of entries.toSorted((a, b) => Number(a[1]) - Number(b[1]))) assert(directory ? [...written].some(file => file.startsWith(name + sep)) : written.has(name), `${name} was not written by this build; fix: remove it from the delivery directory`);
  for (const [name, directory] of entries) if (!directory) assertNoSubscriber(name, await readFile(join(root, name)), commands);
}
export function assertDeliveryPreserved(hostCode, workerCode, messages, hostExports, workerExports) {
  const exportsOf = code => new Set([...[...code.matchAll(/export\s*\{([^}]+)\}/g)].flatMap(m => m[1].split(',').map(s => s.trim().split(/\s+as\s+/).at(-1))), ...[...code.matchAll(/export\s+(?:async\s+)?(?:function|const|let|var|class)\s+(\w+)/g)].map(m => m[1])]);
  for (const [file, code] of [['host.mjs', hostCode], ['worker.mjs', workerCode]]) assertNoSubscriber(file, code);
  for (const [file, code, names] of [['host.mjs', hostCode, hostExports], ['worker.mjs', workerCode, workerExports]]) {
    const got = exportsOf(code), miss = names.filter(n => !got.has(n));
    assert.deepEqual(miss, [], `${file} lost exports after minification: ${miss.join(', ')}`);
  }
  const strip = code => { const out = code.replace(/\{start:\{[^}]+\}(?:,[a-zA-Z_$]\w*:\{[^}]*\})+\}/, '{}'); assert(out !== code, 'protocol table not found in bundle'); return out; };
  const use = (code, k) => new RegExp(`(?<!\\.)\\.${k}\\b|[{,]\\s*${k}\\s*:|(?<!\\$)\\{\\s*${k}\\s*\\}`).test(code);
  const fields = [...new Set(Object.values(messages).flatMap(m => Object.keys(m)))], names = Object.keys(messages);
  for (const [file, body, need] of [['host.mjs', strip(hostCode), names.filter(n => n !== 'reply')], ['worker.mjs', strip(workerCode), names]]) {
    const miss = [...need.filter(m => !new RegExp(`['"\`]${m}['"\`]`).test(body)), ...fields.filter(f => !use(body, f))];
    assert.deepEqual(miss, [], `${file} lost message names or fields after minification: ${miss.join(', ')}`);
  }
}
const sizes = body => ({ raw: body.length, gzip: gzipSync(body).length, brotli: brotliCompressSync(body).length });
const summed = rows => rows.reduce((sum, b) => ({ raw: sum.raw + b.raw, gzip: sum.gzip + b.gzip, brotli: sum.brotli + b.brotli }), { raw: 0, gzip: 0, brotli: 0 });
export function bridgePublication(shape) {
  const { convert: _, ...description } = publication(shape);
  return description;
}
async function hasAssetInput(dir) {
  const names = await readdir(dir).catch(error => {
    if (error.code === 'ENOENT') return [];
    throw error;
  });
  for (const name of names) {
    if (name.startsWith('.')) continue;
    const path = join(dir, name);
    if (!(await stat(path)).isDirectory() || await hasAssetInput(path)) return true;
  }
  return false;
}
export function assertContentExports(game, exports, development) {
  assert(game.assets || !exports.includes('pictures_facts'),
    `${game.name} exports pictures but its page has no assets directory; fix: set assets in page.mjs to the directory holding the asset manifest`);
  assert(game.assets || !exports.includes('content'),
    `${game.name} expects supplied content without any page assets; fix: use exact_game_web::export!(TheGame) for a page with no assets`);
  if (game.assets) {
    assert(exports.includes('content'), `${game.name} supplies asset facts but has no content export; fix: use exact_game_web::export!(TheGame, supplied)`);
    const missing = ['pictures_facts', 'shelve', 'record', 'absent', 'upload', 'arrived'].filter(name => !exports.includes(name));
    assert(!missing.length, `${game.name} lacks picture exports ${missing.join(', ')}; fix: add exact_game_web_pictures::export!(TheGame)`);
  }
  if (development && exports.includes('looks')) assert(game.looks, `${game.name} exports looks without a directory; fix: set looks in page.mjs to the directory holding the authored rows`);
  else if (development && game.looks) assert.fail(`${game.name} lacks the looks export; fix: add exact_game_web::export_looks!(Listed)`);
}
// The cache can hold records from older bakes. Only the baker knows which digests are current.
export async function currentAssets(cache) {
  const list = join(cache, 'runtime-files'), files = (await readFile(list, 'utf8')).split('\n');
  const required = ['catalogue', 'catalogue.paths', 'facts'];
  assert(required.every((name, i) => files[i] === name) && files.slice(required.length).every((name, i) =>
    name > files[required.length + i - 1] && /^(?:model-clips|records\/[0-9a-f]{16})$/.test(name)),
    `${list} is not a sorted list of runtime assets; fix: rebuild the asset cache`);
  return files;
}
export async function runtimeAssets(dist, at = 'assets') {
  const entries = await readdir(join(dist, at), { withFileTypes: true });
  return (await Promise.all(entries.map(e => { const path = at ? `${at}/${e.name}` : e.name; return e.isDirectory() ? runtimeAssets(dist, path) : path; }))).flat().sort();
}
export function sourceAttribution(entries, sources) {
  return Object.fromEntries(entries.map(({ file, modules }) => {
    const rows = modules.map(id => ({ file: id.replace(/^\.\//, ''), ...sizes(Buffer.from(sources[id])) })), rawTotal = rows.reduce((n, r) => n + r.raw, 0);
    return [file, rows.map(r => ({ ...r, share: Number((r.raw / rawTotal).toFixed(4)) }))];
  }));
}
export async function verifyByteTable(root, table) {
  const files = await Promise.all(table.files.map(async ({ file }) => ({ file, ...sizes(await readFile(resolve(root, file))) })));
  assert.deepEqual(files, table.files, 'byte table files differ from disk');
  assert.deepEqual(summed(files), table.total, 'byte table total differs from the files on disk');
  if (table.assets) {
    const page = new Set(files.map(row => row.file));
    const names = (await runtimeAssets(root)).filter(name => !page.has(name));
    const assets = await Promise.all(names.map(async file => ({ file, raw: (await stat(join(root, file))).size })));
    assert.deepEqual(assets, table.assets.files, 'asset byte rows differ from the files on disk');
    assert.equal(assets.reduce((sum, row) => sum + row.raw, 0), table.assets.raw, 'asset byte total differs from disk');
  }
}
function functionsOf(counted) {
  const names = demangle(counted.functions.map(f => f.name)), kinds = {};
  counted.functions.forEach((f, i) => { const k = functionKind(names[i]); kinds[k] ??= { bytes: 0, functions: 0 }; kinds[k].bytes += f.bytes; kinds[k].functions++; });
  return { names, kinds };
}
export function assertStoreLinks(game, exports, names) {
  assert.equal(exports.includes('resume_live'), !!game.store, `resume_live export ${game.store ? 'missing from a store page' : 'linked by a page with no store'}`);
  if (!game.store) assert(!names.some(name => /^<?exact_game_web_store::/.test(name)), 'a page with no store links its module; fix: invoke its export only for a store page');
}
export function assertNoPublicationCode(names) {
  assert(!names.some(name => /exact_game_core::publish::|exact_game_web::bridge::/.test(name)), 'unused publication code in wasm; fix: link publications only from their exports');
}
export function assertBridgeExports(exports) {
  assert(!exports.includes('bridge_new') || exports.includes('bridge_history'), 'the page exports bridge_new without bridge_history; fix: add bridge_history(s, reader) -> u64 = reader.history(s) to the custom calls! list, or use exact_game_web::export_bridge!()');
}
export function assertNoDevelopmentLooks(bytes) {
  const exports = WebAssembly.Module.exports(new WebAssembly.Module(bytes)).map(e => e.name), { names } = functionsOf(inspectWasm(bytes));
  assert(!exports.includes('looks') && !names.some(n => /::look_rows::|lend_look_rows|install_look_(rows|part)/.test(n)), 'delivery holds development look installation; fix: bake constants and compile out the install path');
}
export function assertCompilerLinks(bytes, { game, kind, sidecar = {}, heard = false, mixer = false }) {
  const accounting = inspectWasm(bytes), { names, kinds } = functionsOf(accounting), links = ledger(bytes, accounting, names);
  assertNoOrderedMap(links.functions);
  assertKindCeilings(kinds, mixer ? {} : game.allowances?.[kind]);
  assertNothingDescriptive(names, bytes);
  assertNoDevelopmentLooks(bytes);
  if (!game.devices || mixer) assertNoDeviceRules(game.name, names);
  if (mixer) return;
  assertDeviceExports(game, WebAssembly.Module.exports(new WebAssembly.Module(bytes)).map(e => e.name));
  assertOneCallDriver(names, game.name === 'starter-2d');
  if (!WebAssembly.Module.exports(new WebAssembly.Module(bytes)).some(e => e.name === 'bridge_new')) assertNoPublicationCode(names);
  if (!Object.values(sidecar).some(name => name.startsWith(POST_LISTS))) assertNoPost(names, bytes);
  if (!heard && !WebAssembly.Module.exports(new WebAssembly.Module(bytes)).some(e => e.name === 'messages_attach')) assertNoDeliveryQueue(game.name, names);
  assertTierLinks(game, links.rows);
}
const commandsFrom = cwd => async (args, env, includeReport = false) => {
  assert(['cargo', 'rustc'].includes(args[0]), 'plain exports: no binding generator');
  const child = Bun.spawn(args, { cwd, stdout: 'pipe', stderr: 'inherit', env: { ...env, CARGO_BUILD_JOBS: env.CARGO_BUILD_JOBS ?? '4' } });
  const text = (await new Response(child.stdout).text()).trim();
  assert.equal(await child.exited, 0, includeReport ? [args.join(' '), text].join('\n') : args.join(' '));
  return text;
};
export function servedFile(root, pathname, path = { resolve, relative, isAbsolute, sep }) {
  const file = path.resolve(root, '.' + (pathname === '/' ? '/index.html' : pathname));
  const within = path.relative(root, file);
  return within && within !== '..' && !within.startsWith(`..${path.sep}`) && !path.isAbsolute(within) ? file : null;
}
export function assertFreeSpace(bytes) {
  if (bytes >= 15 * 1024 ** 3) return;
  throw Object.assign(Error(`disk capacity is under 15 GiB; fix: remove this lane’s target directories and stop`), { name: 'DiskCapacityError' });
}
/** Reads available filesystem bytes without a platform shell command and names an unavailable reading as disk capacity. */
export async function freeSpace(path = homedir(), read = statfs) {
  try { const value = await read(path); return Number(value.bavail) * Number(value.bsize); }
  catch (cause) { throw Object.assign(Error(`disk capacity could not be read for ${path}; fix: make the filesystem capacity available and repeat the build`, { cause }), { name: 'DiskCapacityError' }); }
}
/** Serves a build; `seen` is told each path asked for. */
export function serve(port, root, seen = () => {}) {
  return Bun.serve({ port, hostname: '127.0.0.1', async fetch(request) {
    const pathname = decodeURIComponent(new URL(request.url).pathname), answered = await seen(pathname);
    if (answered) return answered;
    const file = servedFile(root, pathname);
    if (!file) return new Response('Forbidden', { status: 403 });
    const body = Bun.file(file); if (!await body.exists()) return new Response('Not found', { status: 404 });
    return new Response(body, { headers: { 'Content-Type': ({ '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.html': 'text/html' })[extname(file)] ?? 'application/octet-stream' } });
  } });
}
/** Refuses protected output directories; all paths must already be canonical, and any .git entry counts. */
export function assertOutputDirectory(dist, tree, home, hasGit) {
  const within = relative(dist, tree);
  const containsTree = !within || (within !== '..' && !within.startsWith(`..${sep}`) && !isAbsolute(within));
  assert(!containsTree && dist !== home && dirname(dist) !== dist && !hasGit, `protected delivery directory ${dist}; fix: choose a dedicated page output directory outside these protected locations`);
}

export async function build(argv = process.argv) {
  const game = await selectGame(argv), place = placeOf(game, RECORD);
  return withPageContent(game, place, () => buildPage(argv, game, place));
}

async function buildPage(argv, game, place) {
  let dist = resolve(process.env.GAME_WEB_DIST ?? game.dist);
  const written = new Set();
  const output = path => {
    const name = relative(dist, resolve(path));
    return name && name !== '..' && !name.startsWith(`..${sep}`) && !isAbsolute(name) ? name : null;
  };
  const writeFile = async (path, bytes) => { await writeDisk(path, bytes); const name = output(path); if (name) written.add(name); };
  const copyFile = async (from, to) => { await mkdir(dirname(to), { recursive: true }); await copyDisk(from, to); const name = output(to); if (name) written.add(name); };
  const development = argv.includes('--development'), seeded = argv.includes('--seed');
  const seed = seeded ? argv[argv.indexOf('--seed') + 1] : '';
  if (seeded) {
    const { pageSeeds, pageSeed } = await import('./tests/inject.mjs');
    assertSeed(seed, [...(await import('./tests/browser.mjs')).seeds, ...pageSeeds, ...(game.check?.seeds ?? [])]);
    game = pageSeed(game, seed);
  }
  assertFreeSpace(await freeSpace());
  let rustLines = 0, shippedJsLines = 0, buildJsLines = 0;
  for await (const file of new Bun.Glob('**/*.{rs,mjs}').scan('game/web')) {
    if (/(^|\/)(dist(?:-kept)?|target|tests)\/|^check.mjs$|(^|\/)page\.mjs$/.test(file)) continue;
    const lines = (await readFile(`game/web/${file}`, 'utf8')).trimEnd().split('\n').length;
    if (file.endsWith('.rs')) rustLines += lines;
    else if (file === 'build-ledger.mjs') assert(lines <= 90, 'ledger source ceiling: 90 lines');
    else if (file === 'pages.mjs') assert(lines <= 118 + 4 + 1, `page description reader ceiling with the Bun pin and the refusal of two pages of one name, and 4 lines for a page played by its bindings: ${lines}/${118 + 4 + 1} lines`);
    else if (file === 'plain.mjs') { assert(lines <= 50, `plain conversion ceiling: ${lines}/50`); shippedJsLines += lines; }
    else if (file === 'head.mjs') assert(lines <= 100, `the head's reader ceiling: ${lines}/${100} lines`);
    else if (file === 'bun-pin.mjs' || file === 'bundler-pin.mjs') assert(lines <= 15, `a pin guard's ceiling: ${file} ${lines}/15 lines`);
    else if (file === 'development-scan.mjs') assert(lines <= 21, `artifact scan source ceiling: ${lines}/21`);
    else if (file === 'build.mjs') buildJsLines += lines;
    else shippedJsLines += lines;
  }
  const count = async file => (await readFile(`game/web/${file}`, 'utf8')).trimEnd().split('\n').length;
  // The host's suspension union, its gesture gate's retries and sound's closing of a context whose worklet fails add 2 host lines and 6 shipped lines; this explanation is 1 build line.
  // A page played by its game's own bindings adds 5 host and worker lines: the seams its device events and rebinding fill.
  // Eager worker wasm compilation, fallback adapter reuse, non-blocking steady-state frame drain, vsync timestamp pacing, and pagehide worker termination add 1 host line and 16 worker lines.
  // Cross-thread event.timeStamp capture, clock-origin rebasing, and exact_game_host::place live-input clamping (LLP 1221.000 D3.2) add 1 host line and 1 worker line.
  // WebGPU feature negotiation and WASM capability threading (LLP 1232.001 D3) add 2 worker lines; opt-in GAMEPAD polling hook (LLP 1226.002 D4) adds 1 host line.
  // Opt-in OS_TEXT OffscreenCanvas 2D bridge & reply forwarding (0 B when OS_TEXT=false) add 3 worker lines.
  // Page render scale controls (`maxPixelRatio`, `renderScale`, live `renderScale(...)`) add 19 host lines.
  assert(await count('embed.mjs') <= 150 && await count('host.mjs') + await count('worker.mjs') <= 488 + 2 + 5 + 17 + 2 + 2 + 1 + 2 + 3 + 19, 'embedding source ceiling');
  const publicationRust = await Promise.all(['core/src/publish.rs', 'session/src/publications.rs', 'web/src/bridge.rs'].map(async path => (await readFile(`game/${path}`, 'utf8')).split(/\n#\[cfg\((?:test|all\(test, debug_assertions\))\)\]\nmod /)[0].split('\n').length));
  assert(publicationRust.reduce((a, b) => a + b, 0) <= 711, 'publication production Rust ceiling: 590 + 90 lines, and 31 for names in a sorted list so a page links no hash table');
  const jsLines = shippedJsLines + buildJsLines;
  // The optional host bridge adds Rust 120, 86 script lines (typed input, callbacks, withdrawals, acknowledged packets, bounded sends, holds reconciled) and this file 11; a page's record kept with its save, 1; a tier allowance, 1; the bake's refusal naming what makes a page's assets, 1; the page host's lifecycle rules (close, stop, loss, suspension and refusals), 6 script lines; one refused save kept for reset, 1 script line; every byte row's numeric tier allowance and the Bun pin, 8 build lines; a refused save kept in the store's own place, never over an earlier one, and held in place when it cannot be, 28 script lines; attended wall time and captured save metadata, 27 script lines; a wake retained through recovery, 14 script lines; one usable turn admits every owed absence, 9 script lines; the away topic shape checked before delivery, 1 build line; the Bun pin's guard in a module of its own, which every door imports, and a tier's limit with the record's slack, -1 build line; the named module kept beside the build for the delivery-symbol check, 1 build line.
  // Directory-bound claims add 10 build lines: 7 for the pure protected-path rule, 2 for canonical paths and .git inspection, 1 for this explanation.
  // Atomic first publication adds 4 build lines: 1 for a lone regular temporary file, 2 for rename and write tracking, 1 for this explanation.
  // Development command admission and erased-declaration scans add 16 build lines.
  // The shared artifact scanner adds 3 build lines and has its own 20-line ceiling.
  // The maker runs with this Bun when the baker would find no inputs. The asset walk and the baker’s refusal report add 14 build lines.
  // The store's refusals of a hold through a fallback add 3 build lines: a marker for each piece of each of its rows, its note, and this explanation.
  // A game's own directory as the place a build reads and writes (LLP 1183.009 O4) adds 2 build lines: its import and this explanation; the place is game/dev/place.mjs. The proof's hooks, which `export!` expands in the proof's build alone (O1), add 29 Rust lines, 14 of them past the ceiling: a macro for each build with its statement, the scenario crate's name there, and the call, each after everything a delivery links so that no line a delivery names moves. The refusal of the proof's exports where a module's exports are first read adds 1 build line.
  // A page played by its game's own bindings adds Rust 118 (the shell's device half), 49 shipped script lines (its seams and their module) and 3 build lines (its exports' check and this explanation).
  // Its controls' actions held by the device rules and its rebinding's refusals with their fix add Rust 13; its pointer's buttons read from each event, one pointer admitted at a time, key ups owed and kept for a page's controls, and its key target kept from the worker add 24 shipped script lines; this explanation is 1 build line.
  // A page with no device rules gives up each device seam's whole line, so its scripts are byte for byte what they were without the seams: 2 shipped script lines; this explanation is 1 build line.
  // Pointer capture, relative travel, wheel steps and device resume records add 76 Rust lines and 68 seam lines, including release of a grant delivered after close.
  // Scaled page rebindings and wheel-specific exports add 20 Rust lines. Capture cleanup and notifications add 20 seam lines, and export selection adds 2 build lines.
  // Reapplying physical controls in the worker and following a released mouse outside the canvas use 30 seam lines.
  // A page whose game links no `Heard::set` (the one function that makes a sound heard through a filter or by a distance model, registered or decoded) loads `mixer_plain`, which links no filter and no distance model: 2 build lines, the choice and the check of what it links, and this explanation.
  // Eager worker wasm compilation, fallback adapter reuse, non-blocking steady-state frame drain, vsync timestamp pacing, and pagehide worker termination add 17 shipped lines and 2 build comment lines.
  // Cross-thread event.timeStamp capture, clock-origin rebasing, and exact_game_host::place live-input clamping (LLP 1221.000 D3.2) add 122 Rust lines over the spare ceiling, 3 shipped JS lines, and 2 build comment lines.
  // One contact at a time on a keys page and capture asked only by a mouse's click add 2 host lines (above), 6 shipped JS lines and this build line.
  // Opt-in GAMEPAD polling (LLP 1226.002 D4) and dev-only save-first reload bridge (LLP 1229; 0 B in deliveries) add 272 Rust lines, 72 shipped JS lines, and 2 build lines.
  // WebGPU feature negotiation, WASM capability threading, and opt-in EXACT_GPU_TIMESTAMPS deletion gate (LLP 1232.001 D3, D4) add 9 Rust lines, 2 shipped JS lines, and 39 build lines.
  // Opt-in EXACT_GPU_COMPUTE detection and feature-absent equality gate (LLP 1232.002 D5; 0 B on non-compute deliveries) add 28 build lines.
  // Development timestamp opt-out (`game.timestamps === false` / `--no-timestamps`) propagates EXACT_GPU_TIMESTAMPS into dev ring.mjs (7 build lines).
  // Opt-in OS_TEXT OffscreenCanvas 2D bridge, compute staged/custom-hook exports, and deletion-equivalence gate (0 B when unused) add 31 Rust lines, 256 shipped JS lines, and 7 build lines.
  // Page render scale controls (`maxPixelRatio`, `renderScale`, live `renderScale(...)`) add 19 shipped JS lines and 2 build comment lines.
  // Re-queuing a session's unprocessed events before a recoverable refusal (#355) adds 10 Rust lines and 1 build comment line.
  // Sharing one checked description between page assets and looks, with separate Cargo manifests for standalone games, adds 3 build lines.
  // Publishing the current bake and reporting its bytes separately from the page adds 14 build lines.
  // The content lock covers the build through publication, including the checker output and constants, in 5 build lines.
  // Verifying the bake list and asset bytes against the files on disk adds 10 build lines.
  // Checking the content exports that page startup calls adds 10 build lines.
  // Running native and Wasm Cargo in the directory checked for standalone configuration adds 3 build lines.
  // Refusing a pictured page without its asset directory adds 3 build lines.
  // Checking for the directory a development look export requires adds 2 build lines.
  // Checking the startup protocol of both the page and its alternate Wasm module adds 5 build lines.
  const ceilings = [946 + 685 + 120 + 120 + 14 + 118 + 13 + 76 + 20 + 122 + 272 + 9 + 31 + 10, 402 + 175 + 45 + 236 + 21 + 35 + 3 + 86 + 215 + 1 + 6 + 1 + 28 + 27 + 14 + 9 + 7 + 3 + 6 + 2 + 49 + 24 + 2 + 68 + 20 + 30 + 17 + 3 + 6 + 72 + 2 + 256 + 19, 511 + 9 + 5 + 4 + 5 + 6 + 45 + 1 + 1 + 8 - 1 + 1 + 6 + 6 + 2 + 6 + 40 + 1 + 10 + 4 + 16 + 3 + 1 + 6 + 14 + 3 + 2 + 1 + 3 + 1 + 1 + 1 + 3 + 1 + 3 + 2 + 2 + 1 + 2 + 39 + 28 + 7 + 7 + 2 + 1 + 3 + 14 + 5 + 10 + 10 + 3 + 3 + 2 + 5];
  assert(rustLines <= ceilings[0] && shippedJsLines <= ceilings[1] && buildJsLines <= ceilings[2], `source ceiling: Rust ${rustLines}/${ceilings[0]}, shipped JS ${shippedJsLines}/${ceilings[1]}, build.mjs ${buildJsLines}/${ceilings[2]}`);
  assertToolchainsAgree(await readFile('loop/tables/units/engine-game-miri.toml', 'utf8'), await readFile('tools/browser/cargo-check.mjs', 'utf8'));
  const markers = [...deliveryRefusalMarkers, ...storeRefusalMarkers(await readFile('game/store/src/refusal.rs', 'utf8')), ...(game.refusals?.marker ? [[`${game.name} refusal`, game.refusals.marker]] : [])];
  const toolchain = development ? { name: 'stable', nightly: false, kind: null } : selectToolchain(argv, process.env);
  if (!development) await resolveOptimizer(); // Before anything is compiled: a delivery with no pinned optimizer is refused here.
  if (game.own) game = { ...game, dir: dirname(place.manifest) };
  const cwd = game.own ? game.dir : undefined, run = commandsFrom(cwd);
  const { native, wasm: base } = toolchainEnv(toolchain, cargoEnv(game));
  const stable = await run(['rustc', '--version'], native);
  assert(!stable.includes('nightly'), `native commands run on ${stable}; fix: pin a stable compiler in rust-toolchain.toml`);
  const probe = Bun.spawnSync(['rustc', '--version'], { cwd, env: base, stderr: 'pipe' });
  assert(probe.exitCode === 0, `toolchain ${toolchain.name} is not installed; fix: rustup toolchain install ${toolchain.name} --profile minimal --component rust-src --component llvm-tools`);
  toolchain.version = probe.stdout.toString().trim();
  await mkdir(dist, { recursive: true });
  dist = await realpath(dist);
  const git = await lstat(join(dist, '.git')).catch(error => { if (error.code !== 'ENOENT') throw error; });
  const tree = await realpath('.'); assertOutputDirectory(dist, tree, await realpath(homedir()), !!git);
  const claim = join(dist, 'bytes.json'), entries = (await readdir(dist)).sort();
  const info = await lstat(claim).catch(error => { if (error.code !== 'ENOENT') throw error; });
  const mark = info?.isFile() && await readFile(claim, 'utf8').then(JSON.parse).catch(error => { if (!(error instanceof SyntaxError)) throw error; });
  const compressor = `Bun ${Bun.version} gzipSync and brotliCompressSync defaults`;
  const pending = entries.length === 1 && entries[0] === 'bytes.json.next' && (await lstat(claim + '.next')).isFile();
  assert(!entries.length || pending || ((mark?.directory === Bun.hash(dist).toString(16) || (mark && !('directory' in mark) && dist.startsWith(tree + sep))) && Array.isArray(mark?.files) && /^Bun [\d.]+ gzipSync and brotliCompressSync defaults$/.test(mark?.compressor)), `unclaimed delivery directory ${dist} contains ${entries.slice(0, 20).map(name => JSON.stringify(name)).join(', ')}${entries.length > 20 ? ` and ${entries.length - 20} more` : ''}; fix: choose an empty GAME_WEB_DIST or move these entries out`);
  for (const name of entries.filter(name => name !== 'bytes.json')) await rm(join(dist, name), { recursive: true, force: true });
  await rm(claim, { force: true });
  await writeDisk(claim + '.next', JSON.stringify({ directory: Bun.hash(dist).toString(16), files: [], compressor }) + '\n');
  await rename(claim + '.next', claim);
  written.add('bytes.json');
  const sysroot = await run(['rustc', '--print', 'sysroot'], base);
  if (toolchain.nightly) for (const [path, component] of [['lib/rustlib/src/rust/library/Cargo.lock', 'rust-src'], ...(process.platform === 'darwin' ? [[`lib/rustlib/${process.arch === 'arm64' ? 'aarch64' : 'x86_64'}-apple-darwin/lib/libLLVM.dylib`, 'llvm-tools']] : [])]) {
    assert(await Bun.file(`${sysroot}/${path}`).exists(), `${toolchain.name} lacks ${component}; fix: rustup component add ${component} --toolchain ${toolchain.name}`);
  }
  const target = place.target(toolchain.nightly ? `game/target/web-${toolchain.name}` : 'game/web/target', toolchain.nightly && toolchain.name);
  const flags = [...sourcePathFlags(sysroot), ...place.remap, ...(toolchain.nightly ? NIGHTLY_RUSTC : [])];
  const env = { ...base, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f'), CARGO_TARGET_DIR: resolve(target), CARGO_PROFILE_RELEASE_STRIP: 'debuginfo', CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z' };
  const { soundCfg } = await import('./tests/heard.mjs');
  const cfg = { 'one-session': 'web_seed_sessions', 'raise-unwritten': 'exact_render_seed_unwritten', 'cap-unwritten': 'exact_cap_seed_unwritten', 'hook-drops-payload': 'web_seed_drop_payload', 'delivery-linked': 'web_seed_linked', 'proof-exported': 'exact_architecture', 'post-picture': 'exact_post_seed', 'bloom-linked': 'exact_post_seed_bloom', 'digest-unchecked': 'web_seed_digest_unchecked', 'rebuild-gate-open': 'web_seed_rebuild_gate_open', 'unlit-post': 'plant_life_seed_unlit', 'crop-late': 'plant_life_seed_crop_late', 'glow-dropped': 'greybox_seed_glow_dropped' }[seed] ?? (soundCfg[seed] && `exact_sound_seed="${soundCfg[seed]}"`);
  if (cfg) env.CARGO_ENCODED_RUSTFLAGS += `\x1f--cfg=${cfg}`;
  const schemaEnv = cfg ? { ...native, CARGO_ENCODED_RUSTFLAGS: `--cfg=${cfg}`, CARGO_TARGET_DIR: resolve(place.scratch, 'web-seeded-native') } : native;
  const speed = (process.env.EXACT_GAME_WEB_SPEED ?? '').split(',').filter(Boolean).map(p => p.split(':'));
  assert(speed.every(([p, level = '3']) => ['render-core', 'store', 'core'].includes(p) && ['1', '2', '3', 's', 'z'].includes(level)), 'unknown speed package or level');
  const optimizations = development ? [] : speed.flatMap(([p, level = '3']) => ['--config', `profile.release.package.exact-game-${p}.opt-level=${isNaN(Number(level)) ? JSON.stringify(level) : level}`]);
  const wasmBuild = (example, pkg = game.package) => pageWasm(['build', '--manifest-path', place.manifest, '-p', pkg, ...(example ? ['--example', example] : ['--lib']), ...optimizations, '--target', 'wasm32-unknown-unknown', ...(development ? [] : ['--release']), '--locked', ...(toolchain.nightly ? NIGHTLY_CARGO : [])], pkg, example, env, !development, cwd);
  const assetFiles = [];
  const description = (game.looks || game.assets) && resolve(place.scratch, `${game.wasm}${development ? '.development' : ''}.look-description`);
  if (description) {
    const from = game.assets && join(game.dir, game.assets), cache = resolve(target, 'asset-cache', game.wasm);
    const fix = from && game.made && `the page's assets are not all there; fix: run \`${game.made}\` in ${game.dir}`;
    if (fix && !await hasAssetInput(from)) {
      const env = { ...native, PATH: [dirname(process.execPath), native.PATH].filter(Boolean).join(delimiter) };
      const maker = Bun.spawn([process.execPath, 'exec', game.made], { cwd: game.dir, stdout: 'inherit', stderr: 'inherit', env });
      assert.equal(await maker.exited, 0, fix);
    }
    const cargo = ['cargo', 'run', ...(development ? [] : ['--release']), '--locked', '--quiet', '--manifest-path'];
    const lookPkg = game.lookPackage ?? game.package;
    await run([...cargo, place.manifest, '-p', lookPkg, '--example', 'description', '--', description], native);
    const check = [...cargo, place.checker, '-p', 'exact-game-scene-text', '--bin', 'scene-check', '--', description, join(game.dir, game.looks ?? game.assets)];
    const constants = resolve(place.scratch, `${game.wasm}${development ? '.development' : ''}.look-constants.rs`);
    if (game.looks) check.push('--look-package', lookPkg, '--look-rust', constants, ...(development ? ['--looks', join(dist, 'looks')] : []));
    check.push(...(from ? ['--assets', from, cache] : ['--no-assets']));
    await run(check, native, true).catch(e => { throw fix ? new Error(`${e.message}: ${fix}`) : e; });
    if (game.looks) {
      const key = lookPkg.replaceAll('-', '_').toUpperCase(), bytes = await readFile(description);
      env[`EXACT_LOOK_ROWS_${key}`] = constants;
      env[`EXACT_LOOK_DESCRIPTION_${key}`] = bytes.readBigUInt64LE(bytes.length - 8).toString();
      if (development) written.add('looks');
    }
    if (from) for (const name of await currentAssets(cache)) {
      const file = `assets/${name}`;
      await copyFile(join(cache, name), join(dist, file));
      assetFiles.push({ file, raw: (await stat(join(dist, file))).size });
    }
  }
  const sourcePath = await ownCopy(await wasmBuild(game.entry));
  const profile = development ? 'debug' : 'release';
  const compiler = await readFile(sourcePath), compilerModule = await WebAssembly.compile(compiler);
  const schema = seedHeld(await run(['cargo', 'run', '--locked', '--manifest-path', place.manifest, '-p', game.package, '--example', 'schema', '--quiet'], schemaEnv), game);
  const commandLine = schema.match(/^export const developmentCommands = (.+);$/m);
  assert(commandLine, 'the schema must print `export const developmentCommands = [...];` (use exact_game_web::schema::print)');
  const commandMarkers = JSON.parse(commandLine[1]);
  const [shapes, namesLine] = schema.replace(commandLine[0] + '\n', '').split('\nexport const names = ');
  const schemaBuild = `${dist}/.bridge-schema.mjs`;
  if (game.embed || game.away) await writeFile(schemaBuild, shapes);
  const schemaValues = (game.embed || game.away) && await import(schemaBuild);
  if (game.embed || game.away) { await rm(schemaBuild); written.delete(output(schemaBuild)); }
  if (game.away) assert(schemaValues.messagesIn?.[game.away.topic] === 'U64', 'away topic must take U64 milliseconds; fix: export its message shape');
  const sidecar = JSON.parse(namesLine.replace(/;$/, ''));
  await writeFile(`${dist}/names.json`, JSON.stringify(sidecar));
  const exports = WebAssembly.Module.exports(compilerModule).map(e => e.name);
  game.pointerLock = exports.includes('devices_lock');
  game.wheel = exports.includes('devices_wheel');
  assertBridgeExports(exports);
  assertContentExports(game, exports, development);
  if (!development) assertNoCheckOnly(exports, ''); // Where the exports are first read: a proof's build taken for a delivery is named as one, before any other scan refuses what else it holds.
  assertStoreLinks(game, exports, functionsOf(inspectWasm(compiler)).names);
  const heard = assertHeard(game.name, sidecar, exports), bridge = exports.includes('bridge_new');
  if (development) {
    const { names } = functionsOf(inspectWasm(compiler));
    assertOneCallDriver(names, game.name === 'starter-2d');
    if (!heard && !exports.includes('messages_attach')) assertNoDeliveryQueue(game.name, names);
  }
  const named = await optimizeWasm(sourcePath, development, { check: bytes => assertCompilerLinks(bytes, { game, kind: toolchain.kind, sidecar, heard }) });
  if (development) await rm(`${target}/${game.name}-${toolchain.name}-release.named.wasm`, { force: true }); else await writeFile(`${target}/${game.name}-${toolchain.name}-release.named.wasm`, named);
  const stripped = stripNames(named), module = await WebAssembly.compile(stripped);
  const seedName = argv.includes('--seed-name') ? argv[argv.indexOf('--seed-name') + 1] : '';
  if (argv.includes('--seed-name')) assert(seedName, '--seed-name requires a sidecar name');
  const wasm = seedName ? Buffer.concat([stripped, Buffer.from(seedName)]) : stripped;
  if (!development) assertNoRefusalSentences(wasm, markers);
  await writeFile(`${dist}/fixture.wasm`, wasm);
  const wasmImports = WebAssembly.Module.imports(module);
  if (game.osText) assert(wasmImports.every(i => i.module === 'exact_os_text' && ['shape_line', 'rasterize_glyph'].includes(i.name) && i.kind === 'function'), `osText wasm imports only exact_os_text::{shape_line, rasterize_glyph}, got ${JSON.stringify(wasmImports)}`);
  else assert.deepEqual(wasmImports, [], 'wasm has no imports');
  if (!development) assertNoNames(wasm, sidecar, game.namesHeld?.[toolchain.kind] ?? []);
  const messages = protocolOf(JSON.parse(await readFile('game/web/messages.json', 'utf8')), [...(heard ? ['sound'] : []), ...(bridge ? ['bridge'] : []), ...(game.away ? ['away'] : []), ...(game.devices ? ['devices'] : []), ...(game.pointerLock ? ['pointerLock'] : []), ...(development && game.looks ? ['looks'] : []), ...(development ? ['development'] : [])]);
  const protocol = rows => `// Generated from messages.json.\nexport const messages = ${JSON.stringify(rows)};\n`;
  const tables = await Promise.all(refusalSources(game).map(async ([path, n]) => refusalTable(await readFile(path, 'utf8'), n)));
  const refusals = Object.assign({}, ...tables);
  assert.equal(Object.keys(refusals).length, tables.reduce((n, t) => n + Object.keys(t).length, 0), 'refusal codes are unique across crates');
  if (heard) refusals.names = JSON.parse(await run(['cargo', 'run', '--locked', '--manifest-path', place.manifest, '-p', game.package, '--example', 'sounds', '--quiet'], schemaEnv));
  await writeFile(`${dist}/refusals.json`, JSON.stringify(refusals));
  const baseSources = {
    './schema.mjs': shapes + (game.embed && !bridge ? '\nexport const publications = {};\n' : '\n'), './protocol.mjs': protocol(messages),
    './host.mjs': await readFile('game/web/host.mjs', 'utf8'), './worker.mjs': await readFile('game/web/worker.mjs', 'utf8'),
    './refusal.mjs': await readFile('game/web/refusal.mjs', 'utf8'), './wire.mjs': await readFile('game/web/wire.mjs', 'utf8'),
    './record.mjs': await readFile('game/web/record.mjs', 'utf8'),
    './ring/ring.mjs': await readFile('gpu/ring/ring.mjs', 'utf8'), './ring/command-reader.mjs': await readFile('gpu/ring/command-reader.mjs', 'utf8'),
    './ring/reply-schema.mjs': await readFile('gpu/ring/reply-schema.mjs', 'utf8'), './ring/shared/replies.mjs': await readFile('gpu/web/shared/replies.mjs', 'utf8'),
  };
  const omitted = Object.entries(schemaValues?.publications ?? {}).filter(([, shape]) => publication(shape).plain === null).map(([name]) => name);
  baseSources['./worker.mjs'] = baseSources['./worker.mjs'].replace('OMITTED_PUBLICATIONS', JSON.stringify(omitted));
  if (game.embed) baseSources['./plain.mjs'] = await readFile('game/web/plain.mjs', 'utf8');
  if (game.embed) baseSources['./embed.mjs'] = (await readFile('game/web/embed.mjs', 'utf8')).replace('EMBED_COMMAND', JSON.stringify(game.embed.command));
  if (game.store) baseSources['./store.mjs'] = await readFile('game/web/store.mjs', 'utf8');
  // These entry points are kept out of line so the compiler's links name frames that can carry mips.
  const wasmNames = functionsOf(inspectWasm(compiler)).names;
  const mips = development || frameMipCommands(wasmNames);
  const compute = development || !!game.compute || frameComputeCommands(wasmNames);
  const timestamps = resolveTimestamps(game, development, argv);
  baseSources['./ring/command-reader.mjs'] = baseSources['./ring/command-reader.mjs'].replaceAll('EXACT_GPU_MIPS', String(mips)).replaceAll('EXACT_GPU_COMPUTE', String(compute));
  const { soundSeed } = await import('./tests/inject.mjs'), soundFiles = ['sound.mjs', 'sound-worker.mjs', 'worklet.mjs'], gated = heard || seed === 'sound-eager';
  if (gated) for (const name of soundFiles) baseSources[`./${name}`] = soundSeed(name, await readFile(`game/web/${name}`, 'utf8'), seed);
  const html = startEarly(await readFile(game.html ? join(game.dir, game.html) : 'game/web/index.html', 'utf8'));
  const checkModule = game.check?.module && `./${basename(game.check.module)}`;
  if (checkModule) baseSources[checkModule] = await readFile(join(game.dir, game.check.module), 'utf8');
  baseSources['./host.mjs'] = baseSources['./host.mjs'].replace('/* BRIDGE_IMPORTS */', bridge ? "import { encode, decode, encodedSize } from './wire.mjs'; import { publications, messagesIn, messagesOut, bridgeWire, actions } from './schema.mjs';" : '');
  if (bridge) {
    baseSources['./worker-wire.mjs'] = wireMode(baseSources['./wire.mjs'], false);
    baseSources['./bridge-read.mjs'] = wireMode(baseSources['./wire.mjs'], true);
    baseSources['./worker.mjs'] = baseSources['./worker.mjs'].replace("from './wire.mjs'", "from './worker-wire.mjs'");
  }
  baseSources['./worker.mjs'] = baseSources['./worker.mjs'].replace('/* BRIDGE_IMPORTS */', bridge ? "import { decode } from './bridge-read.mjs'; import { messagesIn } from './schema.mjs';" : '');
  if (development) {
    baseSources['./host.mjs'] = baseSources['./host.mjs'].replace('    firstFrame:', "    development: (topic, bytes) => request('development', { topic, bytes: [...bytes] }),\n    firstFrame:");
    baseSources['./worker.mjs'] = baseSources['./worker.mjs'].replace("  if (LOOKS && data.type === 'looks')", `  if (data.type === 'development') {
    if (data.bytes.length > 65536) throw Error('command exceeds 64 KiB; fix: reduce its payload');
    const at = wasm.next_tick(pointer);
    put(encode({ at, player: 0, kind: { name: 'Message', 0: { topic: data.topic, payload: data.bytes } } }, input));
    invoke('input'); schedule(); return { ok: true, tick: String(at) };
  }
  if (LOOKS && data.type === 'looks')`);
  }
  for (const id of ['./host.mjs', './worker.mjs', './wire.mjs']) baseSources[id] = baseSources[id].replace('function encode(value, shape, bytes)', bridge ? 'function encode(value, shape, bytes)' : 'function encode(value, shape)');
  // A game with pictures from files fetches its asset glue beside its page; another bundles none of it.
  baseSources['./wire.mjs'] = `const BRIDGE = ${bridge};\n${baseSources['./wire.mjs']}`;
  const bare = gateSeams(baseSources, { ...game, looks: development && game.looks }, gated, !!game.assets, bridge);
  if (game.assets) baseSources['./assets.mjs'] = await readFile('game/web/assets.mjs', 'utf8');
  if (game.osText) baseSources['./os-text.mjs'] = await readFile('game/web/os-text.mjs', 'utf8');
  if (seed) { const { ringSeed } = await import('./tests/inject.mjs'); baseSources['./ring/ring.mjs'] = ringSeed(baseSources['./ring/ring.mjs'], seed); }
  const files = ['fixture.wasm', 'index.html', ...(development && game.looks ? ['looks'] : [])];
  for (const name of game.files ?? []) {
    assert(typeof name === 'string' && output(join(dist, name)) === name, `${name} is not a relative asset path; fix: list a file inside the page directory`);
    assert(!files.includes(name) && !written.has(name), `${name} replaces a build output; fix: choose another asset path`);
    await copyFile(join(game.dir, name), join(dist, name)); files.push(name);
  }
  if (game.embed) { await writeFile(`${dist}/embed.html`, await readFile(join(game.dir, game.embed.html), 'utf8')); files.push('embed.html'); }
  let prodSources = baseSources, prodHtml = html, sourceModules;
  if (development) {
    if (seed.startsWith('publish-') || seed.startsWith('embed-') || seed.startsWith('away-') || seed.startsWith('page-')) (await import('./tests/inject.mjs')).deliverySeed(baseSources, seed);
    baseSources['./ring/ring.mjs'] = baseSources['./ring/ring.mjs'].replaceAll('EXACT_GPU_TIMESTAMPS', String(timestamps));
    await mkdir(`${dist}/ring/shared`, { recursive: true });
    await writeFile(`${dist}/index.html`, html);
    for (const [id, code] of Object.entries(baseSources)) { const rel = id.slice(2); await writeFile(`${dist}/${rel}`, marked(code)); files.push(rel); }
    assertUnbundledDev(files, ['schema.mjs', 'protocol.mjs', 'host.mjs', 'worker.mjs', 'refusal.mjs', 'wire.mjs', 'record.mjs', 'ring/ring.mjs', 'ring/command-reader.mjs', 'ring/reply-schema.mjs', 'ring/shared/replies.mjs', ...(bridge ? ['worker-wire.mjs', 'bridge-read.mjs'] : []), ...(game.embed ? ['embed.mjs', 'plain.mjs'] : []), ...(game.store ? ['store.mjs'] : []), ...(heard ? soundFiles : []), ...(game.assets ? ['assets.mjs'] : []), ...(game.osText ? ['os-text.mjs'] : [])]);
  } else {
    const hostExports = ['open'];
    prodSources = { ...baseSources, './ring/ring.mjs': stripRingFixture(baseSources['./ring/ring.mjs']).replaceAll('EXACT_GPU_TIMESTAMPS', String(timestamps)) };
    bare.timestamps['./ring/ring.mjs'] = [prodSources['./ring/ring.mjs'], withoutTimestamps(prodSources['./ring/ring.mjs'])];
    bare.compute['./ring/ring.mjs'] = [prodSources['./ring/ring.mjs'], withoutCompute(prodSources['./ring/ring.mjs'])];
    bare.compute['./ring/command-reader.mjs'] = [prodSources['./ring/command-reader.mjs'], withoutCompute(prodSources['./ring/command-reader.mjs'], false)];
    const unpreserved = seed && (await import('./tests/inject.mjs')).deliverySeed(prodSources, seed);
    if (checkModule) {
      const names = game.check.exports.join(', ');
      prodSources['./host.mjs'] = `${baseSources['./host.mjs']}\nexport { ${names} } from '${checkModule}';\n`;
      prodHtml = html.replace(`import { open } from './host.mjs';\nimport { ${names} } from '${checkModule}';`, `import { open, ${names} } from './host.mjs';`);
      assert(prodHtml !== html, `${game.html} does not import { ${names} } from '${checkModule}' on the line after open's; fix: import them so, and the delivery imports both from its host`);
      hostExports.push(...game.check.exports);
    }
    const minify = !argv.includes('--seed-unminified');
    const hostB = await bundleJs(game.embed ? ['./host.mjs', './embed.mjs'] : './host.mjs', prodSources, { minify }), workerB = await bundleJs('./worker.mjs', prodSources, { minify });
    // The worklet runs on the audio thread, in a scope of its own: a bundle of its own.
    const workletB = heard && await bundleJs('./worklet.mjs', prodSources, { minify });
    await writeFile(`${dist}/index.html`, prodHtml);
    for (const bundle of [hostB, workerB, ...(heard ? [workletB] : [])]) { const emitted = bundle.chunks.map(c => c.file); for (const c of bundle.chunks) { assertMinifiedJs(c.file, c.code, emitted); if (files.includes(c.file)) assert.equal(await readFile(`${dist}/${c.file}`, 'utf8'), c.code, `${c.file} differs between entry bundles`); else { await writeFile(`${dist}/${c.file}`, c.code); files.push(c.file); } } }
    assertWorkerWasmUrl(workerB.main.code, false);
    if (!unpreserved) assertDeliveryPreserved(hostB.chunks.map(c => c.code).join('\n'), workerB.chunks.map(c => c.code).join('\n'), messages, hostExports, ['bindEncoder', 'encodeWire', 'decodeReplies', 'decodeReport', 'encode', 'input', 'argumentsShape', 'seed']);
    for (const [kind, absent, optional] of [['sound', !heard, soundFiles], ['assets', !game.assets, ['assets.mjs']], ['embed', !game.embed, ['embed.mjs', 'plain.mjs']], ['osText', !game.osText, ['os-text.mjs']], ['timestamps', !timestamps, []], ['compute', !compute, []]]) if (absent && !unpreserved) for (const [entry, shipped] of [[game.embed ? ['./host.mjs', './embed.mjs'] : './host.mjs', hostB], ['./worker.mjs', workerB]]) {
      const sources = { ...prodSources }; for (const [name, [gatedText, bareText]] of Object.entries(bare[kind])) { assert(sources[name].includes(gatedText)); sources[name] = sources[name].replace(gatedText, () => bareText); }
      for (const name of optional) delete sources[`./${name}`];
      const without = await bundleJs(entry, sources, { minify }), files = b => b.chunks.map(c => [c.file, c.code]);
      assert(JSON.stringify(files(shipped)) === JSON.stringify(files(without)), `${game.name}'s ${entry.slice(2)} is not what it bundles to with its ${kind} glue deleted and its modules absent; fix: keep authored text outside engine capability gates`);
    }
    sourceModules = sourceAttribution([...hostB.chunks, ...workerB.chunks, ...(heard ? workletB.chunks : [])], prodSources);
    if (!game.store) assert(!Object.values(sourceModules).flat().some(row => row.file === 'store.mjs'), 'a page without store includes its module; fix: keep the store source out of its bundle graph');
    assertNoCheckOnly(WebAssembly.Module.exports(module).map(e => e.name), [hostB, workerB, ...(heard ? [workletB] : [])].flatMap(b => b.chunks.map(c => c.code)).join('\n'));
  }
  let mixer;
  if (heard) {
    const plain = argv.includes('--seed-plain-mixer') || !functionsOf(inspectWasm(compiler)).names.some(name => HEARD_SET.test(name));
    const mixerPath = await wasmBuild(plain ? 'mixer_plain' : 'mixer', 'exact-game-audio-web');
    const mixerNamed = await optimizeWasm(mixerPath, development, { check: bytes => assertCompilerLinks(bytes, { game, kind: toolchain.kind, mixer: true }) }), mixerWasm = stripNames(mixerNamed);
    assert(!plain || !functionsOf(inspectWasm(mixerNamed)).names.some(name => HEARD_SET.test(name) || /^(<exact_game_audio::(voice::Poles|sound::Distance)>::|exact_game_audio::(sound::(falloff|read_heard)|voice::render)\b)/.test(name)), 'mixer_plain.wasm links a filter or a distance model; fix: reach them only from Mixer::new and Audio::decode');
    assert.deepEqual(WebAssembly.Module.imports(await WebAssembly.compile(mixerWasm)), [], 'mixer.wasm has no imports');
    if (!development) assertNoRefusalSentences(mixerWasm);
    await writeFile(`${dist}/mixer.wasm`, mixerWasm); files.push('mixer.wasm');
    const counted = inspectWasm(mixerNamed), { names: demangled, kinds: mixerKinds } = functionsOf(counted);
    if (!development) assertKindCeilings(mixerKinds);
    mixer = { module: plain ? 'mixer_plain' : 'mixer', functionBodies: mixerKinds, functions: counted.functions.map((f, i) => ({ name: demangled[i], bytes: f.bytes })).sort((a, b) => b.bytes - a.bytes).slice(0, 20) };
  }
  if (argv.includes('--seed-home-path')) await writeFile(`${dist}/fixture.wasm`, Buffer.concat([wasm, Buffer.from(homedir())]));
  if (game.embed) {
    const publications = Object.fromEntries(Object.entries(schemaValues.publications ?? {}).map(([name, shape]) => [name, bridgePublication(shape)]));
    const manifest = { files: [...files, 'names.json', 'refusals.json', 'bridge.json', ...(game.assets ? await runtimeAssets(dist) : [])], recordBytes: 262144, packetBytes: 65536, publications, command: game.embed.command };
    await writeFile(`${dist}/bridge.json`, JSON.stringify(manifest) + '\n'); files.push('bridge.json');
  }
  for (const name of [...files, 'refusals.json']) assert(!(await readFile(`${dist}/${name}`)).includes(Buffer.from(homedir())), `home path in ${name}; fix: remap compiler paths`);
  const onRefusal = { file: 'refusals.json', ...sizes(await readFile(`${dist}/refusals.json`)) };
  const bytes = await Promise.all(files.map(async file => ({ file, ...sizes(await readFile(`${dist}/${file}`)) }))), total = summed(bytes);
  const accounting = inspectWasm(named), { names, kinds } = functionsOf(accounting);
  if (!development) assertKindCeilings(kinds, game.allowances?.[toolchain.kind]);
  const recordKind = recordKindFor(game, toolchain.kind);
  const ledgerKind = !game.own && toolchain.kind && (game.record?.[toolchain.kind] ?? `${game.name}-${toolchain.kind}`), wasmLedger = ledger(named, accounting, names);
  const recordCommand = place.command ?? `bun game/web/build.mjs --game ${game.own ? JSON.stringify(game.dir) : game.name}${argv.includes('--store') ? ' --check --store' : ''}${toolchain.name === NIGHTLY ? '' : ` --toolchain ${toolchain.name}`} --record`;
  const recording = argv.includes('--record') && recordKind && !seed;
  const records = place.records();
  const at = argv.indexOf('--record-allowance'), tierAllowance = at < 0 ? undefined : { bytes: Number(argv[at + 1]), for: argv[at + 2] };
  assert(!tierAllowance || allowanceValid(tierAllowance), '--record-allowance needs whole kibibytes and a reason; fix: pass --record-allowance <a multiple of 1024> "what exceeds the tier"');
  if (recording && !records[recordKind]) {
    assert(total.brotli <= tierLimit(game.ceiling, { tierAllowance }), `the first ${recordKind} record is ${total.brotli} bytes, above its ceiling of ${game.ceiling}; fix: remove the bytes, or pass --record-allowance ${(Math.floor((total.brotli - game.ceiling) / 1024) + 1) * 1024} "what exceeds the tier", which is kept in the row and goes in the allowances of game/web/tests/bytes.test.mjs`);
  }
  const ledgers = JSON.parse(await readFile('game/web/bytes-ledger-recorded.json', 'utf8'));
  if (recording && ledgerKind) { const { functions: _f, ...reference } = wasmLedger; ledgers[ledgerKind] = reference; await writeFile('game/web/bytes-ledger-recorded.json', JSON.stringify(ledgers, null, 2) + '\n'); }
  const ledgerDelta = compareLedger(wasmLedger, ledgers[ledgerKind], ledgerKind, recordCommand);
  await writeFile(`${dist}/ledger.json`, JSON.stringify({ ...wasmLedger, delta: ledgerDelta }, null, 2) + '\n');
  const byteTable = { directory: Bun.hash(dist).toString(16), game: game.name, profile, toolchain: { name: toolchain.name, version: toolchain.version }, optimizer: development ? null : OPTIMIZER_VERSION, seed: seed || null, files: bytes, total, onRefusal, ...(sourceModules ? { sourceModules } : {}), ...(mixer ? { mixer } : {}), ceiling: game.ceiling, within: total.brotli <= game.ceiling, shaders: game.shaders, ledger: { file: 'ledger.json', total: wasmLedger.total, rows: wasmLedger.rows, delta: ledgerDelta }, functionBodies: kinds, codeBytes: accounting.codeBodies, dataBytes: accounting.dataBytes, compressor };
  if (assetFiles.length) byteTable.assets = { files: assetFiles, raw: assetFiles.reduce((sum, row) => sum + row.raw, 0) };
  await verifyByteTable(dist, byteTable);
  await writeDisk(claim + '.next', JSON.stringify(byteTable, null, 2) + '\n');
  await rename(claim + '.next', claim);
  if (argv.includes('--check') && game.check?.example) {
    const { example, wasm: probe, instrument: instrumented } = game.check, { instrument, probing, pictureCheck, soundCheck } = await import('./tests/inject.mjs');
    await mkdir(`${dist}/check`, { recursive: true });
    const probePath = await wasmBuild(example);
    const probes = stripNames(await optimizeWasm(probePath, development));
    const probeExports = WebAssembly.Module.exports(await WebAssembly.compile(probes)).map(e => e.name);
    assertContentExports({ ...game, name: `${game.name} check example ${example}` }, probeExports, development);
    if (!development) assertNoRefusalSentences(probes, markers);
    await writeFile(`${dist}/check/${probe}`, probes);
    const test = instrumented ? instrument(baseSources['./host.mjs'], baseSources['./worker.mjs'], seed, html) : probing(prodSources['./host.mjs'], baseSources['./worker.mjs'], prodHtml, checkModule);
    const checkProtocol = protocol({ ...messages, ...test.messages });
    const shared = ['schema.mjs', 'refusal.mjs', 'wire.mjs', 'record.mjs', ...(bridge ? ['worker-wire.mjs', 'bridge-read.mjs'] : []), ...(game.store ? ['store.mjs'] : []), ...(checkModule ? [checkModule.slice(2)] : [])];
    const checkSources = { ...prodSources, './check/host.mjs': test.host, './check/worker.mjs': test.worker, './check/protocol.mjs': checkProtocol, ...Object.fromEntries([...shared.map(name => [name, baseSources[`./${name}`]]), ...Object.entries(gated ? soundCheck(prodSources) : {}), ...(game.assets ? [['assets.mjs', pictureCheck(prodSources['./assets.mjs'])]] : [])].map(([name, code]) => [`./check/${name}`, code])) };
    await writeFile(`${dist}/check/index.html`, test.html); await copyFile(`${dist}/refusals.json`, `${dist}/check/refusals.json`); await copyFile(`${dist}/names.json`, `${dist}/check/names.json`);
    if (development) for (const [id, code] of Object.entries(checkSources).filter(([id]) => id.startsWith('./check/'))) await writeFile(`${dist}/${id.slice(2)}`, marked(code));
    else for (const entry of ['./check/host.mjs', './check/worker.mjs']) { const b = await bundleJs(entry, checkSources, { marks: true }), emitted = b.chunks.map(c => c.file); for (const c of b.chunks) { assertMinifiedJs(c.file, c.code, emitted); await writeFile(`${dist}/check/${c.file}`, c.code); } if (entry.endsWith('worker.mjs')) assertWorkerWasmUrl(b.main.code, true); }
  }
  if (!development) await checkOutput(dist, written, commandMarkers);
  if (recording && !records[recordKind]) await writeFile(place.record, place.appended(recordKind, { total: total.brotli, grow: [], ...(tierAllowance ? { tierAllowance } : {}) }));
  const recorded = recordKind && recordedRow(place.records(), recordKind, recordCommand, place.record);
  if (argv.includes('--check') && recorded && !seed) assertRecorded(total.brotli, recorded, recordKind, game.ceiling, 0, place.record);
  const result = { build: 'plain exports', game: game.name, profile, toolchain: `${toolchain.name} (${toolchain.version})`, seed: seed || null, bytes: total, ceiling: game.ceiling, recorded: recorded ? recorded.total + recorded.grow.reduce((n, g) => n + g.bytes, 0) : null, source: { rustLines, jsLines, shippedJsLines, buildJsLines } };
  if (argv.includes('--bytes')) Object.assign(result, byteTable);
  console.log(JSON.stringify(result));
  return { game, dist, description };
}

if (import.meta.main) {
  if (process.argv.some(arg => arg === '--help' || arg === '-h')) console.log(`usage: bun game/web/build.mjs --game <${Object.keys(games).join(' | ')} | the directory of a page.mjs> [--development] [--toolchain stable|nightly] [--check [--store]] [--bytes] [--record [--record-allowance bytes "reason"]] [--serve]`);
  else {
    const { game, dist } = await build();
    if (process.argv.includes('--serve')) console.log(`${game.title}: http://127.0.0.1:${serve(8000, dist).port}`);
  }
}
