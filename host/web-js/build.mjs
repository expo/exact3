import { grantWords, trimGrant } from '../web/grant-admission.js';
import { asyncContext, bundleOptions } from './bundle-context.mjs';
import { packageConfig, webImplementations } from './module-packages.mjs';
import { buildPageFiles, writeCrawlerFiles } from '../web/crawl.mjs';
import { captureManifest, hatchWords, injectedProfiles, moduleDirectory, readManifest, webAppManifest, webToolchainEnv } from '../../tools/browser/app.mjs';
import { appIconProblems, iconSources, webIconLinks, webThemeColors } from '../../tools/browser/app-icons.mjs';
import { webAudioSession, webCspFile, webHead } from '../../tools/browser/web-head.mjs';
import { launchModules } from '../../tools/browser/launch-modules.mjs';
import { installedFileDependencies } from '../../tools/browser/file-dependencies.mjs';
// The web build's JS target: `bun host/web-js/build.mjs <app> [--plan <baked app.plan>] [--out <dir>]`.
//
// 1. `exact-web-js js` compiles the plan (the app's Contract, or a baked
//    `app.plan` from `host/web/build.mjs`, whose resources carry their
//    build-time answers) to `app.js` + `app.css`.
// 2. Rolldown joins it with `rt.js`, tree-shaken and minified: one
//    module, everything needed to be interactive.
// 3. `index.html` carries the web host's own base stylesheet (from
//    `host/web/index.html`), the app's static classes, and the module, with a
//    `modulepreload` in the head for every emitted chunk, so a served page
//    (host/render/src/page.rs `page_js`) fetches its runtime while the document
//    streams, including pieces it may first use offline.
// A data module loaded after first pixel (`rust-data.js`) and the agent
// adapter (`agent.js`, only under `?agent`) are separate files.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, posix, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { analyze } from './page-style.mjs';
import { inlineScript } from './inline-script.mjs';
import { bundleHostModule, gateAgent, localImports, stageHostGlue } from './glue.mjs';
import { bakedRustSource, buildEditor, buildFlow, buildMarkdown, buildModule, buildMotion, fresh, leafTaken, moduleGrants, webCompiler, inspectHooked, withInspectHooks, withoutDev, withRuntimeStamp } from './module.mjs';
import { developmentStore } from '../../tools/browser/launch.mjs';
import { colorSchemeMeta, interfaceStyle, withInterfaceStyle, withLook } from '../web/look.mjs';
import { beside as besideDist, generationAdmissionPath } from '../web/beside.mjs';
import { appManifestDigest, copyPublicTreeIfPresent, planRouteTable, replaceBuild } from '../web/serve.mjs';
import { captureSavedBake, moveSavedBake, storeAdmission } from './saved-bake.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../..');
const args = process.argv.slice(2);
// A path names the app as EXACT_APP_DIR does (tools/browser/app.mjs resolveApp), so
// what is made from the name (the module crate under web-js-modules, the
// default --out) stays out of the app's own directory.
const given = args[0] && /[\\/]|^\.\.?$/.test(args[0]) ? resolve(args[0]) : null;
if (given) process.env.EXACT_APP_DIR = given;
const app = given ? basename(given) : args[0];
const opt = (name) => { const i = args.indexOf(name); return i < 0 ? null : args[i + 1]; };
if (!app) { console.error('usage: bun host/web-js/build.mjs <app> [--plan <app.plan> | --contract <file>] [--out <dir>] [--inline] [--render js|none] [--check]'); process.exit(2); }
// An app outside this repo is where `EXACT_APP_DIR` says (tools/browser/app.mjs).
const appDir = process.env.EXACT_APP_DIR ? resolve(process.env.EXACT_APP_DIR) : resolve(root, 'apps', app);
const planPath = opt('--plan') && resolve(opt('--plan'));
// Before anything reads a package: the dev loop runs this build directly, not through resolveApp.
try { installedFileDependencies(appDir); } catch (error) { console.error(`error: ${error.message}`); process.exit(1); }
const dist = resolve(opt('--out') ?? `/tmp/exact-web-js-dist/${app}`);
// `--production` (delivery, tools/browser/deploy.mjs): a release, agent mode
// refused. Over a wasm bake's baked plan (`--plan <dist>/app.plan`), the
// bake's origin files and alternate links are carried (LLP 1071 §7).
// The web manifest and its tags come from the admitted app manifest.
// With no bake (an app that names no native platform, LLP 1153 D3.6), it
// builds the app's own Contract, links its web manifest, and has no envelope.
const production = args.includes('--production');
// `--dev` (host/web-js/dev.mjs): typed state checkpoint hooks that ordinary
// and production builds neither emit nor link.
const devReload = args.includes('--dev');
if (production && devReload) { console.error('--production and --dev are mutually exclusive'); process.exit(2); }
if (production && (process.env.EXACT_UPDATE_TRUST ?? 'production') !== 'production') { console.error(`--production builds under EXACT_UPDATE_TRUST=production, not ${process.env.EXACT_UPDATE_TRUST}`); process.exit(2); }
if (production) process.env.EXACT_UPDATE_TRUST = 'production';
// `--check` validates the plan without packaging it.
const checkOnly = args.includes('--check');
// The wrapper's --check compiles the plan to select artifacts, without building them or checking TypeScript.
const prerequisitesOnly = args.includes('--prerequisites');
// The source revision a development build's install pages name, read while
// it builds: optional, so no git, no repository, or a git held past 5 s (a
// held index lock) leaves it unknown rather than failing or hanging the build.
const git = (...a) => new Promise((done) => {
  let text = '', c;
  try { c = spawn('git', a, { cwd: appDir, stdio: ['ignore', 'pipe', 'ignore'] }); } catch { return done(null); }
  const timer = setTimeout(() => { c.kill('SIGKILL'); done(null); }, 5000);
  c.on('error', () => { clearTimeout(timer); done(null); });
  c.on('close', (code) => { clearTimeout(timer); done(code === 0 ? text.trim() : null); });
  c.stdout?.on('data', (d) => { text += d; });
});
const revision = production ? null : Promise.all([git('rev-parse', '--short=10', 'HEAD'), git('status', '--porcelain')]);
mkdirSync(dirname(dist), { recursive: true });
const out = mkdtempSync(`${dist}.stage-`);
let published = false, privateRecord;
process.on('exit', () => {
  if (!published) {
    const plan = resolve(out, 'app.plan');
    if (privateRecord && existsSync(plan) && generationAdmissionPath(plan) === privateRecord) {
      rmSync(privateRecord, { force: true });
    }
    rmSync(out, { recursive: true, force: true });
  }
});
const gen = resolve(out, '.gen');
mkdirSync(gen);
const captured = planPath && resolve(out, '.plan-input');
let input = opt('--contract') ?? resolve(appDir, 'app.contract');
let saved, manifestInput, manifest, rust;
const rustSource = bakedRustSource(appDir);
const takeManifest = () => {
  manifestInput = captureManifest(appDir);
  // A saved plan's icons are read from the assets this build publishes, once captured.
  manifest = readManifest(appDir, basename(appDir), manifestInput, captured ? null : appDir);
  rust = !!manifest.rust?.module || !!rustSource;
  return rust;
};
if (captured) {
  mkdirSync(captured);
  input = resolve(captured, 'app.plan');
  saved = captureSavedBake(planPath, captured, { release: production && !checkOnly && !prerequisitesOnly, captureManifest: takeManifest,
    icons: () => iconSources(manifest) });
} else takeManifest();
// The asset tree this build publishes: a saved release's own, else the app's.
const assetRoot = (production && saved?.assets) || appDir;
if (captured) {
  const problems = appIconProblems(manifest, assetRoot);
  if (problems.length) throw new Error(`${manifestInput.path} does not conform to tools/browser/app.schema.json:\n  ${problems.join('\n  ')}`);
}
let manifestSnapshot = '-';
if (manifestInput.bytes !== null) {
  manifestSnapshot = resolve(out, '.manifest-input', manifestInput.generated ? '.shells/app.json' : 'app.json');
  mkdirSync(dirname(manifestSnapshot), { recursive: true });
  writeFileSync(manifestSnapshot, manifestInput.bytes, { mode: 0o600 });
}
// documents-glue reads the app's web manifest lazily. The JS path exits from
// host/web/build.mjs after this builder succeeds, so it owns the same artifact.
const manifestNotes = [];
const webManifest = webAppManifest(manifest, manifest.app?.name ?? manifest.name, manifestNotes, assetRoot);
for (const note of manifestNotes) console.log(note);
writeFileSync(resolve(out, 'manifest.json'), JSON.stringify(webManifest, null, 2) + '\n');
// Rust data: the app's own module (`rust.module`), or a module generated
// from the DataSource its web build bakes with (host/web-js/module.mjs).
// TypeScript baking is unavailable until its compiler checks return.
if (existsSync(resolve(appDir, 'app.ts'))) {
  console.error('error [contract-typescript-unsupported]: TypeScript data modules are not supported yet in exact3; replace app.ts with Rust data or declared sources before building');
  process.exit(1);
}
const devLogic = [];
// Native modules (LLP 1024): the app's module artifact, `modules/web/` beside
// the page as `modules/`, with the web host's adapter (native.js).
const pageModuleSource = moduleDirectory(appDir, 'web');
const pageModules = existsSync(resolve(pageModuleSource, 'index.js'));
// The public tree alone: a compiled plan's build record stays private.
if (pageModules) copyPublicTreeIfPresent(pageModuleSource, resolve(out, 'modules'));
// The page module's container, app and window hatches (LLP 1075.003.000 §3.7, 1075.003.000.001 §2.1): their glue loads
// only for a page module that exports one. Its exports are read by Bun's
// parser, never run: a browser module may touch the DOM as it loads. An
// `export *` may export one.
const pageSource = pageModules ? readFileSync(resolve(out, 'modules/index.js'), 'utf8') : '';
const pageExports = pageModules ? new Bun.Transpiler({ loader: 'js' }).scan(pageSource) : { exports: [], imports: [] };
const containerHatches = pageExports.exports.some(n => ['navigation', 'route', 'routeEnded', 'tabs', 'app', 'appEnded', 'window', 'windowEnded'].includes(n))
  || /\bexport\s*\*\s*from\b/.test(pageSource);
