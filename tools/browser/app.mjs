import { webHostFiles } from "../../host/web-js/glue.mjs";

export { webHostFiles } from '../../host/web-js/glue.mjs';

import { spawnSync } from "node:child_process";

import { createHash } from "node:crypto";

import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";

import { basename, delimiter, dirname, relative, resolve, sep } from "node:path";

import { homedir } from "node:os";

import { fileURLToPath } from "node:url";

import { installedModules } from "./filesystem.mjs";

import { installedFileDependencies } from "./file-dependencies.mjs";

import { WEB_TOOLCHAIN, WEB_STD, WEB_SIZE, WEB_RUSTFLAGS, webToolchainEnv, cargoEnvironment, authoredWorkspace, cargoOnPath, targetRustflags } from "./cargo-check.mjs";

export { WEB_TOOLCHAIN, WEB_STD, WEB_SIZE, webToolchainEnv, cargoEnvironment, cargoOnPath } from './cargo-check.mjs';

import { shareTargetProblems, webShareTarget } from "./share-target.mjs";

export function shaderWatchRoots(app) {
  if (app.manifest?.gpu) throw new Error('GPU shader tooling is unavailable; remove the GPU declaration to build this target.');
  return [];
}

export function gpuModules(manifest) {
  if (manifest.gpu) throw new Error('GPU modules are unavailable; remove the GPU declaration to build this target.');
  return [];
}

/** The root workspace's `[profile.*]` tables, for a build of an app outside it
 * (LLP 1036.001 D1): passed as `--config` so nothing is copied and nothing can
 * drift. Cargo ranks config above a manifest, so an app's own copy is
 * overridden. Empty for the root. */
export function injectedProfiles(app, workspace = app.workspace) {
  if (resolve(workspace) === ROOT) return [];
  const profiles = Bun.TOML.parse(readFileSync(resolve(ROOT, 'Cargo.toml'), 'utf8')).profile ?? {};
  const value = v => typeof v === 'string' ? JSON.stringify(v) : String(v);
  const key = k => /^[A-Za-z0-9_-]+$/.test(k) ? k : JSON.stringify(k);
  const flags = [];
  const walk = (path, table) => {
    for (const [k, v] of Object.entries(table)) {
      if (v && typeof v === 'object' && !Array.isArray(v)) walk([...path, key(k)], v);
      else flags.push('--config', `${path.join('.')}.${key(k)}=${value(v)}`);
    }
  };
  for (const [name, table] of Object.entries(profiles)) walk(['profile', key(name)], table);
  return flags;
}

/** The root's crates.io patches as they must appear in an outside workspace
 * at `from`: each vendored crate, by a path relative to it. Two copies of taffy
 * or cosmic-text in one build fail far from the cause, so `exact new` writes
 * these and every run checks them (LLP 1036.001 D2). */
export function patchLines(from, path = pathFrom) {
  const root = Bun.TOML.parse(readFileSync(resolve(ROOT, 'Cargo.toml'), 'utf8'));
  return Object.entries(root.patch?.['crates-io'] ?? {}).map(([name, spec]) =>
    `${name} = { path = ${JSON.stringify(path(from, resolve(ROOT, spec.path)))} }`);
}

/** How an outside workspace at `from` names a path in this checkout: relative, with `/`
 * (Windows reads it; a Mac can't read the app's `..\\exact2`), when the two share a directory
 * below the root (a checkout beside the app moves with it), absolute when they share nothing,
 * where a relative path would climb to / and break once either moved. `from` must exist;
 * both are resolved through symlinks (macOS's /tmp is one). */
export function pathFrom(from, to) {
  const [a, b] = [realpathSync(from), existsSync(to) ? realpathSync(to) : resolve(to)];
  const shared = a.split('/')[1] === b.split('/')[1] && a.split('/')[1] !== '';
  return shared ? (relative(a, b) || '.').split(sep).join('/') : b;
}

export const hatchWords = (manifest, platform, h = manifest?.hatches ?? []) => (Array.isArray(h) ? [...h] : Object.keys(h).filter(w => h[w].includes(platform))).sort();

