import { assertBunVersion } from '../web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { copyFile, mkdir } from 'node:fs/promises';
import { join } from 'node:path';

/** Selects one Cargo-reported artifact path for an exact target name and kind. */
export function artifactPath(messages, { name, kind, extension, executable = false }) {
  const paths = messages
    .filter(row => row.reason === 'compiler-artifact' && row.target?.name === name && row.target.kind?.includes(kind))
    .flatMap(row => executable ? [row.executable].filter(Boolean) : (row.filenames ?? []).filter(path => path.endsWith(`.${extension}`)));
  assert.equal(paths.length, 1, `one Cargo artifact for target ${name} of kind ${kind}; found ${paths.length}`);
  return paths[0];
}

/** Builds with Cargo and returns the path for each selected target, in request order. */
export async function cargoArtifact(args, selection, { cwd, env = {}, inherit = true } = {}) {
  assert(!args.some(arg => arg === '--message-format' || arg.startsWith('--message-format=')), 'cargoArtifact owns --message-format');
  const separator = args.indexOf('--');
  const at = separator < 0 ? args.length : separator;
  const command = ['cargo', ...args.slice(0, at), '--message-format', 'json-render-diagnostics', ...args.slice(at)];
  const child = Bun.spawn(command, {
    cwd,
    env: {
      ...(inherit ? process.env : {}),
      CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? '4',
      CARGO_PROFILE_DEV_DEBUG: process.env.CARGO_PROFILE_DEV_DEBUG ?? '0',
      CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL ?? '0',
      ...env,
    },
    stdout: 'pipe',
    stderr: 'inherit',
  });
  const [text, code] = await Promise.all([new Response(child.stdout).text(), child.exited]);
  const messages = text.split('\n').filter(line => line.startsWith('{')).map(line => JSON.parse(line));
  for (const row of messages) if (row.reason === 'compiler-message' && row.message?.rendered) await Bun.stderr.write(row.message.rendered);
  assert.equal(code, 0, `${command.join(' ')} failed`);
  return Array.isArray(selection) ? selection.map(target => artifactPath(messages, target)) : artifactPath(messages, selection);
}

/** The delivery compiler modules retained for the link checks, grouped by Cargo target kind. */
export const compilerCache = (target, kind) => join(target, `compiler-${kind}`);

/** Builds the page's module and keeps the compiler bytes used by its delivery link checks. */
export async function pageWasm(args, pkg, example, env, keep, cwd) {
  const name = example ?? pkg.replaceAll('-', '_'), kind = example ? 'example' : 'cdylib';
  const path = await cargoArtifact(args, { name, kind, extension: 'wasm' }, { cwd, env, inherit: false });
  if (keep) {
    const dir = compilerCache(env.CARGO_TARGET_DIR, kind);
    await mkdir(dir, { recursive: true });
    await copyFile(path, join(dir, name + '.wasm'));
  }
  return path;
}

/** Keep the proof's compiler bytes before another build can replace its inputs or output. */
export async function proofWasm(dir, pkg, output) {
  const { cargoEnv, readGame } = await import('../dev/line.mjs');
  const project = readGame(dir);
  assert(project.own && project.name === pkg, `${dir} must be the standalone workspace for ${pkg}`);
  const args = ['build', '--quiet', '--release', '--locked', '--manifest-path', project.file, '-p', pkg, '--lib', '--target', 'wasm32-unknown-unknown'];
  const compile = async looks => {
    const env = { ...cargoEnv(project, ['--cfg', 'exact_architecture']), ...looks };
    await copyFile(await pageWasm(args, pkg, null, env, false, project.dir), output);
  };
  const page = join(project.dir, 'page.mjs');
  if (!await Bun.file(page).exists() || (await import(page)).default?.looks === undefined) return compile();
  const { readPage } = await import('../web/pages.mjs');
  const { placeOf, withPageContent } = await import('../dev/place.mjs');
  const { checkContent } = await import('../dev/content.mjs');
  const game = await readPage(project.dir), place = placeOf(game);
  await withPageContent(game, place, async () => {
    const { looks } = await checkContent(game, place, place.target(), cargoEnv(project));
    await compile(looks);
  });
}

function cli(argv) {
  const options = { cargo: [] };
  for (let at = 0; at < argv.length; at++) {
    const arg = argv[at];
    if (arg === '--') { options.cargo = argv.slice(at + 1); break; }
    if (arg === '--executable') options.executable = true;
    else if (['--name', '--kind', '--extension', '--cwd'].includes(arg)) options[arg.slice(2)] = argv[++at];
    else throw new Error(`unknown artifact option ${arg}`);
  }
  assert(options.name && options.kind && options.cargo.length, 'usage: artifact.mjs --name NAME --kind KIND (--extension EXT | --executable) [--cwd DIR] -- cargo arguments');
  assert(Boolean(options.extension) !== Boolean(options.executable), 'choose exactly one of --extension or --executable');
  return options;
}

if (import.meta.main && process.argv[2] === '--proof') {
  const [, , , dir, pkg, output] = process.argv;
  await proofWasm(dir, pkg, output);
} else if (import.meta.main) {
  const { cargo, cwd, ...selection } = cli(process.argv.slice(2));
  console.log(await cargoArtifact(cargo, selection, { cwd }));
}