// The app's GPU modules, built (or taken from the cache) before the compiler
// runs: the surfaces the primary draws are what its compiled registry says
// (`gpu_surfaces`, exact_gpu::module!), as a native host looks a surface up
// in its registry. The compiler sends a canvas naming one of them to it, and
// any other to Canvas 2D, which a data source draws. A module declared in
// app.json (`gpu.modules`) is built too, but this runtime creates every GPU
// surface in the primary: a declared module's canvases need the modules
// router (host/web/gpu-modules.js), which only the wasm target loads, so the
// build refuses a page whose canvas names one of their surfaces (below). A
// check (`--check`) builds no GPU module: the routing changes none of the
// compiler's diagnostics, and the primary's surfaces stay unknown (null).
const gpuSurfaces = manifest.worlds && typeof manifest.worlds === 'object' ? Object.keys(manifest.worlds) : [], declaredGpu = [];
// The compiler, run as its built binary when nothing it was built from
// changed (module.mjs `fresh`; `cargo run`'s own check costs ~0.4 s an edit),
// or as the one another checkout of this machine built from these sources.
// Where only Cargo could build it and Rust is missing, said as that, not as a failed check (LLP 1174 D5).
const rustMissing = (error) => { if (!error.rustMissing) throw error; console.error(error.message); process.exit(1); };
let compiler;
try { compiler = webCompiler(); } catch (error) { rustMissing(error); }
const cargo = spawnSync(compiler.cmd, [...compiler.pre, 'js', input, '-o', gen, '--app', appDir, '--manifest-snapshot', manifestSnapshot, '--stage-plan', ...(production ? [] : ['--sites']), ...(devReload ? ['--dev-reload'] : [])], { cwd: root, stdio: checkOnly ? ['ignore', 'ignore', 'pipe'] : 'inherit', encoding: 'utf8', env: { ...compiler.env, EXACT_JS_GPU_SURFACES: (gpuSurfaces ?? []).join(',') } });
if (cargo.status !== 0) { if (checkOnly) process.stderr.write(cargo.stderr ?? ''); process.exit(cargo.status ?? 1); }
compiler.done();
rmSync(resolve(out, '.manifest-input'), { recursive: true, force: true });
const runtimePlan = readFileSync(resolve(gen, 'app.plan'));
// A production root carries a bake's origin files (below). The bake's update streams (`.exact/` but
// its auth pages) are refused before anything is published, whatever the plan read: their blobs are
// opaque and may hold the plan of any earlier bake, with that account's answers, which this build
// cannot verify. The envelope's plan card is restated from the compiler's plan when it cleared the
// bake's account answers.
const bake = production && opt('--plan') ? dirname(resolve(opt('--plan'))) : null;
const replanned = !!bake && !runtimePlan.equals(readFileSync(input));
const exactDir = saved?.bake && existsSync(resolve(saved.bake, '.exact'))
  ? resolve(saved.bake, '.exact')
  : bake && existsSync(resolve(bake, '.exact')) ? resolve(bake, '.exact') : null;
const streams = exactDir ? readdirSync(exactDir).filter(name => name !== 'auth') : [];
if (streams.length) {
  rmSync(out, { recursive: true, force: true });
  console.error(`error [web-plan-update-streams]: ${opt('--plan')}'s bake holds update streams (.exact/${streams.join(', .exact/')}) whose plans the web build cannot verify free of an account's answers; publish the app's update streams apart from this root, from a plan without account answers, or build without --production`);
  process.exit(1);
}
const leaves = [['markdown', buildMarkdown, 'markdown.wasm'], ['motion', buildMotion, 'motion.wasm'], ['editor', buildEditor, 'markup-editor.wasm'], ['flow', buildFlow, 'textflow.wasm']]
  .filter(([flag]) => existsSync(resolve(gen, `${flag}.flag`)));
