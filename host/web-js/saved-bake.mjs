import { createHash } from 'node:crypto';
import { closeSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, resolve } from 'node:path';
import { withReadLock } from '../web/build-lock.mjs';
import { generationAdmissionPath as privatePlanInput, publicationRoot } from '../web/beside.mjs';
import { copyPublicTreeIfPresent, copyStaticTreeIfPresent, readStaticCandidate } from '../web/serve.mjs';
import { fileCard, readAssetIndex } from '../../tools/browser/artifact-record.mjs';

function readOptional(root, name) {
  try { return readStaticCandidate(root, name); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
}

function verify(card, bytes, label) {
  fileCard(card, label);
  if (card.bytes !== bytes.length || card.sha256 !== createHash('sha256').update(bytes).digest('hex')) {
    throw new Error('saved bake ' + label + ' does not match the captured bytes; rebuild the bake');
  }
}

export { privatePlanInput };

const legacyAdmission = '.exact-build-inputs/admission.json';

function packageDeclaration(record) {
  if (!record || Object.hasOwn(record, 'exact') || Object.hasOwn(record, 'plan')) return false;
  return (['interface', 'implementation', 'module-schema'].includes(record.kind) && typeof record.name === 'string')
    || (record.kind === 'implementation' && typeof record.implements === 'string');
}

export function storeAdmission(plan, primary, entries, manifest) {
  const bytes = JSON.stringify({ primary: JSON.parse(primary), entries, manifest });
  const sidecar = privatePlanInput(plan);
  const file = openSync(sidecar, 'wx', 0o600);
  try {
    try { writeFileSync(file, bytes); } finally { closeSync(file); }
  } catch (error) {
    rmSync(sidecar, { force: true });
    throw error;
  }
  return sidecar;
}

export function readAdmission(plan) {
  const path = privatePlanInput(plan);
  const bytes = readOptional(dirname(path), basename(path));
  return bytes && JSON.parse(bytes);
}

function withPlanPublication(path, fn) {
  const stage = resolve(dirname(path), `.${basename(path)}.exact-publication`);
  // The reader can open an existing lock on a read-only volume. Without one,
  // the compiler still verifies the copied sidecar against the copied plan.
  return withReadLock(stage + '.lock', () => {
    if (lstatSync(resolve(stage, 'ready'), { throwIfNoEntry: false })) {
      throw new Error(`${path}: plan publication was interrupted; retry the original build to recover it`);
    }
    return fn();
  }, { waitMs: 0 });
}

export function captureSavedBake(path, stage, options) {
  const root = dirname(path), planName = basename(path), base = publicationRoot(root), lock = base + '.lock';
  const inspect = file => lstatSync(file, { throwIfNoEntry: false });
  // An envelope or a web receipt identifies the directory protocol. A direct
  // JS publication can supply its generation's private record instead.
  const isBake = dir => {
    if (!inspect(dir)?.isDirectory()) return false;
    const plan = resolve(dir, 'app.plan');
    if (inspect(plan)?.isFile() && (inspect(privatePlanInput(plan))?.isFile()
      || inspect(resolve(dir, legacyAdmission))?.isFile())) return true;
    const marker = name => {
      if (!inspect(resolve(dir, name))?.isFile()) return null;
      const bytes = readOptional(dir, name);
      try { return JSON.parse(bytes); } catch { return null; }
    };
    const receipt = marker('.exact-build.json');
    if (receipt?.exactBuild === 1 && ['js', 'wasm'].includes(receipt.target)) return true;
    // A package's own declaration beside a standalone plan is no envelope.
    return inspect(plan)?.isFile() && !!inspect(resolve(dir, 'exact.json')) && !packageDeclaration(marker('exact.json'));
  };
  const recognized = planName === 'app.plan' && (isBake(root) || (root === base && isBake(root + '.previous')));
  const captureInputs = () => {
    const rust = options.captureManifest?.();
    return capture(root, planName, stage, { release: options.release, rust, icons: options.icons?.() ?? [] }, recognized);
  };
  if (!recognized) return withPlanPublication(path, captureInputs);
  if (!inspect(lock)?.isFile()) return withPlanPublication(path, captureInputs);
  const owner = readFileSync(lock, 'utf8');
  const take = () => withPlanPublication(path, captureInputs);
  return /^(?:[1-9][0-9]*)?$/.test(owner) ? withReadLock(lock, take) : take();
}

function capture(root, planName, stage, { release, rust, icons }, recognized) {
  const before = lstatSync(root, { bigint: true });
  const plan = readStaticCandidate(root, planName);
  const record = recognized ? readOptional(root, 'exact.json') : undefined;
  let envelope;
  if (record) {
    const document = JSON.parse(record);
    if (!packageDeclaration(document)) envelope = document;
  }
  if (envelope !== undefined) {
    verify(envelope?.plan, plan, 'plan digest');
    if (envelope.plan.url !== './app.plan') throw new Error('saved bake plan must name ./app.plan; rebuild the bake');
  }
  const sidecar = planName + '.admission.json';
  const published = recognized ? readAdmission(resolve(root, planName)) : undefined;
  const admission = published ? JSON.stringify(published.primary)
    : (recognized ? readOptional(root, legacyAdmission) : undefined) ?? readOptional(root, sidecar);
  if (admission) writeFileSync(resolve(stage, 'app.plan.admission.json'), admission);
  const map = readOptional(root, planName + '.map.json');
  if (map) writeFileSync(resolve(stage, 'app.plan.map.json'), map);
  writeFileSync(resolve(stage, 'app.plan'), plan);
  const bake = resolve(stage, 'bake');
  mkdirSync(bake);
  let alternates = [];
  const entries = {};
  if (recognized) {
    const from = resolve(root, 'plans'), carried = resolve(bake, 'plans');
    const inputs = resolve(stage, 'plans');
    if (lstatSync(from, { throwIfNoEntry: false })) {
      // A plan kind is a single path segment. Read each standalone entry
      // under its writer's protocol if it has no generated bake record.
      if (!lstatSync(from).isDirectory()) throw new Error(`${from}: static app files cannot be symlinks`);
      mkdirSync(inputs);
      if (release) mkdirSync(carried);
      for (const name of readdirSync(from).sort()) {
        const path = resolve(from, name);
        if (name.startsWith('.') || name.endsWith('.admission.json')) continue;
        if (!name.endsWith('.plan')) {
          if (release) writeFileSync(resolve(carried, name), readStaticCandidate(from, name));
          continue;
        }
        const take = () => {
          const plan = readStaticCandidate(from, name);
          writeFileSync(resolve(inputs, name), plan);
          if (release) writeFileSync(resolve(carried, name), plan);
          const recorded = published?.entries?.[name];
          const record = recorded ? JSON.stringify(recorded) : readOptional(from, name + '.admission.json');
          if (record) {
            writeFileSync(resolve(inputs, name + '.admission.json'), record);
            entries[name] = JSON.parse(record);
          }
        };
        if (published?.entries?.[name]) take();
        else withPlanPublication(path, take);
      }
    }
  }
  if (release && recognized) {
    alternates = readOptional(root, 'index.html')?.toString('utf8')
      .match(/^<link rel="alternate"[^>]*>$/gm) ?? [];
    if (envelope) writeFileSync(resolve(bake, 'exact.json'), record);
    for (const name of ['assets.json', 'robots.txt', 'sitemap.xml']) {
      const bytes = readOptional(root, name);
      if (bytes) writeFileSync(resolve(bake, name), bytes);
    }
    // A recognized generation publishes its own assets, with or without an envelope.
    for (const name of ['.well-known', '.exact', 'rust', 'activities', 'assets', 'deck', ...(envelope ? ['shaders'] : [])]) {
      copyPublicTreeIfPresent(resolve(root, name), resolve(bake, name));
    }
    if (envelope?.assets) {
      for (const asset of readAssetIndex(envelope.assets, readStaticCandidate(bake, 'assets.json'), { bounded: false })) {
        verify(asset, readFileSync(resolve(bake, asset.name)), asset.name);
      }
    }
    for (const cards of Object.values(envelope?.rust ?? {})) {
      for (const card of [cards.module, cards.receipt]) {
        const name = card.url.replace(/^\.\//, '');
        verify(card, readStaticCandidate(bake, name), name);
      }
    }
    for (const card of Object.values(envelope?.module ?? {})) {
      const name = card.url.replace(/^\.\//, '');
      const bytes = readStaticCandidate(root, name);
      verify(card, bytes, name);
      const destination = name.startsWith('module/') ? name : 'module/' + name;
      const file = resolve(bake, destination);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, bytes);
      card.url = './' + destination;
    }
    if (envelope?.module) writeFileSync(resolve(bake, 'exact.json'), JSON.stringify(envelope) + '\n');
  } else if (rust) {
    const name = 'rust/wasm/app.module.wasm';
    const bytes = readOptional(root, name);
    if (bytes) {
      const file = resolve(bake, name);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, bytes);
    }
  }
  if (recognized && !release) {
    // A check validates the release's icons as read under its lock, never through a link.
    for (const name of icons) {
      const bytes = readOptional(root, name);
      if (!bytes) continue;
      const file = resolve(bake, name);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, bytes);
    }
  }
  const after = lstatSync(root, { bigint: true });
  if (before.dev !== after.dev || before.ino !== after.ino || before.ctimeNs !== after.ctimeNs) {
    throw new Error('saved bake changed during capture; retry with a complete bake');
  }
  // The assets a recognized generation publishes, captured: all of them for a release, its icons for a check.
  const assets = recognized ? bake : undefined;
  return { bake, alternates, assets, envelope: release ? envelope : undefined, entries: release ? entries : {} };
}

export function moveSavedBake(bake, out) {
  for (const name of readdirSync(bake)) {
    // Rust may already have copied the captured module into its runtime slot.
    // Keep that file and move the rest of the captured tree beside it.
    if (name === 'rust') {
      copyStaticTreeIfPresent(resolve(bake, name), resolve(out, name));
    } else {
      renameSync(resolve(bake, name), resolve(out, name));
    }
  }
}
