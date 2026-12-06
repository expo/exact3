// Build a Contract app for the web as an ES module over the JavaScript
// runtime (LLP 1177 §2 item 9). Unsupported capabilities fail the build.
// `--out <dir>` writes a release site there and prints hosting instructions;
// development output defaults to the app's target/web-dist.
// `--render <rust|js|none>` selects pages rendered at build. `--check`
// validates dependencies and toolchains without publishing a build; the JS
// compiler selects the plan's artifacts. Both builds use the neutral look
// (look.mjs). A completion marker names target `js` for the driver and server.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { webSourceRoots } from './source-roots.mjs';
export { webSourceRoots };

async function main(args) {
  if (args.includes('--wasm')) {
    console.error('The wasm reference is external: supply built artifacts with conform.mjs --wasm-root <directory>. Build this target without --wasm.');
    return 2;
  }
  const value = flag => {
    const i = args.indexOf(flag);
    if (i < 0) return null;
    if (!args[i + 1] || args[i + 1].startsWith('--')) throw new Error(`web-build: ${flag} needs a value`);
    return args.splice(i, 2)[1];
  };
  const outDir = value('--out'), json = args.includes('--json'), checkOnly = args.includes('--check');
  args = args.filter(arg => !['--js', '--json', '--check'].includes(arg));
  const [{ resolveApp, webDist }, { webInputDigests }, { appSources, buildFileCards, hostingNotes, replaceBuild }, { foreignBeside }, { discardBuild }, { readAdmission }] = await Promise.all([
    import('../../tools/browser/app.mjs'), import('../../tools/browser/launch.mjs'), import('./serve.mjs'), import('./generations.mjs'), import('./beside.mjs'), import('../web-js/saved-bake.mjs'),
  ]);
  // Resolve packages first, so missing dependencies name `bun install`
  // before output admission or build work starts.
  const app = resolveApp(args[0]);
  // Resolve links before admitting an output directory that replaces its
  // contents: never the app, the checkout, or a directory holding either.
  // Within the app only dist/ and target/ stay outside the source scan.
  // Existing contents and adjacent generations must belong to a web build.
  function outPath(given) {
    let at = resolve(given);
    const rest = [];
    while (!existsSync(at)) { rest.unshift(basename(at)); at = dirname(at); }
    const path = resolve(realpathSync(at), ...rest), within = (dir, p) => p === dir || p.startsWith(dir.endsWith(sep) ? dir : dir + sep);
    const refuse = why => { throw Object.assign(new Error(`web-build: --out ${given}: ${why}`), { status: 2 }); };
    const appDir = realpathSync(app.dir), checkout = realpathSync(fileURLToPath(new URL('../..', import.meta.url)));
    for (const [dir, what] of [[appDir, 'the app'], [checkout, 'this checkout']]) if (within(path, dir)) refuse(`it is or holds ${what} (${dir}), which the build would replace`);
    const first = within(appDir, path) ? relative(appDir, path).split(sep)[0] : null;
    if (first !== null && !['dist', 'target'].includes(first)) refuse('inside the app, the build goes in dist (or under dist/ or target/), which no source scan of the app reads');
    if (existsSync(path) && !statSync(path).isDirectory()) refuse('it is not a directory');
    if (existsSync(path) && readdirSync(path).length && !existsSync(resolve(path, '.exact-build.json'))) refuse('it holds files that are not a web build, which the build would replace: name a new or empty directory');
    const foreign = foreignBeside(path);
    if (foreign) refuse(foreign);
    return path;
  }
  // A site to host is a release: agent mode is refused. An ordinary dev
  // build takes development trust regardless of the inherited environment.
  const dist = outDir ? outPath(outDir) : webDist(app), release = !!outDir || args.includes('--production');
  mkdirSync(dirname(dist), { recursive: true });
  // Build beside the output and publish only the complete stage, so
  // concurrent builds cannot mix files. Keep the prior generation for
  // readers that still need its chunks (replaceBuild).
  const stage = mkdtempSync(`${dist}.stage-`);
  let published = false;
  try {
    const renderAt = args.indexOf('--render'), render = renderAt < 0 ? 'js' : args[renderAt + 1];
    // Snapshot inputs before compilation: edits, removals and concurrent
    // publication must remain changes for the next staleness check.
    const inputRoots = webSourceRoots(app, true, render), inputsAt = Date.now();
    const inputs = release ? null : webInputDigests(app, true, inputRoots), sources = appSources(app.dir, dist).digest;
    const flags = [...args.slice(1), ...(checkOnly ? ['--prerequisites'] : []), ...(release && !args.includes('--production') ? ['--production'] : [])];
    const child = spawnSync(process.execPath, [fileURLToPath(new URL('../web-js/build.mjs', import.meta.url)), app.name, '--out', stage, ...flags], {
      encoding: 'utf8', maxBuffer: 256 << 20, env: { ...process.env, EXACT_APP_DIR: app.dir, EXACT_UPDATE_TRUST: release ? 'production' : 'development' },
    });
    // Diagnostics name the public output, never its temporary stage.
    const said = text => (text ?? '').replaceAll(stage, dist);
    process.stdout.write(said(child.stdout));
    process.stderr.write(said(child.stderr));
    if (child.error) console.error(child.error.message);
    if (child.status !== 0) return child.status ?? 1;
    if (checkOnly) {
      console.log(`${app.name}: web build prerequisites ready`);
      return 0;
    }
    if (inputs) {
      // An include first discovered by Cargo cannot certify bytes edited
      // during compilation: record a newly created input as unknown.
      const next = webSourceRoots(app, true, render);
      inputRoots.splice(0, inputRoots.length, ...next);
      for (const [path, bytes] of Object.entries(webInputDigests(app, true, next))) if (!Object.hasOwn(inputs, path)) {
        const info = statSync(resolve(fileURLToPath(new URL('../..', import.meta.url)), path), { throwIfNoEntry: false });
        inputs[path] = info && info.ctimeMs >= inputsAt ? null : bytes;
      }
    }
    // Write the marker last in the stage. It names the complete build;
    // changed or removed sources during compilation leave sources null,
    // forcing the server to rebuild rather than certify those inputs.
    // Input digests compare bytes, not timestamps.
    const captured = readAdmission(resolve(stage, 'app.plan')).manifest;
    writeFileSync(resolve(stage, '.exact-build.json'), JSON.stringify({ exactBuild: 1, target: 'js', app: captured.app,
      manifestSha256: captured.sha256, files: buildFileCards(stage), ...(inputs ? { inputs, inputsAt, inputRoots } : {}),
      sources: appSources(app.dir, dist).digest === sources ? sources : null, ...(release ? { release: true } : {}) }) + '\n');
    if (release) {
      // Publish the site without captured sources or other intermediates.
      // Request/cached routes still need their server bundle and analyzed
      // sheet; a render server also needs the app's CSP.
      const routes = JSON.parse(readFileSync(resolve(stage, 'routes.json'), 'utf8')).routes;
      const kept = [...routes.some(r => ['request', 'cached'].includes(r.render)) ? ['server.js', 'page-style.json'] : [], 'csp.json']
        .filter(name => existsSync(resolve(stage, '.gen', name))).map(name => [name, readFileSync(resolve(stage, '.gen', name))]);
      rmSync(resolve(stage, '.gen'), { recursive: true, force: true });
      if (kept.length) mkdirSync(resolve(stage, '.gen'));
      for (const [name, bytes] of kept) writeFileSync(resolve(stage, '.gen', name), bytes);
    }
    replaceBuild(stage, dist);
    published = true;
    if (outDir) console.log(hostingNotes(dist, 'bun host/web/serve.mjs').join('\n'));
    if (json) console.log(JSON.stringify({ path: dist, target: 'web', trust: release ? 'production' : 'development' }));
    return 0;
  } finally {
    if (!published) discardBuild(stage);
    // The child has exited and this stage was private to this build.
    rmSync(`${stage}.lock`, { force: true });
  }
}

if (import.meta.main) {
  try { process.exitCode = await main(process.argv.slice(2)); }
  catch (error) { console.error(error.message); process.exitCode = error.status ?? 1; }
}