const ROOT = resolve(fileURLToPath(new URL('../..', import.meta.url)));

/** Source paths inside Rust artifacts (panic locations) name no machine: the
 * toolchain's sources as std's own rlibs do (`/rustc/<commit>`), Cargo's
 * home as `cargo`, and the capture, checkout, app and target relatively, so
 * the bytes that hashes and signatures cover are the same on every machine
 * and in every checkout. Later prefixes win (rustc's rule). */
const rustcFacts = new Map();

export function rustRemapFlags(app, toolchain = null, env = process.env) {
  const cwd = app?.workspace ?? ROOT, key = `${cwd}\0${toolchain ?? env.RUSTUP_TOOLCHAIN ?? ''}`;
  const rustcEnv = toolchain ? { ...env, RUSTUP_TOOLCHAIN: toolchain } : env;
  const rustc = (...args) => spawnSync('rustc', args, { cwd, env: rustcEnv, encoding: 'utf8' }).stdout ?? '';
  if (!rustcFacts.has(key)) rustcFacts.set(key, { commit: /^commit-hash: (\S+)$/m.exec(rustc('-vV'))?.[1], sysroot: rustc('--print', 'sysroot').trim() });
  const { commit, sysroot } = rustcFacts.get(key);
  const pairs = [[resolve(env.CARGO_HOME ?? resolve(homedir(), '.cargo')), 'cargo']];
  if (sysroot && commit) pairs.push([resolve(sysroot, 'lib/rustlib/src/rust'), `/rustc/${commit}`]);
  if (env.EXACT_SOURCE_ROOT) pairs.push([resolve(env.EXACT_SOURCE_ROOT), 'source']);
  pairs.push([ROOT, '']);
  if (app && resolve(app.workspace) !== ROOT) pairs.push([resolve(app.workspace), '']);
  if (app) pairs.push([resolve(app.target), 'target']);
  return pairs.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
}

// Every web-profile wasm build shares these flags and one set of artifacts.
export function wasmRemapFlags(app, toolchain = null) {
  const flags = [...rustRemapFlags(app, toolchain),
    ...(toolchain === WEB_TOOLCHAIN ? WEB_RUSTFLAGS : [])];
  return targetRustflags('wasm32-unknown-unknown', flags, { cwd: app?.workspace ?? ROOT });
}

/** The AT Protocol client-metadata documents an app with auth sessions
 * serves beside its callback page (LLP 1069.006 D6):
 * one per `application_type`, since a document names one type and a `web`
 * client's redirect URIs are https only. `client-metadata.native` lists the
 * private-use schemes and claimed https callbacks, `client-metadata.web` the
 * origin's `/.exact/auth/callback`; each `client_id` is its own URL on the
 * manifest's origin. Nothing without an origin, or for a type with no
 * callback. The scope is the manifest's `auth.scope` (default `atproto`). */
export function authClientMetadata(app, callbacks) {
  if (!app.origin) return {};
  const origin = new URL(app.origin).origin, page = `${origin}/.exact/auth/callback`;
  const base = (type) => ({
    client_id: `${origin}/.exact/auth/client-metadata.${type}.json`, client_name: app.displayName, client_uri: origin,
    application_type: type, grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'],
    scope: app.manifest.auth?.scope ?? 'atproto', token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true,
  });
  const native = callbacks.filter((c) => !c.startsWith('http:') && c !== page);
  const web = callbacks.filter((c) => c === page);
  return Object.fromEntries([['client-metadata.native', native, 'native'], ['client-metadata.web', web, 'web']]
    .filter(([, uris]) => uris.length).map(([name, uris, type]) => [name, { ...base(type), redirect_uris: uris }]));
}

/** The checkout containing `dir` and its repository's common git directory. */
function checkoutOf(dir) {
  for (let at = dir; ; at = dirname(at)) {
    const git = resolve(at, '.git');
    if (existsSync(git)) {
      if (statSync(git).isDirectory()) return { top: at, common: realpathSync(git) };
      const own = resolve(at, /^gitdir: (.+)$/m.exec(readFileSync(git, 'utf8'))?.[1].trim() ?? '.');
      const common = existsSync(resolve(own, 'commondir')) ? resolve(own, readFileSync(resolve(own, 'commondir'), 'utf8').trim()) : own;
      return { top: at, common: existsSync(common) ? realpathSync(common) : common };
    }
    if (dirname(at) === at) return null;
  }
}