// A native module's names and extensions (modules.js, LLP 1133.002 D13): each
// extension's web implementation is a chunk of its own, `ext-<name>.js`, loaded
// outside the agent on first use; an extension with none answers by name. Each
// selected provider's entry is checked before any exit a check takes.
const flag = resolve(gen, 'modules.flag');
const moduleFlag = existsSync(flag) ? JSON.parse(readFileSync(flag, 'utf8')) : { extensions: {}, sources: [] };
rmSync(flag, { force: true });
let bound = new Map();
if (Object.keys(moduleFlag.extensions).length) {
  try { bound = webImplementations(moduleFlag.bindings); } catch (e) { console.error(`${app}: ${e.message}`); process.exit(1); }
}
if (!checkOnly || prerequisitesOnly) {
  // Not for a leaf built and fresh, or a tool set's (LLP 1174 D5).
  if (rust || leaves.some(([flag]) => !leafTaken(flag))) webToolchainEnv(process.env);
  if (prerequisitesOnly) process.exit(0);
}
const runtime = ['rt.js', 'clock.js', 'resources.js', 'tree.js', 'events.js', 'pieces.js', 'mount.js', 'strings.js', 'request-send.js', 'presence-bindings.js', 'rows.js', 'resource-inspection.js', 'rt-link.js', 'generation-reload.js', 'elements.js', 'editor.js', 'live-time.js', 'font-family.js', 'observers.js', 'grid.js', 'overlay.js', 'roster.js', 'route-pattern.js', 'schedule.js', 'each.js', 'timer-waits.js', 'timer-observations.js', 'budget.js', 'shape.js', 'pointer.js', 'document.js', 'media.js', 'links.js', 'commands.js', 'focus.js', 'backdrop.js', 'persist.js', 'chosen.js', 'modes.js', 'follow.js', 'beat.js', 'regions.js', 'said.js', 'held.js', 'uploads.js', 'lower.js'];
for (const f of runtime) cpSync(resolve(here, f === 'timer-observations.js' ? '../web/' + f : f), resolve(gen, f));
// The live table's runtime is the dev loop's build's alone.
if (!devReload) writeFileSync(resolve(gen, 'modes.js'), withoutDev(readFileSync(resolve(here, 'modes.js'), 'utf8')));
// Inspect mode's hooks in the runtime are the dev loop's build's alone (module.mjs `withInspectHooks`).
if (devReload) for (const f of inspectHooked) writeFileSync(resolve(gen, f), withInspectHooks(f, readFileSync(resolve(here, f), 'utf8')));
// The arms sheet's host stamp (lower.js, LLP 1071.001 part B): a digest of the runtime array above as copied (the mode
// and inspect transforms included), lower.js's own unstamped source among it; not the files copied after this.
{ const lower = readFileSync(resolve(here, 'lower.js'), 'utf8'); writeFileSync(resolve(gen, 'lower.js'), withRuntimeStamp(lower, runtime.map(f => ({ path: f, text: f === 'lower.js' ? lower : readFileSync(resolve(gen, f), 'utf8') })))); }
// Canvas 2D surfaces load in a separate chunk: this runtime's engine uses
// the web host's replayer, and the Rust data module supplies the drawing.
const canvas2d = existsSync(resolve(gen, 'canvas2d.flag'));
{
  const named = canvas2d ? readFileSync(resolve(gen, 'canvas2d.flag'), 'utf8').split('\n') : [];
  const owned = declaredGpu.flatMap(({ name, surfaces }) => surfaces.filter((s) => named.includes(s)).map((s) => `${s} (gpu.modules.${name})`));
  if (owned.length) { console.error(`${app}: the web's JS target does not run a declared GPU module's surfaces yet, only the gpu crate's, and a canvas names ${owned.join(', ')}`); process.exit(1); }
}
if (canvas2d && !rust) {
  const names = readFileSync(resolve(gen, 'canvas2d.flag'), 'utf8').split('\n').filter(Boolean);
  console.error(`${app}: nothing draws the canvas surface${names.length === 1 ? '' : 's'} ${names.join(', ')}: the app has no GPU module, and it has no data source to draw on Canvas 2D`);
  process.exit(1);
}
cpSync(resolve(here, 'canvas2d.js'), resolve(gen, 'canvas2d.js'));
// An image's pictures in the browser's floating window, loaded on first use (commands.js, LLP 1042 §9).
cpSync(resolve(here, 'picture-in-picture.js'), resolve(gen, 'picture-in-picture.js'));
// `exactTime`: the runner's reserved source (runner/src/time.rs), answered
// before the app's, as the web host tells the wasm runner (navigation.js).
// The whole map: its type strings hold braces, so a source sorted before it
// (`advance`, a nested shape) once hid `exactTime` and its app could not boot.
const sources = JSON.parse(readFileSync(resolve(gen, 'app.js'), 'utf8').match(/export const sources=(\{.*?\});export const wait=/)?.[1] ?? '{}');
const time = Object.hasOwn(sources, 'exactTime');
const bindingStubs = [];
if (Object.keys(moduleFlag.extensions).length) {
  // `app.json`'s package configuration (LLP 1133.021 §9 item 7): refused here when a required key is absent.
  let configs;
  try { configs = packageConfig(moduleFlag.bindings, { release: production }); } catch (e) { console.error(`${app}: ${e.message}`); process.exit(1); }
  for (const extension of Object.keys(moduleFlag.extensions)) {
    const at = bound.get(extension);
    // `roster`: the views it serves (views.js), where it exports one.
    const views = at && /\bexport\s+(const|let|var|function)\s+roster\b|\bexport\s*\{[^}]*\broster\b/.test(readFileSync(at, 'utf8'));
    const config = `export const config = ${JSON.stringify(configs.get(extension) ?? {})};\n`;
    const stub = resolve(gen, `ext-${extension}.js`);
    writeFileSync(stub, at ? `export { implementation${views ? ', roster' : ''} } from ${JSON.stringify(at)};\n${config}` : 'export const implementation = null;\n');
    if (at) bindingStubs.push(stub);
  }
}
// A source a data module answers: not one the runtime reserves (`exact…`), nor a native module's.
const asks = Object.keys(sources).some(name => !/^exact[A-Z]/.test(name) && !moduleFlag.sources.includes(name));
// A file input, `saveFile` or `share` (files.js), registered before any press.
const files = existsSync(resolve(gen, 'files.flag'));
// A declared sound or a sound command (sounds.js, LLP 1096 D5): the flag is the plan's table.
const soundTable = existsSync(resolve(gen, 'sounds.flag')) ? readFileSync(resolve(gen, 'sounds.flag'), 'utf8') : null;
// `wakelock` on any element (wakelock.js, LLP 1125 D11).
const wakelock = existsSync(resolve(gen, 'wakelock.flag'));
// `orientationlock` on any element (orientationlock.js, LLP 1133.029 D7).
const orientationlock = existsSync(resolve(gen, 'orientationlock.flag'));
// A dialog, an alertdialog, a menu or a popover (prompt-glue.js, alert-message.js, menu-rows.js; LLP 1047.002 D1).
const dialogs = existsSync(resolve(gen, 'dialogs.flag'));
if (checkOnly) process.exit(0);
writeFileSync(resolve(gen, 'draw.js'), 'export const drawer = null;\n');
const normalizeGrants = (label, spec, stem) => {
  const file = resolve(gen, `${stem}.grants`);
  writeFileSync(file, spec);
  const result = spawnSync(compiler.cmd, [...compiler.pre, 'normalize-grants', file], { cwd: root, encoding: 'utf8', env: compiler.env });
  if (result.status !== 0) { console.error(result.stderr); process.exit(result.status ?? 1); }
  const set = JSON.parse(result.stdout);
  if (set.error) throw new Error(`grant-parse: ${label}: ${set.error}`);
  return set;
};
const grants = '';
const tsGrantSet = normalizeGrants('Browser module', grants, 'typescript');
let moduleStorage = false, rustGrants = '', rustGrantSet = normalizeGrants('Rust module', '', 'rust');
if (rust) {
  mkdirSync(resolve(out, 'rust/wasm'), { recursive: true });
  const from = saved?.envelope ? saved.bake : opt('--data') ?? saved?.bake;
  const built = from && existsSync(resolve(from, 'rust/wasm/app.module.wasm')) ? resolve(from, 'rust/wasm/app.module.wasm') : buildModule(app, undefined, canvas2d, appDir, manifest);
  cpSync(built, resolve(out, 'rust/wasm/app.module.wasm'));
  if (devReload) devLogic.push(['rust', createHash('sha256').update(readFileSync(resolve(out, 'rust/wasm/app.module.wasm'))).digest('hex')]);
  rustGrants = await moduleGrants(built);
  rustGrantSet = normalizeGrants('app', rustGrants, 'rust');
  moduleStorage = rustGrantSet.entries.some(([, , grant]) => ['fs-read', 'fs-write', 'sqlite-open'].includes(grant?.[0]));
  // The module binds with the plan's declarations, not the bake's answers.
  cpSync(resolve(gen, 'app.bind.plan'), resolve(out, 'app.bind.plan'));
}
// The granted secrets: a launch whose store holds one passes over a store reader's build-time answer (store-reader.js).
// A page whose app grants none ships none of it.
const secretNames = [...new Set([...tsGrantSet.entries, ...rustGrantSet.entries].filter(([, , grant]) => grant?.[0] === 'secret-keep').map(([, , grant]) => grant[1]))];
writeFileSync(resolve(gen, 'admission-data.js'), `import {createGrantSet} from './admission.js';export const tsGrantSet=createGrantSet(${JSON.stringify(tsGrantSet)}),rustGrantSet=createGrantSet(${JSON.stringify(rustGrantSet)});\n`);
// The app's launch modules that have a web service.
const launchWeb = launchModules(appDir, manifest).filter(m => m.web);
if (launchWeb.length) cpSync(resolve(here, 'marks.js'), resolve(gen, 'marks.js'));

