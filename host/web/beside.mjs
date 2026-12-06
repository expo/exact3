import { lstatSync, rmSync } from 'node:fs';
import { basename, dirname, resolve } from 'node:path';

// The names a web build at `<dist>` uses beside it, `<dist>.<name>` (serve.mjs `replaceBuild`, generations.mjs):
// the builds it replaced, kept by generation (`gen`), those reaped (`gen.reaped`), drives' leases on them (`leases`),
// a swap's lock (`lock`), the tree a swap puts aside (`previous`), and the directory each build is made in
// (`stage-…`). None is a source: each scan of an app skips them beside its `dist` (host/web-js/build.mjs and dev.mjs,
// tools/browser/launch.mjs).
export const BESIDE = ['gen', 'gen.reaped', 'leases', 'lock', 'previous'];
export const STAGE = 'stage-';
export const GENERATION = /^[0-9a-f]{32}$/;

/** Whether `name` is one a build named `base` uses beside it. */
export function beside(name, base = 'dist') {
  if (!name.startsWith(`${base}.`)) return false;
  const rest = name.slice(base.length + 1);
  return BESIDE.includes(rest) || (rest.startsWith(STAGE) && rest.length > STAGE.length);
}

/** The same, as a regular expression's source for a path segment (`dist.gen`, `dist.stage-a1b2c3`). */
export const besidePattern = (base = 'dist') => `${base.replaceAll('.', '\\.')}\\.(?:${BESIDE.map((n) => n.replaceAll('.', '\\.')).join('|')}|${STAGE}[^/]+)`;

/** The directory whose writer serializes this build and its retained trees. */
export function publicationRoot(dir) {
  const parent = dirname(dir);
  if (basename(parent).endsWith('.gen') && GENERATION.test(basename(dir))) {
    return parent.slice(0, -'.gen'.length);
  }
  return dir.endsWith('.previous') ? dir.slice(0, -'.previous'.length) : dir;
}

// A plan's file identity stays fixed while its directory is published or retained.
export function generationAdmissionPath(plan) {
  const file = lstatSync(plan, { bigint: true });
  const state = dirname(publicationRoot(dirname(plan)));
  const created = file.birthtimeNs || file.ctimeNs;
  return resolve(state, `.exact-admission-${file.dev}-${file.ino}-${created}.json`);
}

export function discardBuild(dir) {
  const plan = resolve(dir, 'app.plan');
  const record = lstatSync(plan, { throwIfNoEntry: false })?.isFile() ? generationAdmissionPath(plan) : null;
  rmSync(dir, { recursive: true, force: true });
  if (record) rmSync(record, { force: true });
}