/** The web build's output directory: `EXACT_WEB_DIST` when set; for an app
 * selected by path or `EXACT_APP_DIR`, its own `target/web-dist` — a checkout's
 * `host/web/dist` is one slot every in-repo build writes (the checks rebuild
 * Caltrain into it), and an outside app served from it silently became
 * Caltrain; otherwise `host/web/dist`. */
export function webDist(app) {
  if (process.env.EXACT_WEB_DIST) return resolve(process.env.EXACT_WEB_DIST);
  if (app ? app.outside : process.env.EXACT_APP_DIR) return resolve((app ?? resolveApp()).target, 'web-dist');
  return resolve(ROOT, 'host/web/dist');
}

/** Refuse a target directory inside another checkout of the same repository:
 * worktrees sharing one target/ have failed with inputs that have no captured
 * source identity and with stale generated files. A private CARGO_TARGET_DIR
 * outside any checkout, or another repository's (an app consuming exact2 by
 * path), is fine. */
export function assertOwnTarget(target, workspace) {
  if (!existsSync(target)) return;
  const real = realpathSync(target), mine = checkoutOf(realpathSync(workspace)), theirs = checkoutOf(real);
  if (mine && theirs && theirs.common === mine.common && theirs.top !== mine.top) {
    throw new Error(`target directory ${target} resolves to ${real}, inside ${theirs.top}, another checkout of this repository. Give ${mine.top} its own target/ (remove the symlink), or set CARGO_TARGET_DIR to a directory outside every checkout.`);
  }
}

/** Platform-specific source folder; shared Apple modules remain valid for existing apps. */
export function moduleDirectory(dir, platform) {
  const own = resolve(dir, platform, 'modules');
  return existsSync(own) ? own : resolve(dir, 'modules', ['ios', 'macos', 'tvos'].includes(platform) ? 'apple' : platform);
}

/** The app `nameOrCrate` selects (`caltrain`, `caltrain-web`, …; or `EXACT_APP_DIR`): its directory, Cargo workspace,
 * target directory, crate identity (`appCrateName`), and manifest. */
export function resolveApp(nameOrCrate) {
  const path = nameOrCrate && /[\\/]|^\.\.?$/.test(String(nameOrCrate)) ? resolve(String(nameOrCrate)) : null;
  const outside = path ?? (process.env.EXACT_APP_DIR ? resolve(process.env.EXACT_APP_DIR) : null);
  const name = path ? basename(path) : String(nameOrCrate ?? (outside ? basename(outside) : 'caltrain')).replace(/-web$/, '');
  const dir = realpathSync(outside ?? resolve(ROOT, 'apps', name));
  if (!process.argv.includes('--plan') && !existsSync(resolve(dir, 'app.contract'))) throw new Error(`no app.contract at ${dir}; select an app directory with EXACT_APP_DIR`);
  installedModules();
  installedFileDependencies(dir);
  // A saved replay's icons are its release's, which the builder checks.
  const manifest = readManifest(dir, name, undefined, process.argv.includes('--plan') ? null : dir);
  if (manifest.game || manifest.gpu || existsSync(resolve(dir, 'gpu/Cargo.toml'))) throw new Error('The web JS build does not include GPU or game modules; remove their declarations to build this target.');
  const workspace = authoredWorkspace(dir) ?? ROOT;
  const target = resolve(process.env.CARGO_TARGET_DIR ?? resolve(workspace, 'target'));
  assertOwnTarget(target, workspace);
  const crate = kind => `${name}-${kind}`;
  const modulesFor = platform => {
    if (platform !== 'web') return { tags: manifest.modules ?? [], apple: [], frameworks: [], web: null };
    const folder = moduleDirectory(dir, 'web');
    return { tags: manifest.modules ?? [], web: existsSync(resolve(folder, 'index.js')) ? resolve(folder, 'index.js') : null };
  };
  return { name, selector: path ?? name, dir, target, workspace, crate, generated: false, outside: !!outside,
    rust: () => workspace, prepare: () => undefined, hasGpu: false, modulesFor,
    get modules() { return modulesFor('web'); },
    manifest, id: manifest.app.id, displayName: manifest.app.name, origin: manifest.app.origin ?? null,
    declared: existsSync(resolve(dir, 'app.json')) };
}