const rustAdmissionImports = rust ? ["import { setAppGrantSet } from './admission.js'; import { tsGrantSet, rustGrantSet } from './admission-data.js';"] : [];
const rustAdmission = rust ? [
  `data.appId ??= ${JSON.stringify(manifest.app.id)};`,
  'data.grants = setAppGrantSet(tsGrantSet, rustGrantSet);',
] : [];
writeFileSync(resolve(gen, 'main.js'), [
    "import app, { sources, wait } from './app.js';",
  ...(devReload ? ["import { prepareDev } from './checkpoint.js';", "const finishDev = prepareDev();"] : []),
  ...(files ? ["import './files.js';"] : []),
  ...(soundTable ? [`import { install as sounds } from './sounds.js'; sounds(${soundTable});`] : []),
  ...(wakelock ? ["import { install as wakelock } from './wakelock.js'; wakelock();"] : []),
  ...(orientationlock ? ["import { install as orientationlock } from './orientationlock.js'; orientationlock();"] : []),
  // A prompt's Return, a grouped alert's message box and a menu row's popover (host/web): glue a plan with a dialog, an
  // alert, a menu or a popover needs on the page; until LLP 1047.002 commands.js carried them for every page.
  ...(dialogs ? ["import './prompt-glue.js'; import './alert-message.js'; import './menu-rows.js'; globalThis.exact?.menuRows?.();"] : []),
  // Popovers placed as they open (navigation.js `placePopovers`): the plan's, and any a page module draws in the root.
  ...(dialogs || pageModules ? ["import { placePopovers } from './navigation.js'; placePopovers();"] : []),
  // What this entry names from the runtime is what the bundle keeps (LLP 1047.002 D4). A production page names what
  // its own lines below use and what production glue reads from `globalThis.exact` (`journal`, `clock`: arrange.js;
  // `views`: media-glue.js; `viewId`: navigation.js; `After`: motion.js); the agent adapter, inspect and the dev
  // loop read the rest, so a development page names them too.
  `import { data, journal, clock, commit, inflight, Views, viewId, After, Clocked, R, resolvedLocale, Resources${production ? '' : ', agentMode, advance, heldAsks, heldReplies, Mutations, writeRecords, goTo'} } from './rt.js';`,
  `data.keepSurfaceAnswers = ${!tsGrantSet.keepsNoAnswers && !rustGrantSet.keepsNoAnswers};`,
  ...(secretNames.length ? [`import { install as secrets } from './store-reader.js'; secrets(${JSON.stringify(secretNames)});`] : []),
  ...(production ? [] : ["import { develop } from './perf.js';"]),
  // A data module's answers, watched from before the app asks (seam.js).
  ...(production || !asks ? [] : ["import { seam } from './perf.js';", 'seam();']),
  ...(time ? [
    "import { timeFields } from './facts.js';",
    "import { reportTime, reportPlace } from './navigation.js';",
    "data.reserved = { exactTime: (_, a, name) => {",
    "  const [epochAtZero, utcOffset] = reportTime(clock.now), [locale, timeZone, seed, formatLocale] = reportPlace().split('\\0');",
    "  return timeFields(name, { epochAtZero, utcOffset, locale, timeZone, seed: Number(seed), formatLocale: formatLocale || locale, resolvedLocale: resolvedLocale() });",
    "} };",
    // The zone's offset follows the clock: a timer, a `then` or the agent's `clock` that finds the offset
    // at its instant changed (a DST change, a new zone) answers `exactTime` again first (LLP 1027.000.000 D2).
    "let told = reportTime(clock.now)[1];",
    "Clocked.push(() => { const o = reportTime(clock.now)[1]; if (o === told) return; told = o; commit(() => { for (const r of Resources) if (r.source === 'exactTime') R(r); }, 'time'); });",
  ] : []),
    // File commands can run before the lazy Rust module has loaded.
  ...rustAdmissionImports, ...rustAdmission,
    // The schemes `openURL` may hand to the browser beyond its own (app.json `open_url`, navigation.js `declaredScheme`).
  ...(manifest.open_url?.schemes?.length ? [`globalThis.exact = Object.assign(globalThis.exact ?? {}, { openSchemes: ${JSON.stringify(manifest.open_url.schemes)} });`] : []),
  // Before the first render, whose hatched nodes read them (hatches.js `ht`, `page`): the hatch words the web handles,
  // when app.json gives words their platforms (LLP 1075.003.000.001 §4.3, §5: a word it leaves out is shown and never
  // called), and whether the app has a page module at all (none: no module artifact is asked for).
  `globalThis.exact = Object.assign(globalThis.exact ?? {}, { pageModule: ${pageModules}${manifest.hatches && !Array.isArray(manifest.hatches) ? `, hatchWords: ${JSON.stringify(hatchWords(manifest, 'web'))}` : ''} });`,
  // Launch marks install before the app boots; marks.js loads the services after startup.
  ...(launchWeb.length ? ["import { install as launchMarks } from './marks.js';", `const marks = launchMarks(${JSON.stringify(launchWeb.map(m => ({ name: m.name, url: `./launch/${m.name}/service.js`, config: { ...(manifest.moduleConfig?.[m.name] ?? {}), 'app.CFBundleIdentifier': manifest.app?.id, 'app.CFBundleName': manifest.app?.name, 'fact.development': !production } })))});`] : []),
  "const start = () => {",
  "  const state = app();",
  ...(launchWeb.length ? ["  marks.mounted();"] : []),
  ...(devReload ? ["  finishDev();"] : []),
  `  globalThis.exact = Object.assign(globalThis.exact ?? {}, { ready: true, journal, clock, views: Views, viewId, After${production ? '' : ', advance, commit, data, state, inflight, heldAsks, heldReplies, resources: Resources, mutations: Mutations, writes: writeRecords'} });`,
  // A development page counts its work and samples its frames (LLP 1079); the agent adapter, only when the agent drives it.
  // The served plan's digest, which a development page's `perf` names (LLP 1079 D2).
  ...(production ? [] : [`  globalThis.exact.plan = ${JSON.stringify(createHash('sha256').update(runtimePlan).digest('hex'))};`, "  globalThis.exact.goTo = goTo;", "  develop(globalThis.exact).catch(console.error);", "  if (clock.agent) globalThis.exact.ready = import('./agent.js').then(m => m.install(globalThis.exact));"]),
  "  booted?.();",
  "};",
  // The declared fonts are the stylesheet's `font-display: optional` faces (src/faces.rs): a face first needed while it
  // still loads is never used on the page, so with a slow or uncached font file the page kept the fallback for good,
  // where the wasm host waits up to 100 ms for its faces before its first render (glue.js prepareFonts). The first
  // render here waits the same way: each face loads, for at most 100 ms, and one loaded by then is used.
  // Only the plan's own faces (`ExactPlanStack<n>`, exact_web::host::fonts), never another stylesheet's. While it
  // waits, `exact.ready` is a promise the boot settles, so a reader that finds the TypeScript data's early
  // `globalThis.exact` (the dev client, inspect) waits for the runtime rather than reading a half-made one.
  "const faces = typeof document === 'object' && document.fonts ? [...document.fonts].filter(f => /^\"?ExactPlanStack\\d+\"?$/.test(f.family) && f.status !== 'loaded') : [];",
  "const fonts = faces.length ? Promise.race([Promise.all(faces.map(f => f.load().catch(() => {}))), new Promise(r => setTimeout(r, 100))]) : null;",
  "let booted; if (fonts) (globalThis.exact ??= {}).ready = new Promise(r => { booted = r; });",
  // What armed itself at module load (sounds' output, a native page module's connection) reads `clock.agent` in a
  // callback that a font wait lets run before the first render, where `mount` sets it: set it now. A production page
  // never enters agent mode (LLP 1069.007 D2): its entry leaves `clock.agent` false here and below, and holds no early
  // animation.
  ...(production ? [] : ["if (fonts) clock.agent = agentMode();"]),
  // A rendered page's sheet holds only what its document can match (LLP 1048.007 D4): the whole sheet comes first,
  // then the page's goes, before the first render (one that fails to load leaves the page's, and the render goes on).
  "const page = typeof document === 'object' && document.querySelector('style[data-exact-page]');",
  "const sheet = page && new Promise(r => { const l = Object.assign(document.createElement('link'), { rel: 'stylesheet', href: './style.css' }); l.onload = () => { page.remove(); r(); }; l.onerror = r; page.before(l); });",
  // A waiting page's answers past 1 KB are named, not held (LLP 1048.007 D10): the capture script fetched them as it
  // imported this; the first render waits for them. Ones no longer kept are none, and the boot builds afresh.
  "const named = typeof document === 'object' && document.querySelector('script[type=\"application/vnd.exact.checkpoint\"][data-src]');",
  "const answers = named && (globalThis.exact?.answers ?? fetch(named.dataset.src).then(r => r.ok ? r.text() : null, () => null)).then(t => { named.textContent = t ?? '{\"time\":0,\"answers\":[]}'; });",
  // Under the driver a TypeScript source draws the launch seed's stream (LLP 1069.005 D2b), from its first answer:
  // the first render waits for the stream's module, which no other page loads before it needs storage.
  'const seeded = null;',
  "const waits = [fonts, sheet, answers, seeded].filter(Boolean);",
  `if ((sheet || answers || seeded) && !fonts) { (globalThis.exact ??= {}).ready = new Promise(r => { booted = r; });${production ? '' : ' clock.agent = agentMode();'} }`,
  "const go = f => waits.length ? Promise.all(waits).then(f) : f();",
  // Under the agent, an animation the first renders start (an indeterminate progress's turn) is held at the clock it
  // began at after each commit, before a frame shows it, until agent.js, which loads after the first render, takes it
  // (its `register`): never left on the browser's clock, nor turned on the compositor first (LLP 1069.001: a spinner
  // follows the agent's clock), as the wasm host holds each commit's at once.
  ...(production ? [] : ["if (agentMode()) { const early = (globalThis.exact ??= {}).early = new WeakMap(); After.push(globalThis.exact.holdEarly = () => { for (const a of document.getAnimations()) if (!early.has(a) && a.playState === 'running' && (!a.timeline || a.timeline instanceof DocumentTimeline)) { early.set(a, clock.now); a.pause(); a.currentTime = 0; } }); }"]),
  ...(rust ? [
    // Rust data: loaded after first pixel, asked synchronously once ready;
    // a plan with a resource that has no compiled value waits for it.
    // Counted in flight, so `clock settle` waits for the source to be ready.
    // One that did not load (its chunk, its fetch, its binding) is said once in the journal, as LLP 1027.007 §5 has
    // a failed load reported once. Once the app has started, with what the module owns not ready (its compiled
    // value or placeholder shown), each such source fails when asked, as one whose call failed (LLP 1071 §7): the
    // resource keeps what it shows and `failed` is true. A mixed app starts anyway, its TypeScript module answering;
    // what that module throws may be a source the Rust module owns, so its error names the failed load too.
    "let unloaded = null;",
    "const load = () => import('./rust-data.js').then(m => m.install(data, sources)).catch(e => { unloaded = `the Rust module did not load: ${e?.message ?? e}`; journal.push(`t=${clock.now} ${unloaded}`); }).finally(() => inflight.n--);",
    "const also = e => { if (!(e instanceof Error)) return new Error(`${e}; ${unloaded}`); if (!e.message.endsWith(unloaded)) e.message += `; ${unloaded}`; return e; };",
    "const fail = () => { if (!unloaded) return; const ts = data.ts; data.answer = ts ? (...a) => { try { return ts(...a); } catch (e) { throw also(e); } } : () => { throw new Error(unloaded); }; for (const f of data.q.splice(0)) f(); };",
    "inflight.n++;",
    `if (wait || false) load().then(() => go(() => { start(); fail(); })); else go(() => { start(); requestAnimationFrame(() => setTimeout(() => load().then(fail))); });`,
  ] : ['go(start);']),
  // After the first render, which a font wait may defer (`containers()` reads the runtime's `globalThis.exact`).
  ...(containerHatches ? ["go(() => requestAnimationFrame(() => requestAnimationFrame(() => import('./hatches.js').then(m => m.containers()))));"] : []),
].join('\n'));
for (const f of ['agent.js', 'check.js', 'perf.js', 'seam.js', 'rust-data.js', 'canvas-capture.js', 'list.js', 'facts.js', 'fetches.js', 'modules.js', 'permissions.js', 'sheets.js', 'samples.js', 'wakes.js', 'reach.js', 'devices.js', 'members.js', 'arrival.js', 'calls.js', 'update.js', 'spans.js', 'views.js', 'pictures.js', 'markdown.js', 'symbols.js', 'motion.js', 'drag-target.js', 'transform.js', 'svg-transform.js', 'dataset.js', 'format.js', 'format-locale.js', 'hatches.js', 'arrange.js', 'reorder.js', 'flow.js', 'native.js', 'shared.js', 'store-reader.js', 'iframes.js', 'list-items.js', 'button-fill.js']) cpSync(resolve(here, f), resolve(gen, f));
writeFileSync(resolve(gen, 'modules.js'), localImports(readFileSync(resolve(here, 'modules.js'), 'utf8')));
// The web host's own pieces the runtime loads (glue.mjs).
stageHostGlue(root, gen);
// Keep navigation one runtime module and admission a separate lazy module on the JS target.
writeFileSync(resolve(gen, 'navigation.js'), await bundleHostModule(root, 'navigation.js', { grants: true, production }));
const grantNames = Object.keys(await import('../web/grant-admission.js'))
  .filter(name => !['address', 'isCloudMetadata', 'isLocalNetwork'].includes(name));
