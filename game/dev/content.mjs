// The page and the architecture proof compile the same checked look rows (LLP 1183.009 O4).
import assert from 'node:assert/strict';
import { readFile, readdir, stat } from 'node:fs/promises';
import { delimiter, dirname, join, resolve } from 'node:path';

export const commandsFrom = cwd => async (args, env, includeReport = false) => {
  assert(['cargo', 'rustc'].includes(args[0]), 'plain exports: no binding generator');
  const child = Bun.spawn(args, { cwd, stdout: 'pipe', stderr: 'inherit', env: { ...env, CARGO_BUILD_JOBS: env.CARGO_BUILD_JOBS ?? '4' } });
  const text = (await new Response(child.stdout).text()).trim();
  assert.equal(await child.exited, 0, includeReport ? [args.join(' '), text].join('\n') : args.join(' '));
  return text;
};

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

/** Check the description and its file references together, under the caller's content lock.
 * Only a development page needs a separate look part in its output directory. */
export async function checkContent(game, place, target, native, developmentDist = null) {
  const run = commandsFrom(game.own ? game.dir : undefined);
  const development = developmentDist !== null;
  const stem = resolve(place.scratch, game.wasm + (development ? '.development' : ''));
  const description = stem + '.look-description';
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
  const constants = stem + '.look-constants.rs';
  if (game.looks) check.push('--look-package', lookPkg, '--look-rust', constants, ...(development ? ['--looks', join(developmentDist, 'looks')] : []));
  check.push(...(from ? ['--assets', from, cache] : ['--no-assets']));
  await run(check, native, true).catch(e => { throw fix ? new Error(`${e.message}: ${fix}`) : e; });

  const looks = {};
  if (game.looks) {
    const key = lookPkg.replaceAll('-', '_').toUpperCase(), bytes = await readFile(description);
    looks[`EXACT_LOOK_ROWS_${key}`] = constants;
    looks[`EXACT_LOOK_DESCRIPTION_${key}`] = bytes.readBigUInt64LE(bytes.length - 8).toString();
  }
  return { description, cache, looks };
}