/** app.json's text as JSON. A byte-order mark, which some Windows editors write and JSON does not allow, is named
 * with its fix rather than left to the parser's "Unrecognized token". app-cli.mjs, which
 * copied SDKs carry alone, keeps its own copy. */
export function parseManifest(text) {
  if (text.charCodeAt(0) === 0xfeff) throw new Error('starts with a byte-order mark (U+FEFF), which JSON does not allow; save it as UTF-8 without a BOM');
  return JSON.parse(text);
}

/** JSON with each integer literal beyond 2^53 kept exact, as a BigInt read from its text, so a
 * schema bound such as u64's maximum is checked against the value written, not its nearest double. */
export const parseExactJson = text => JSON.parse(text, (_, value, context) =>
  Number.isInteger(value) && !Number.isSafeInteger(value) && /^-?\d+$/.test(context.source) ? BigInt(context.source) : value);

const manifestUtf8 = () => new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

/** Select and capture the authored or generated manifest for one build. */
export function captureManifest(dir) {
  const authored = resolve(dir, 'app.json');
  const generated = resolve(dir, '.shells/app.json');
  const read = path => {
    try { return readFileSync(path); }
    catch (error) {
      if (error.code === 'ENOENT') return null;
      throw new Error(`${path}: ${error.message}`);
    }
  };
  let path = authored, bytes = read(authored);
  let generatedFile = false;
  try { generatedFile = statSync(generated).isFile(); }
  catch { /* An unavailable generated file cannot be selected. */ }
  if (generatedFile) {
    const digest = bytes === null ? 'none' : createHash('sha256').update(bytes).digest('hex');
    let stamp;
    try {
      const record = read(resolve(dir, '.shells/app-source.sha256'));
      if (record) stamp = manifestUtf8().decode(record).replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
    } catch { /* An unreadable stamp cannot select the generated manifest. */ }
    if (stamp === digest) {
      path = generated;
      bytes = read(generated);
    }
  }
  return { path, bytes, generated: path === generated };
}

/** Validate the selected manifest, or use the app directory's defaults. `icons` is the directory
 * its icon files are read from, or null where the caller checks them against its own assets. */
export function readManifest(dir, name, { path, bytes } = captureManifest(dir), icons = dir) {
  const utf8 = manifestUtf8();
  if (bytes === null) return { name, app: { id: `com.exact.${name}`, name }, host: {}, deploy: {} };
  let parsed, exact;
  try { const text = utf8.decode(bytes); parsed = parseManifest(text); exact = parseExactJson(text); }
  catch (error) { throw new Error(`${path}: ${error.message}`); }
  const manifestSchema = schema();
  const authSchema = manifestSchema.properties.auth.oneOf.find(
    form => form.properties.kind?.enum.includes(parsed?.auth?.kind),
  );
  const selected = authSchema
    ? { ...manifestSchema, properties: { ...manifestSchema.properties, auth: authSchema } }
    : manifestSchema;
  const problems = validate(exact, selected, '', manifestSchema).filter(p => !/^host\.(ios|macos|android|linux|windows)[.:]/.test(p));
  if (authSchema) {
    for (const key of ['issuer', 'authorizationEndpoint', 'tokenEndpoint']) {
      const endpoint = parsed.auth[key];
      if (typeof endpoint === 'string' && !URL.canParse(endpoint)) {
        problems.push(`auth.${key}: use an absolute HTTPS URL or a loopback HTTP URL`);
      }
    }
  }
  if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
    problems.push(...webHeadProblems(parsed), ...webCspProblems(parsed), ...(icons ? appIconProblems(parsed, icons) : []), ...shareTargetProblems(parsed), ...protocolHandlerProblems(parsed));
  }
  if (problems.length) throw new Error(`${path} does not conform to tools/browser/app.schema.json:\n  ${problems.join('\n  ')}`);
  return { host: {}, deploy: {}, ...parsed, name: parsed.name ?? parsed.app.name, packages: packageSettings(parsed.packages) };
}