writeFileSync(resolve(gen, 'grant-network.js'), await bundleHostModule(root, 'navigation/network.js'));
// A production page whose every grant set is empty (no TypeScript grant, no Rust module, no native module, no page
// module, no declared source) admits nothing, and says so without the parser (LLP 1047.002 D3): each export of admission answers as it
// does for the empty set the compiler normalized (`admission-data.js` holds the same one), and the parser is not
// linked. A name admission exports that this table lacks fails the build, so a new check is answered here before a
// page ships without it. Development pages keep the parser (LLP 1047 D7).
// A source declared in Contract carries its origin as its grant (fetches.js, LLP 1162.001 D3).
const declared = readFileSync(resolve(gen, 'app.js'), 'utf8').includes('from"./fetches.js"');
const admitsNothing = production && !tsGrantSet.error && tsGrantSet.entries.length === 0 && !rust && !Object.keys(moduleFlag.extensions).length && !pageModules && !declared;
// Whether any source holds a network grant (the kinds grant-admission.js's `networkGrants`, `schemeGrants` and `localGrants` name).
const netGranted = [tsGrantSet, rustGrantSet].some(set => (set.entries ?? []).some(([, , grant]) => /^(fetch|websocket)(-|$)/.test(grant?.[0] ?? '')));
const emptyGrantAdmission = () => {
  const answers = {
    trimGrant: trimGrant.toString(), grantWords: grantWords.toString(),
    createGrantSet: '() => EMPTY', scopedGrantSet: '() => EMPTY', unionGrantSets: '() => EMPTY',
    grantError: '() => null', rawGrantText: "() => ''", hasGrant: '() => false',
    admittingGrant: '() => null', admitsNetwork: '() => false', admitsSecret: '() => false', coversPath: '() => false',
    // Scoped to any source name, the empty set declares what it declares whole: nothing.
    sameGrantDeclaration: "(set, source) => typeof source === 'string'",
    // No grant admits a WebSocket stream, so no protocol is ever offered to one.
    socketProtocols: "(value) => { if (value === undefined) return []; throw new TypeError('exactProtocols: no grant admits a WebSocket stream'); }",
  };
  const missing = grantNames.filter(name => !(name in answers));
  if (missing.length) throw new Error(`host/web/grant-admission.js: admission exports ${missing.join(', ')}, which build.mjs's empty-set admission does not answer`);
  return ['// Generated: the grant admission of a page that admits nothing (LLP 1047.002 D3). Every set is the empty set the compiler normalized.',
    `const EMPTY = Object.freeze({ ...${JSON.stringify(tsGrantSet)}, entries: Object.freeze([]) });`,
    ...grantNames.map(name => `export const ${name} = ${answers[name]};`),
    "export { address, isCloudMetadata, isLocalNetwork } from './grant-network.js';"].join('\n');
};
// The agent adapter reads its own copies of the modules it shares with the
// entry: a module lives in one chunk, so what only the agent reads from
// navigation.js (the environment and page observations) or names.js
// (every slot's type) would otherwise ride in every page's entry module.
cpSync(resolve(root, 'host/web/frame-messages.js'), resolve(gen, 'frame-messages.js'));
for (const f of ['navigation.js', 'names.js']) cpSync(resolve(gen, f), resolve(gen, 'agent-' + f));
writeFileSync(resolve(gen, 'agent.js'), localImports(readFileSync(resolve(gen, 'agent.js'), 'utf8').replace("from './names.js'", "from './agent-names.js'").replace("from './navigation.js'", "from './agent-navigation.js'")));
// A source granted `auth.session` signs in through the system browser (auth.js, LLP 1069.006), as
// `@exact/sign-in` does for one granted `auth.apple` or `auth.google` (LLP 1133.014 D8).
const auth = tsGrantSet.entries.some(([, source]) => ['auth.session', 'auth.apple', 'auth.google'].includes(grantWords(source)[0]));
writeFileSync(resolve(gen, 'grant-admission.js'), admitsNothing ? emptyGrantAdmission() : await bundleHostModule(root, 'grant-admission.js'));
// With nothing admitted no request leaves the page's origin, so the driver's faults (LLP 1103), which fail a request
// that would have gone out, have nothing to fail: `fetchWith` keeps its asset path and loses faults.js.
// Likewise the local network's reach and redirect gates (address-space.js, LLP 1133.036 D6), which check a tool's, a
// wake's or the device's request and pass the app's: with no module there is no origin but the app. A render's check
// of the addresses a host resolves to follows a grant that admits the host, and there is none.
const admission = readFileSync(resolve(here, 'admission.js'), 'utf8');
const stubbed = [
  ["import { faultMessage, takeFault } from '../web/faults.js';", "const takeFault = () => false, faultMessage = () => '';"],
  ["import { redirectFor, reachRefusal, readStreamBytes, resolvable, resolvedRefusal, UNATTRIBUTED } from '../web/address-space.js';", "const redirectFor = (origin, redirect) => redirect, reachRefusal = () => null, readStreamBytes = () => null, resolvable = () => null, resolvedRefusal = () => null, UNATTRIBUTED = 'unattributed';"],
].reduce((text, [line, stub]) => {
  if (!admission.includes(line)) throw new Error(`host/web-js/admission.js: build.mjs replaces a line it no longer has: ${line}`);
  return admitsNothing ? text.replace(line, stub) : text;
}, admission);
writeFileSync(resolve(gen, 'admission.js'), localImports(stubbed));
cpSync(resolve(here, 'auth.js'), resolve(gen, 'auth.js'));
cpSync(resolve(here, 'files.js'), resolve(gen, 'files.js'));
cpSync(resolve(here, 'sounds.js'), resolve(gen, 'sounds.js'));
cpSync(resolve(here, 'wakelock.js'), resolve(gen, 'wakelock.js'));
cpSync(resolve(here, 'orientationlock.js'), resolve(gen, 'orientationlock.js'));
cpSync(resolve(here, 'transport.js'), resolve(gen, 'transport.js'));
cpSync(resolve(here, 'clockin.js'), resolve(gen, 'clockin.js'));
cpSync(resolve(here, 'midi.js'), resolve(gen, 'midi.js'));
// The server bundle a JavaScript render runs (render.mjs), one script per VM context.
writeFileSync(resolve(gen, 'main-server.js'), [
    `import app${rust || declared ? `, { ${[rust && 'sources', declared && 'prepareSources'].filter(Boolean).join(', ')} }` : ''} from './app.js';`,
  ...(soundTable ? [`import { install as sounds } from './sounds.js'; sounds(${soundTable});`] : []),
  "import { data, clock, inflight, Resources, Mutations, routeAt, Head, canSetStatus, resolvedLanguage, res, commit, refused } from './rt.js'; import { answersAtWork, looseOut } from './held.js';",
  "import { types, sourceTypes, pages, viewportMedia, activation, markdownPaths } from './names.js';",
  "import { segmentOf } from './route-pattern.js';",
  ...(existsSync(resolve(gen, 'markdown.flag')) ? ["import { compileReaders } from './markdown.js';", 'globalThis.__markdown = () => compileReaders(markdownPaths, planResources.map(g => g.r));'] : []),
  "import { viewportFacts } from './facts.js';",
  "import { answers } from './checkpoint.js';",
  "import { markBars, routeTitle } from './navigation.js';",
  "import { markRoutes, markDocument } from './document.js';",
    ...(rust ? ["import { install } from './rust-data.js';"] : []),
  ...rustAdmissionImports,
  // `exactTime` is a fact of the reader's device, which a render has not got: it answers as the runner does before a
  // host says the date (runner/src/time.rs, as the Rust renderer does), the unknown date in UTC, never the app's
  // source (LLP 1039 D1). The runtime answers the reader's when it adopts the page.
  ...(time ? [
    "import { resolvedLocale } from './rt.js'; import { timeFields } from './facts.js';",
    "data.reserved = { exactTime: (_, a, name) => timeFields(name, { epochAtZero: 0, utcOffset: 0, locale: 'en-US', timeZone: 'UTC', seed: 0, formatLocale: 'en-US', resolvedLocale: resolvedLocale() }) };",
  ] : []),
  // Two steps, so a server can send the page's head between them
  // (render.mjs): the app starts and names its route, then settles.
  'let t0, route, planResources;',
  'const prepare = async () => {',
    ...rustAdmission,
  ...(rust ? ['  await install(data, sources, async p => __files(p));'] : []),
  ...(declared ? ['  prepareSources();'] : []),
  '};',
  // Enumeration asks only its source, through the resource executor, with no app boot (LLP 1048.000 D2).
  // Its answer is the route's locations, each value a path segment as `path(…)` makes it.
  'globalThis.__pages = async (pattern, source, args, deadline) => {',
  '  const end = performance.now() + deadline;',
  '  await prepare();',
  // A parse that immediately asks again must meet the bound on every turn (host/render/src/pages.rs).
  '  const parse = data.parse;',
  '  if (parse) data.parse = (...args) => { if (performance.now() >= end) throw new Error("it didn\'t answer before the deadline"); return parse(...args); };',
  '  let listed;',
  '  if (commit(() => { listed = res("pages", source, () => args, undefined, undefined, "[s", []); listed(); }, "pages") === false) throw refused();',
  '  const r = listed.r;',
  '  while (r.settled === undefined && !r.failed) {',
  '    if (performance.now() >= end) throw new Error("it didn\'t answer before the deadline");',
  '    if (r.ticket?.refused || r.ticket?.call?.refused || r.ticket?.ctl?.refused) throw new Error(String(r.ticket.refused ?? r.ticket.call?.refused ?? r.ticket.ctl?.refused));',
  '    await new Promise(resolve => setTimeout(resolve, 1));',
  '  }',
  '  if (r.failed) throw new Error(r.error);',
  "  return r.value.map(value => pattern.split('/').map(s => s[0] === ':' ? segmentOf(value) : s).join('/'));",
  '};',
  'globalThis.__start = async () => {',
  '  t0 = performance.now();',
  '  await prepare();',
  // Types and Markdown paths index the declared resources. Resources holds list members instead of their aggregate.
  '  planResources = app()[2];',
  '  route = routeAt(location.pathname + location.search);',
  '  const [render, activate] = pages[route] ?? ["build", "inferred"];',
  // `language`: the resolved table's `lang` and `dir`, which the page's head carries (render.mjs `headOf`).
  '  return { activate: ["idle", "interaction", "never"].includes(activate) ? activate : "inferred", policy: render, notfound: !!pages[route]?.[2], readsViewport: activation.viewport, canSetStatus: canSetStatus(), language: resolvedLanguage() };',
  '};',
  // A render waits for work in flight, as the render host settles (host/render/src/lib.rs `settle`, LLP 1048.000 D9):
  // requests and streams before their first message (`inflight`), a source not ready yet, an answer's I/O and timers
  // (`answersAtWork`), a fetch tied to no answer. An answer waiting on nothing the render runs stays pending. A page
  // that can declare a status also waits for work a let-go answer or one past its answer still has out.
  'globalThis.__render = async (deadline, waitStatus = true) => {',
  '  const end = t0 + deadline;',
  `  const unfinished = () => answersAtWork(true)${''};`,
  // A stream or long poll holds the page until its first message, as on the render host (runner.rs `in_flight`): a long
  // poll's reply that carries none (a 204, a 503 to wait out) takes it out of `inflight`, for clocks, but not here.
  // A stream whose body file the render refused as it opened started no request, and holds nothing (ts-data.js).
  '  const unmessaged = t => !!t && (!!t.stream || !!t.req?.stream) && !t.messages && !t.closed && !t.ctl?.refused;',
  '  const outstanding = () => inflight.n > 0 || Resources.some(r => r.waiting || (r.pending() && unmessaged(r.ticket))) || answersAtWork() || looseOut() || (waitStatus && unfinished());',
  '  do await new Promise(r => setTimeout(r, 1)); while (outstanding() && performance.now() < end);',
  '  markBars(document.getElementById("exact-root")); // the bars the glue marks, so their symbols are the size they will be',
  '  markRoutes(document.getElementById("exact-root")); markDocument(); // a hidden route\'s page scroller is off the page',
  '  const hero = document.heroPreload(); // before the root is written: it marks the hero <img>',
  '  return { root: document.rootHTML(), hero, title: Head.headTitle ?? routeTitle(document.getElementById("exact-root")), description: Head.headDescription, image: Head.headImage, canonical: Head.headCanonical, robots: Head.headRobots,',
  // The manifest's origin, against which a crawler's URLs are made absolute (page.rs `page_head`).
  `    origin: ${JSON.stringify(manifest.app?.origin ?? null)}, status: Head.headStatus ?? null, time: clock.now, ...answers(planResources, types[2], sourceTypes),`,
  // Each resource whose source failed, with its message: the server's log names it (render.mjs), as the page cannot.
  '    failed: Resources.filter(r => r.failed).map(r => `${r.name}: ${r.error}`),',
  // Each pending resource refused storage, by its request (admission.js) or call (ts-data.js), for the log.
  '    refused: Resources.filter(r => r.pending() && (r.ticket?.refused || (r.ticket?.call ?? r.ticket?.ctl)?.refused)).map(r => [r.name, r.ticket.refused ?? (r.ticket.call ?? r.ticket.ctl).refused]),',
  // `continuing`: work that outlives the render, whatever it waited for (a page with no status does not wait for an
  // answered source's I/O): the client asks every answer again (render.mjs `revalidate`). The answers the client asks
  // again one at a time are in `answers`' `open` (checkpoint.js).
  '    pending: Resources.filter(r => r.pending()).map(r => r.name), outstanding: outstanding(), continuing: outstanding() || unfinished(), scrollDocument: document.documentElement.hasAttribute("data-scrolldocument"), render: performance.now() - t0,',
  // What an inferred activation reads (LLP 1048.007 D1): what is still due, the sources read, the viewport's comparisons as the render saw them.
  '    due: clock.timers.length > 0 || Mutations.some(m => m.due < Infinity || m.next < Infinity), activation, zoned: !!globalThis.__exactZone,',
  // Only a TypeScript source is held to no clock and no Math.random (ts-fetch.js): a Rust module's page is never kept.
  `    rust: ${!!rust},`,
  '    wake: viewportMedia.map(([query, holds]) => [query, holds(viewportFacts())]) };',
  '};',
].join('\n'));
cpSync(resolve(here, 'checkpoint.js'), resolve(gen, 'checkpoint.js'));
// A release admits no agent mode (LLP 1069.007 D2): every file that reads
// `?agent` declares AGENT_ADMITTED, written false here, as host/web/build.mjs
// gates the wasm host's. Lazy host modules pass through the same gate.
if (production) for (const f of readdirSync(gen).filter(f => f.endsWith('.js'))) {
  const code = readFileSync(resolve(gen, f), 'utf8');
  writeFileSync(resolve(gen, f), gateAgent(code, f));
}
// A development page's storage is its app's (LLP 1116.004 D8): every app the dev server serves
// shares its origin, so the app directory's digest (agent-launch.mjs `appDigest`) keys its files,
// databases and kept keys (storage-environment.js) and its `localStorage` (rt.js `Kept`). A release keeps the id alone.
if (!production) for (const f of readdirSync(gen).filter(f => f.endsWith('.js'))) {
  const code = readFileSync(resolve(gen, f), 'utf8'), scoped = developmentStore(code, realpathSync(appDir));
  if (scoped !== code) writeFileSync(resolve(gen, f), scoped);
}
const how = opt('--render') ?? 'js';
if (!['js', 'none'].includes(how)) { console.error('This target renders under Bun; use --render js or --render none.'); process.exit(2); }
const within = (path, dir) => path === dir || path.startsWith(dir + sep);
const { rolldown } = await import('rolldown');
const scopedPlugins = () => [asyncContext()];
const onLog = (_level, log) => console.error(log.message);
// The renderer uses vm.Script, which cannot parse import.meta. Inline dynamic imports into its single script.
const markdownReaders = existsSync(resolve(gen, 'markdown.flag'));
const version = { version: process.env.EXACT_VERSION ?? '', buildNumber: process.env.EXACT_BUILD_NUMBER ?? '' };
// A view handler admits an arrival. The clock it drains already knows its producers.
const dueInput = readFileSync(resolve(gen, 'due-input.flag'), 'utf8');
const runtimeDefines = { 'globalThis.__exactVersion': JSON.stringify(version.version), 'globalThis.__exactBuildNumber': JSON.stringify(version.buildNumber),
  'globalThis.__exactInputDrain': dueInput };