/** The list spelling supplies empty settings for each named package. */
function packageSettings(packages = {}) {
  return Array.isArray(packages) ? Object.fromEntries(packages.map(name => [name, {}])) : packages;
}

import { DOCUMENT_UTIS } from "./document-utis.mjs";

import { webCspProblems, webHeadProblems } from "./web-head.mjs";

import { appIconProblems, publishedIcons } from "./app-icons.mjs";

export { DOCUMENT_UTIS };

/** Whether a `protocol_handlers` scheme is the web's own: `http` and
 * `https` make a native app a web browser (LLP 1030 D2), and
 * no browser registers them (WHATWG HTML's protocol handler safelist). */
export const isWebScheme = (protocol) => ['http', 'https'].includes(protocol.toLowerCase());

function protocolHandlerProblems({ protocol_handlers, host }) {
  const handlers = Array.isArray(protocol_handlers) ? protocol_handlers : [];
  const valid = handlers.flatMap((handler, index) => typeof handler?.protocol === 'string' ? [{ ...handler, index }] : []);
  const web = valid.filter((h) => isWebScheme(h.protocol));
  const pair = web.length && (new Set(web.map((h) => h.protocol.toLowerCase())).size !== 2 || web.some((h) => h.url !== web[0].url || !h.distribution_only !== !web[0].distribution_only));
  const claimed = ['ios', 'macos'].flatMap((platform) => [host?.[platform]?.urlSchemes ?? []].flat().filter(s => typeof s === 'string' && isWebScheme(s)).map((s) => `host.${platform}.urlSchemes: ${s} is the web's own scheme; declare http and https together in protocol_handlers`));
  return [...claimed, ...valid.flatMap(({ protocol, index }, i) => valid.findIndex(h => h.protocol.toLowerCase() === protocol.toLowerCase()) === i ? [] : [`protocol_handlers[${index}].protocol: ${protocol} is declared more than once`]),
    ...(host?.ios?.webBrowser && web.length === 0 ? ['host.ios.webBrowser: declare http and https together in protocol_handlers'] : []),
    ...(pair ? ['protocol_handlers: http and https come together, with one url and one distribution_only: a web browser claims both'] : [])];
}

/** The W3C keys of `app.json`, as the web builds write `manifest.json`
 * (LLP 1030 D2/D10; 1030.000 D7). A browser opens files only, so
 * `inode/directory` (the Apple bake's word for a folder) goes, and it
 * registers neither `http` nor `https`, so those handlers go too.
 * `color_scheme_dark` keeps only the W3C draft's members, and with the app's
 * `dir` each icon gets the `sizes` and `type` of its file (LLP 1163 D2). */
export function webAppManifest(manifest, name, notes = [], dir = null) {
  const keys = ['name', 'short_name', 'description', 'id', 'start_url', 'display', 'display_override', 'theme_color', 'background_color', 'icons', 'lang', 'orientation', 'file_handlers', 'protocol_handlers', 'launch_handler', 'shortcuts', 'categories'];
  const web = Object.fromEntries(keys.filter((k) => manifest[k] !== undefined).map((k) => [k, manifest[k]]));
  if (web.file_handlers) web.file_handlers = web.file_handlers.filter((h) => !Object.keys(h.accept ?? {}).includes('inode/directory'));
  if (web.protocol_handlers) web.protocol_handlers = web.protocol_handlers.filter((h) => !isWebScheme(h.protocol));
  // A shortcut's `apple` and `android` words are the native bakes' (LLP 1133.023 D11).
  if (web.shortcuts) web.shortcuts = web.shortcuts.map(({ apple, android, ...item }) => item);
  if (manifest.share_target) web.share_target = webShareTarget(manifest.share_target, notes);
  const { icons: _, ...dark } = manifest.color_scheme_dark ?? {};
  if (Object.keys(dark).length) web.color_scheme_dark = dark;
  if (dir && web.icons) web.icons = publishedIcons(web.icons, dir);
  for (const key of ['file_handlers', 'protocol_handlers', 'shortcuts']) if (!web[key]?.length) delete web[key];
  web.name ??= name;
  web.start_url ??= '/';
  // The document's language (`<html lang>`, WCAG 3.1.1). Every app here is in
  // English, so an app that declares none is `en`.
  web.lang ??= 'en';
  return web;
}