if (how !== 'none' || markdownReaders) {
  const b = await rolldown({ input: resolve(gen, 'main-server.js'),
    transform: { ...bundleOptions.transform, define: { ...bundleOptions.transform.define, ...runtimeDefines, 'globalThis.__exactRender': 'true', 'import.meta.url': 'globalThis.__exactEntryUrl' } },
    plugins: scopedPlugins(), logLevel: 'warn', onLog });
  try { await b.write({ file: resolve(gen, 'server.js'), format: 'iife', codeSplitting: false, ...(production ? { minify: true, comments: false } : {}) }); }
  finally { await b.close(); }
}
// Bundle the page's module and its chunks with Rolldown. Its minifier
// reduced sampled entry chunks by 6–10% after brotli compared with Bun;
// these are bytes downloaded before the runtime starts.
const preloadModules = [];
{
  const b = await rolldown({ input: resolve(gen, 'main.js'),  transform: { ...bundleOptions.transform, define: { ...bundleOptions.transform.define, ...runtimeDefines, 'globalThis.__exactRender': 'false' } },
    plugins: [...scopedPlugins(), ...(args.includes('--inline') ? [inlineScript()] : [])], logLevel: 'warn', onLog });
  // The entry leads with V8's explicit compile hint (LLP 1071 §7, generated
  // code at scale): Chrome compiles every function in it eagerly, and a
  // module it fetches (not `--inline`'s) as it streams in, on a background
  // thread, instead of on the main thread at each function's first call.
  // A large mount calls most of those functions. Eager compilation trades
  // more heap for less work during that mount; other browsers read a comment.
  const built = await b.write({ dir: out, format: 'esm', minify: true, comments: false, entryFileNames: 'app.js', chunkFileNames: '[name]-[hash].js',
    postBanner: (chunk) => chunk.isEntry ? '//# allFunctionsCalledOnLoad' : undefined });
  preloadModules.push(...built.output.filter(file => file.type === 'chunk').map(file => file.fileName));

  const entry = built.output.find(file => file.type === 'chunk' && file.isEntry);
  // Interaction-activated documents omit the head's preloads. Starting their
  // runtime prepares the same chunks without executing them.
  const deferred = preloadModules.filter(name => name !== entry.fileName);
  if (deferred.length) writeFileSync(resolve(out, entry.fileName), entry.code + `
{
  const prepared = new Set([...document.querySelectorAll('link[rel="modulepreload"]')].map(link => link.href));
  for (const name of ${JSON.stringify(deferred)}) {
    const href = new URL(name, ${args.includes('--inline') ? 'document.baseURI' : 'import.meta.url'}).href;
    if (!prepared.has(href)) document.head.append(Object.assign(document.createElement('link'), { rel: 'modulepreload', href }));
  }
}
`);
  // The entry's bytes by source module, as Rolldown rendered them before minification (shares, not a ledger), for
  // LLP 1047.002 D5: which runtime modules the app's plan reaches.
  const moduleName = (id) => { const name = relative(gen, id); return name.startsWith('..') ? basename(id) : name; };
  writeFileSync(resolve(gen, 'modules.json'), JSON.stringify(Object.fromEntries(Object.entries(entry.modules).map(([id, m]) => [moduleName(id), m.renderedLength]).filter(([, n]) => n > 0).sort((a, b) => b[1] - a[1]))));
  await b.close();
}

// The web host's base stylesheet, as its build writes it (comments out).
// Whitespace before a `:` stays: in a selector it is a descendant's pseudo-class.
// In the build's look (LLP 1115.000 D4 part B; host/web/look.mjs): the shell's own sheet, or the neutral one after it.
// A fixed `userInterfaceStyle` is the root's `color-scheme` there, and the head's meta below.
const shell = withInterfaceStyle(withLook(readFileSync(resolve(root, 'host/web/index.html'), 'utf8')), interfaceStyle(manifest));
const base = shell.match(/<style>([\s\S]*?)<\/style>/)[1]
  .replace(/\/\*[\s\S]*?\*\//g, '').replace(/\s*\n\s*/g, '').replace(/\s*([{};,>])\s*/g, '$1').replace(/:\s+/g, ':').replace(/;}/g, '}');
const attr = (t) => String(t).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/"/g, '&quot;');
// The manifest's favicons and Apple touch icon, else the shell's default favicon (LLP 1163 D7).
const icon = webIconLinks(manifest, assetRoot, shell.match(/<link rel="icon"[^>]*>/)[0]);
const css = readFileSync(resolve(gen, 'app.css'), 'utf8');
const viewport = existsSync(resolve(gen, 'viewport.txt')) ? readFileSync(resolve(gen, 'viewport.txt'), 'utf8') : 'width=device-width, initial-scale=1';
// Declared fonts: a preload each, from the head (LLP 1019; the faces are in app.css).
const fonts = existsSync(resolve(gen, 'preloads.html')) ? readFileSync(resolve(gen, 'preloads.html'), 'utf8') : '';
// modulepreload fills the document's module map without evaluating the pieces
// that import() activates later, even when HTTP caching is disabled.
const preloads = fonts + preloadModules.filter(f => !args.includes('--inline') || f !== 'app.js')
  .map(f => `<link rel="modulepreload" href="./${f}">\n`).join('');
// A rendered page carries only the rules its document can match (page-style.mjs, LLP 1048.007 D4); the runtime adds
// the whole sheet before its first render (main.js), from style.css.
writeFileSync(resolve(out, 'style.css'), base + css);
writeFileSync(resolve(gen, 'page-style.json'), JSON.stringify(analyze(base + css)));
// The app's part of the render server's CSP (LLP 1048.000 D11), which it reads at start.
const cspFile = webCspFile(manifest);
if (cspFile) writeFileSync(resolve(gen, 'csp.json'), cspFile);
if (manifest.audio_session) cpSync(resolve(root, 'host/web/audio-session.js'), resolve(out, 'audio-session.js'));
const releaseLinks = production
  ? [...(saved?.alternates ?? []), '<link rel="manifest" href="./manifest.json">', ...webThemeColors(manifest)]
    .map(link => link + '\n').join('')
  : '';
// app.json's `host.web.head` goes after the sheet, where no search for the shell's places (its sheet, preloads and
// title) can find a tag in an entry's text; every page composed over the shell keeps it (LLP 1048.000 D3).
writeFileSync(resolve(out, 'index.html'), `<!doctype html>
<html lang="${attr(webManifest.lang)}">
<meta charset="utf-8">
<base href="/">
<title>${attr(manifest.name)}</title>
<meta name="viewport" content="${viewport}">
${releaseLinks}${colorSchemeMeta(interfaceStyle(manifest))}${icon}
${preloads}<style>${base}${css}</style>
${webHead(manifest)}<div id="exact-root"${manifest.audio_session ? ` data-audio-session="${manifest.audio_session}"` : ''}></div>
${webAudioSession(manifest)}${args.includes('--inline') ? `<script type="module">${readFileSync(resolve(out, 'app.js'), 'utf8')}</script>` : '<script type="module" src="./app.js"></script>'}
`);
if (production && saved) {
  if (replanned && existsSync(resolve(saved.bake, 'exact.json'))) {
    const envelope = JSON.parse(readFileSync(resolve(saved.bake, 'exact.json'), 'utf8'));
    envelope.plan = { ...envelope.plan, sha256: createHash('sha256').update(runtimePlan).digest('hex'), bytes: runtimePlan.length };
    writeFileSync(resolve(saved.bake, 'exact.json'), JSON.stringify(envelope) + '\n');
  }
  moveSavedBake(saved.bake, out);
}
if (captured) rmSync(captured, { recursive: true });
// The web's auth callback page (host/web/build.mjs does the same for the wasm target).
if (auth) {
  mkdirSync(resolve(out, '.exact/auth'), { recursive: true });
  cpSync(resolve(root, 'host/web/auth-callback.html'), resolve(out, '.exact/auth/callback'));
  cpSync(resolve(root, 'host/web/auth-callback.js'), resolve(out, '.exact/auth/callback.js'));
  const { authClientMetadata } = await import('../../tools/browser/app.mjs');
  const callbacks = tsGrantSet.entries.map(([, source]) => source).filter(l => l.startsWith('auth.callback ')).map(l => trimGrant(l.slice(14)));
  const docs = authClientMetadata({ origin: manifest.app?.origin ?? null, displayName: manifest.app?.name ?? manifest.name, manifest }, callbacks);
  for (const [name, doc] of Object.entries(docs)) writeFileSync(resolve(out, `.exact/auth/${name}.json`), JSON.stringify(doc, null, 2) + '\n');
}
// The leaf modules the plan uses, built at once: Markdown's pieces, the
// motion engine (host/web-js/motion), the Markdown editor's rules
// (exact-markdown-editor) and the exclusions walker (exact-textflow's
// `textflow-web`), each beside its chunk.
await Promise.all(leaves.map(async ([, build, name]) => cpSync(await build(), resolve(out, name)))).catch(rustMissing);
// The app's GPU module (LLP 1009 D2), built here as the wasm target's build
// makes it, with the web host's glue: a loaded capability.
// Built again only when something a module was built from changed (Cargo's
// dep-info, module.mjs `fresh`): the bindings and wasm-opt with it.
const literalModuleURLs = code => [...code.matchAll(/new\s+URL\(\s*['"]([^'":/#][^'"]*)['"]\s*,\s*import\.meta\.url\s*\)/g)].map(match => match[1]);
const moduleImports = code => new Bun.Transpiler({ loader: 'js' }).scanImports(code).map(entry => entry.path).filter(path => path.startsWith('.'));
const publicDependency = (from, specifier) => posix.resolve('/', posix.dirname(from), specifier).slice(1);
async function copyLazyModules(roots) {
  const { webHostFiles } = await import('../../tools/browser/app.mjs');
  // These modules were built for this JS runtime and have already passed its
  // production gate. The wasm inventory belongs to a different build.
  const inventory = { ...webHostFiles(),
    'navigation.js': resolve(gen, 'navigation.js'),
    'grant-admission.js': resolve(gen, 'grant-admission.js'),
    'grant-network.js': resolve(gen, 'grant-network.js'),
  }, queue = roots.map(name => ({ name, source: inventory[name] })), copied = new Set();
  while (queue.length) {
    const { name, source } = queue.shift();
    if (copied.has(name)) continue;
    copied.add(name);
    if (!source) {
      if (!existsSync(resolve(out, name))) throw new Error(`lazy module dependency ${name} has no build source`);
      continue;
    }
    const from = resolve(root, source), code = name.endsWith('.js') || name.endsWith('.mjs') ? readFileSync(from, 'utf8') : null;
    mkdirSync(dirname(resolve(out, name)), { recursive: true });
    // The adapters' own storage-environment.js names the app's development store, as the page's chunk does (above).
    const scoped = code == null || within(from, gen) ? code
      : production ? gateAgent(code, name) : developmentStore(code, realpathSync(appDir));
    if (scoped !== code) writeFileSync(resolve(out, name), scoped);
    else cpSync(from, resolve(out, name));
    if (code != null) for (const specifier of [...moduleImports(code), ...literalModuleURLs(code)]) {
      const dependency = publicDependency(name, specifier);
      if (dependency.startsWith('..')) throw new Error(`${name}: lazy dependency leaves the build root: ${specifier}`);
      const sibling = resolve(dirname(from), specifier);
      queue.push({ name: dependency, source: inventory[dependency] ?? (existsSync(sibling) ? sibling : null) });
    }
  }
}


if (pageModules && devReload) {
  const modules = resolve(out, 'modules');
  // The artifact may import helpers or load data at stable URLs. Hash the copied tree the page loads.
  const files = [];
  const visit = dir => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const file = resolve(dir, entry.name);
      if (entry.isDirectory()) visit(file);
      else files.push([relative(modules, file).split(sep).join('/'), createHash('sha256').update(readFileSync(file)).digest('hex')]);
    }
  };
  visit(modules);
  devLogic.push(['native', createHash('sha256').update(JSON.stringify(files.sort(([a], [b]) => a.localeCompare(b)))).digest('hex')]);
}
// Launch modules' web services, which marks.js imports after startup.
for (const m of launchWeb) cpSync(m.web, resolve(out, 'launch', m.name, 'service.js'));
if (!production || !saved?.assets) {
  copyPublicTreeIfPresent(resolve(appDir, 'assets'), resolve(out, 'assets'));
  copyPublicTreeIfPresent(resolve(appDir, 'deck'), resolve(out, 'deck'));
}
if (devReload) writeFileSync(resolve(out, '.exact-dev-logic.json'), JSON.stringify({ version: 1, modules: devLogic.sort(([a], [b]) => a.localeCompare(b)) }) + '\n');
// The web host's own picker and storage adapters beside the page, fetched on
// first use (files.js; a source's `storage`, ts-data.js and rust-data.js; an
// `app:/` image's file, symbols.js, or media element's, media.js; a module
// implementation's files, modules.js; a module view's `app:/` file, native.js):
// what host/web/build.mjs ships.
const extensionFiles = Object.keys(moduleFlag.extensions).length > 0;
const storageGrants = tsGrantSet.entries.some(([, , grant]) => ['fs-read', 'fs-write', 'sqlite-open'].includes(grant?.[0]));
if (files || moduleStorage || extensionFiles || pageModules || storageGrants) {
  const seeds = [resolve(gen, 'symbols.js'), files && resolve(gen, 'files.js'), (moduleStorage || storageGrants) && resolve(gen, 'admission.js'), storageGrants && resolve(gen, 'ts-data.js'),
    extensionFiles && resolve(gen, 'modules.js'), (pageModules || extensionFiles) && resolve(gen, 'native.js')].filter(Boolean);
  const roots = seeds.flatMap(seed => literalModuleURLs(readFileSync(seed, 'utf8'))).map(specifier => specifier.replace(/^\.\//, ''));
  await copyLazyModules(roots);
}
// The plan beside the pages: a render server (either renderer) reads it. It is the compiler's,
// never `--plan`'s raw input, whose baked account answers the compiler cleared.
writeFileSync(resolve(out, 'app.plan'), runtimePlan);
const replayAdmission = resolve(gen, 'app.plan.admission.json');
const admissionBytes = readFileSync(replayAdmission);
rmSync(replayAdmission);
writeFileSync(resolve(out, 'app.version.json'), JSON.stringify(version) + '\n');
// A development build's source map for that plan, for the agent driver only
// (LLP 1012.001.000 D6): never in a production build, never a stale one.
rmSync(resolve(out, 'app.plan.map.json'), { force: true });
if (!production && !opt('--plan') && existsSync(resolve(gen, 'app.plan.map.json'))) cpSync(resolve(gen, 'app.plan.map.json'), resolve(out, 'app.plan.map.json'));
// Pages at build (LLP 1048.000): `--render rust` (the default where the app
// has one) runs the app's native render entry (`<app>-render`, exact_render)
// over this shell; `--render js` runs this runtime under Bun (render.mjs).
// Either page adopts. `--render none` renders nothing: the dev loop's, where
// every route is the shell and the page builds itself (a render entry
// rebuilds on every Contract edit, since its crate bakes the plan).
const pages = JSON.parse(readFileSync(resolve(gen, 'pages.json'), 'utf8'));
// The shell, before a rendered home page replaces index.html: what a host
// serves for a route with no page of its own, and what a page is composed
// over (a render server's, too). And the route table a host serves by
// (LLP 1153 D3: host/web/serve.mjs `buildTreeFile` applies it).
cpSync(resolve(out, 'index.html'), resolve(out, 'shell.html'));
const routes = planRouteTable(runtimePlan).map(({ name, pattern, render, notfound }) => ({ name, pattern, render, notfound }));
writeFileSync(resolve(out, 'routes.json'), JSON.stringify({ routes }, null, 2) + '\n');
// Compile known reader text even when the development build emits only a shell.
if (markdownReaders) {
  const { markdownAt, renderer } = await import('./render.mjs');
  const prepared = await renderer(out, { closed: true }).markdown();
  if (prepared.length) {
    const data = JSON.stringify(prepared).replace(/</g, '\\u003c');
    const tag = `<script type="application/vnd.exact.markdown">${data}</script>`;
    // Before the shell's own entry, not the first module script: a head entry may be one, or a script's text spell one.
    for (const file of ['index.html', 'shell.html']) {
      const path = resolve(out, file), html = readFileSync(path, 'utf8'), at = markdownAt(html);
      if (at >= 0) writeFileSync(path, html.slice(0, at) + tag + html.slice(at));
    }
    console.log(`${app}: ${prepared.length} Markdown sources compiled`);
  }
}
if (pages.length && how === 'js') {
  const r = spawnSync('bun', [resolve(here, 'render.mjs'), out, '--build'], { cwd: root, stdio: 'inherit' });
  if (r.status !== 0) process.exit(1);
} else if (how !== 'none' && routes.length) {
  writeCrawlerFiles(out, [], null, routes); // robots.txt alone: no page made at build to list
}
if (production) {
  // The bundle carries the implementations. Source locations and linker inputs serve the build.
  rmSync(resolve(gen, 'app.plan.map.json'), { force: true });
  rmSync(resolve(gen, 'app.contract.d.ts'), { force: true });
  // The compiler has exited and this candidate has no other writer.
  for (const name of readdirSync(gen)) {
    if (name.startsWith('.') && name.endsWith('.exact-publication.lock')) rmSync(resolve(gen, name));
  }
  for (const stub of bindingStubs) rmSync(stub);
}
const size = statSync(resolve(out, 'app.js')).size;
privateRecord = storeAdmission(resolve(out, 'app.plan'), admissionBytes, saved?.entries ?? {}, {
  app: { id: manifest.app.id, name: manifest.app.name }, sha256: appManifestDigest({ manifest }),
});
chmodSync(out, 0o755);
replaceBuild(out, dist);
published = true;
console.log(`${dist}: app.js ${size} B, built`);