let cachedSchema = null;

function schema() {
  return cachedSchema ??= parseExactJson(readFileSync(resolve(ROOT, 'tools/browser/app.schema.json'), 'utf8'));
}

const show = value => JSON.stringify(value, (_, member) => typeof member === 'bigint' ? `${member}` : member);

/** The subset of JSON Schema the manifest's schema uses — type, required, properties, additionalProperties, items, minItems, enum, pattern, minLength, oneOf, $ref into $defs — checked by hand so the reader needs no dependency. Every problem in one pass. */
export function validate(value, node, at, root) {
  const problems = [];
  const where = at || '(root)';
  if (node.$ref) {
    const target = node.$ref.replace(/^#\//, '').split('/').reduce((o, k) => o?.[k], root);
    if (!target) return [`${where}: schema reference ${node.$ref} does not resolve`];
    return validate(value, target, at, root);
  }
  for (const [forms, exactlyOne] of [[node.oneOf, true], [node.anyOf, false]]) {
    if (!forms) continue;
    const matches = forms.map(alt => validate(value, alt, at, root)).filter(errors => errors.length === 0);
    if (!matches.length || (exactlyOne && matches.length !== 1)) problems.push(`${where}: use a value allowed by the manifest schema`);
    return problems;
  }
  if (node.not && !validate(value, node.not, at, root).length) problems.push(`${where}: use a value allowed by the manifest schema`);
  if (Object.hasOwn(node, 'const') && node.const !== value) problems.push(`${where}: expected ${JSON.stringify(node.const)}`);
  const types = node.type ? [].concat(node.type) : null;
  // A BigInt is an integer parseExactJson kept exact.
  const actual = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value === 'bigint' ? 'number' : typeof value;
  if (types && !types.includes(actual) && !(types.includes('integer') && (Number.isInteger(value) || typeof value === 'bigint'))) { problems.push(`${where}: expected ${types.join(' or ')}, got ${actual}`); return problems; }
  if (node.enum && !node.enum.includes(value)) problems.push(`${where}: ${show(value)} is not one of ${node.enum.map(show).join(', ')}`);
  if (typeof value === 'string') {
    if (node.minLength != null && Array.from(value).length < node.minLength) problems.push(`${where}: shorter than ${node.minLength}`);
    if (node.pattern && !new RegExp(node.pattern).test(value)) problems.push(`${where}: ${JSON.stringify(value)} does not match ${node.pattern}${node['x-hint'] ? `: ${node['x-hint']}` : ''}`);
  }
  if (actual === 'number' && ((typeof value === 'number' && !Number.isFinite(value)) || (node.minimum != null && value < node.minimum) || (node.exclusiveMinimum != null && value <= node.exclusiveMinimum) || (node.maximum != null && value > node.maximum))) problems.push(`${where}: outside the allowed numeric range`);
  if (actual === 'array' && node.minItems != null && value.length < node.minItems) problems.push(`${where}: fewer than ${node.minItems} items`);
  if (actual === 'array' && node.maxItems != null && value.length > node.maxItems) problems.push(`${where}: more than ${node.maxItems} items`);
  if (actual === 'array' && node.uniqueItems) value.forEach((v, i) => {
    if (value.slice(0, i).some(item => show(item) === show(v))) problems.push(`${at}[${i}]: remove duplicate ${show(v)}`);
  });
  if (actual === 'array' && node.items) value.forEach((v, i) => problems.push(...validate(v, node.items, `${at}[${i}]`, root)));
  if (actual === 'object') {
    if (node.maxProperties != null && Object.keys(value).length > node.maxProperties) problems.push(`${where}.${Object.keys(value)[node.maxProperties]}.name: at most ${node.maxProperties} entries`); if (node.propertyNames) for (const key of Object.keys(value)) problems.push(...validate(key, node.propertyNames, `${at}.${key}.name`, root));
    for (const key of node.required ?? []) if (!Object.hasOwn(value, key)) problems.push(`${where}: missing required ${JSON.stringify(key)}`);
    for (const [key, v] of Object.entries(value)) {
      // Own members only: `constructor` is no schema's property.
      const sub = node.properties && Object.hasOwn(node.properties, key) ? node.properties[key] : undefined;
      const path = at ? `${at}.${key}` : key;
      if (sub) problems.push(...validate(v, sub, path, root));
      else if (node.additionalProperties && typeof node.additionalProperties === 'object') problems.push(...validate(v, node.additionalProperties, path, root));
      else if (node.additionalProperties === false) problems.push(`${path}: not a known key`);
    }
  }
  return problems;
}

// rust-toolchain.toml pins the toolchain; an ambient RUSTUP_TOOLCHAIN (`mise exec`
// exports `stable`) would override it with one that lacks the wasm target, and
// Cargo's error names neither. Partial fixture copies carry no toolchain file.
export const PINNED_RUST = existsSync(resolve(ROOT, 'rust-toolchain.toml'))
  ? /^channel\s*=\s*"([^"]+)"/m.exec(readFileSync(resolve(ROOT, 'rust-toolchain.toml'), 'utf8'))?.[1] : null;

let ignoredToolchain = null;

/** Developer entrypoints explicitly bake unsigned-update permission. Direct Cargo/contract bakes default to production; release callers can select it here too.
 * The Rust build scripts spawn `bun`: the one that ran this script's version check leads the child's PATH. */
export function developmentBuildEnv() {
  const env = cargoEnvironment({ ...process.env, EXACT_UPDATE_TRUST: process.env.EXACT_UPDATE_TRUST ?? 'development' });
  const toolchain = env.RUSTUP_TOOLCHAIN;
  if (toolchain && PINNED_RUST && toolchain !== PINNED_RUST && !toolchain.startsWith(`${PINNED_RUST}-`)) {
    if (ignoredToolchain !== toolchain) process.stderr.write(`ignoring RUSTUP_TOOLCHAIN=${toolchain}: rust-toolchain.toml pins ${PINNED_RUST}\n`);
    ignoredToolchain = toolchain;
    delete env.RUSTUP_TOOLCHAIN;
  }
  // process.env looks up Windows names case-insensitively; spreading it into a
  // plain object does not. Preserve Path and emit only one spelling for children.
  const path = env.PATH ?? Object.entries(env).find(([key]) => key.toLowerCase() === 'path')?.[1] ?? '';
  for (const key of Object.keys(env)) if (key !== 'PATH' && key.toLowerCase() === 'path') delete env[key];
  if (process.versions.bun) env.BUN = process.execPath;
  env.PATH = [...(process.versions.bun ? [dirname(process.execPath)] : []), ...path.split(delimiter).filter(Boolean)].join(delimiter);
  return env;
}

/** What an app's bake watches besides its sources (its asset roots that exist, whether a backend origin is chosen, which of the settings files `.env.local` and `.env` exist); unset, a missing one stays an input where the app holds its build output, and every build reruns the script and relinks (bake/src/receipt/watch.rs). Every baking build passes it. `app`: its `dir`, `manifest`. */
export const bakeWatchEnv = app => ({ EXACT_ASSET_ROOTS: ['assets', 'deck'].filter(root => existsSync(resolve(app.dir, root))).join(','), EXACT_BACKEND_SELECTION: existsSync(resolve(app.dir, '.exact/backend-origin')) ? 'present' : 'absent', EXACT_ENV_FILES: ['.env.local', '.env'].filter(file => existsSync(resolve(app.dir, file))).join(',') });
