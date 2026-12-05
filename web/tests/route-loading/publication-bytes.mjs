import assert from 'node:assert/strict';
import {test} from 'bun:test';
import {createHash} from 'node:crypto';
import controls from './control-publications.json';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {dirname, join, relative} from 'node:path';
import {measureBytes} from '../bar-driver.mjs';
import {admissionFixtures, flattenedSource, literalSource} from './admission-fixtures.mjs';

export const literalDoorGuard = "if(!window.navigation)return;";
export const doorGuard = "if(!window.navigation)return;";
// An existing request door can gain only the Navigation API presence check.
const guardBrotliGrowth = 63;
export const allFiles = dir => readdirSync(dir, {recursive: true, withFileTypes: true})
  .filter(file => file.isFile())
  .map(file => join(file.parentPath, file.name).slice(dir.length + 1)).sort();
// Pin both complete artifacts when early controls change an otherwise unsplit publication.
export function assertControlPublication(name, before, after, selected) {
  const files = selected ?? allFiles(before);
  if (!selected) assert.deepEqual(allFiles(after), files, name + ' full file set');
  const hash = data => createHash('sha256').update(data).digest('hex');
  const pair = [before, after].map(root => hash(JSON.stringify(files.map(file =>
    [file, hash(readFileSync(join(root, file)))]))));
  if (pair[0] !== pair[1]) assert.deepEqual(pair, controls[name], name + ' control publication');
}

const size = (name, bytes) => measureBytes(new Map([[name, bytes]]), [name]);

function readBytePair(report, name, before, after, continuation, growth = guardBrotliGrowth, guard = doorGuard) {
  if (!before || !after) {
    report.failures.push([name, before ? 'file removed' : 'file added']);
    return;
  }
  const document = name.endsWith('.html');
  const selected = document && continuation && [...before.toString().matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)]
    .some(([, script]) => script.includes(JSON.stringify(continuation)));
  if (selected) {
    const old = size(name, before), next = size(name, after);
    report.selected.push({name, old, next});
    const text = after.toString(), original = before.toString();
    const parts = text.split(guard);
    if (!parts.some((_, index) => index > 0 &&
      parts.slice(0, index).join(guard) + parts.slice(index).join(guard) === original)) {
      report.failures.push([name, 'change other than the capability guard']);
    }
    const ceiling = old.brotli + growth;
    if (next.brotli > ceiling) report.failures.push([name, 'brotli', ceiling, next.brotli]);
  } else if (!before.equals(after)) {
    report.failures.push([name, 'unselected file differs']);
  } else {
    report.unchangedFiles++;
    if (document) report.unchanged++;
  }
}

export const byteReport = () => ({selected: [], identical: 0, admitted: [], unchanged: 0, unchangedFiles: 0, accepted: 0, refused: [], failures: []});

test('the byte comparison catches growth and changed unselected pages', () => {
  const report = byteReport();
  const continuation = '/regions/continuation.js';
  const html = guard => Buffer.from(`<script>${guard}fetch(${JSON.stringify(continuation)})</script>`);
  const selected = html(''), guarded = html(literalDoorGuard);
  const unselected = Buffer.from(`<p>${JSON.stringify(continuation)}</p>`);
  const old = size('selected.html', selected).brotli, ceiling = size('guarded.html', guarded).brotli;
  const growth = ceiling - old;
  readBytePair(report, 'guarded.html', selected, guarded, continuation, growth, literalDoorGuard);
  assert.deepEqual(report.failures, [], 'the capability guard fits the ceiling');
  const extra = Array.from({length: 96}, (_, i) => (i ** 5).toString(36)).join(' ');
  const grown = Array.from({length: extra.length}, (_, i) => Buffer.concat([guarded, Buffer.from(extra.slice(0, i))]))
    .find(bytes => size('selected.html', bytes).brotli === ceiling + 1);
  assert.ok(grown, 'the size seed produces one more Brotli byte');
  readBytePair(report, 'selected.html', selected, grown, continuation, growth, literalDoorGuard);
  readBytePair(report, 'unselected.html', unselected, Buffer.from('<p>different'), continuation);
  assert.deepEqual(report.failures[0], ['selected.html', 'change other than the capability guard']);
  assert.deepEqual(report.failures[1], ['selected.html', 'brotli', ceiling, ceiling + 1]);
  assert.deepEqual(report.failures.at(-1), ['unselected.html', 'unselected file differs']);
  assert.equal(report.selected.length, 2);
});

function byteCorpus({root, work, aliasSource, fixtureApp}) {
  const manifests = Bun.spawnSync(['git', 'ls-files', '-z', '**/app.json'], {cwd: root});
  assert.equal(manifests.exitCode, 0, manifests.stderr.toString());
  const inputs = manifests.stdout.toString().split('\0').filter(Boolean)
    .map(path => dirname(join(root, path))).filter(app => existsSync(join(app, 'app.contract')))
    .map(app => [relative(root, app), app]);
  inputs.push(['route-aliased-template', fixtureApp(join(work, 'aliased-template'), aliasSource())]);
  inputs.push(['cohort-flattened', fixtureApp(join(work, 'flattened'), flattenedSource())]);
  for (const [name, [, source]] of Object.entries(admissionFixtures)) {
    inputs.push([name, fixtureApp(join(work, name), literalSource(source))]);
  }
  if (process.env.EXACT_ROUTE_LOADING_PRIVATE) {
    inputs.push(['private-literal', process.env.EXACT_ROUTE_LOADING_PRIVATE]);
  }
  const routes = join(import.meta.dir, '..', 'routes');
  for (const file of readdirSync(routes).filter(name => name.endsWith('.contract')).sort()) {
    const name = 'route-' + file.slice(0, -'.contract'.length);
    inputs.push([name, fixtureApp(join(work, name), readFileSync(join(routes, file)))]);
  }
  const generated = Bun.spawnSync([process.execPath, join(import.meta.dir, '..', 'cold-entries/generate.mjs')]);
  assert.equal(generated.exitCode, 0, generated.stderr.toString());
  for (const [i, {source}] of JSON.parse(generated.stdout.toString()).entries()) {
    const name = 'generated-' + i;
    inputs.push([name, fixtureApp(join(work, name), source)]);
  }
  return inputs;
}

const head = bytes => bytes.toString().match(/^<!doctype html><html[^>]*>(<head>[\s\S]*?<\/head>)/)?.[1];

const scriptTag = /<script\b[^>]*>[\s\S]*?<\/script>/g;
const markup = bytes => bytes.toString().replace(scriptTag, '');
const scripts = bytes => bytes.toString().match(scriptTag) ?? [];
const scriptType = script => script.match(/^<script\b([^>]*)>/)[1].match(/\btype\s*=\s*"?([^"\s>]*)/i)?.[1].toLowerCase() ?? '';
const executable = script => ['', 'module', 'text/javascript'].includes(scriptType(script));
// A loader names a chunk by its URL or by the bare specifier the import map resolves.
const namesChunk = (script, path) => [path, path.replace(/^\//, '')].some(form => script.includes(JSON.stringify(form)));
const chunkDigest = bytes => 'sha256-' + createHash('sha256').update(bytes).digest('base64url');

// The single import map of a deferred document names each published chunk with its digest.
function importMapFailure(maps, after, chunks) {
  if (maps.length !== 1) return 'import map count ' + maps.length;
  let map;
  try { map = JSON.parse(maps[0].replace(/^<script\b[^>]*>/, '').replace(/<\/script>$/, '')); }
  catch (error) { return 'import map does not parse: ' + error.message; }
  const expected = Object.fromEntries([...chunks].sort().map(file => ['/' + file, chunkDigest(readFileSync(join(after, file)))]));
  if (!Bun.deepEquals(map.integrity, expected)) return 'import map integrity differs from the published chunks';
  if (Object.keys(map).some(key => key !== 'integrity' && key !== 'imports')) return 'import map holds more than imports and integrity';
}

export function compareLiteralPublication(report, name, before, after, regions) {
  const oldFiles = allFiles(before), newFiles = new Set(allFiles(after));
  const added = new Set([regions.continuation, ...Object.values(regions.templates)].map(path => path.slice(1)));
  for (const file of newFiles) {
    if (!oldFiles.includes(file) && !added.has(file)) report.failures.push([name, file, 'unexpected added file']);
  }
  for (const file of added) {
    if (!newFiles.has(file) || oldFiles.includes(file)) report.failures.push([name, file, 'template or continuation must be a new file']);
  }
  let changedDocuments = 0;
  for (const file of oldFiles) {
    if (!newFiles.has(file)) {
      report.failures.push([name, file, 'authored file removed']);
      continue;
    }
    const old = readFileSync(join(before, file)), next = readFileSync(join(after, file));
    if (old.equals(next)) {
      report.unchangedFiles++;
      if (file.endsWith('.html')) report.unchanged++;
    } else if (file.endsWith('.html')) {
      const reference = scripts(old), candidate = scripts(next);
      const activations = reference.filter(script => script.includes('function routeURL('));
      if (activations.length !== 1) {
        report.failures.push([name, file, 'unselected document differs']);
        continue;
      }
      // The boot is the executable script that names the continuation; the import map that
      // follows it names every chunk too, and is checked on its own.
      const doors = candidate.filter(script => executable(script) && namesChunk(script, regions.continuation));
      const maps = candidate.filter(script => scriptType(script) === 'importmap');
      const mapFailure = importMapFailure(maps, after, added);
      if (mapFailure) report.failures.push([name, file, mapFailure]);
      const activationIndex = reference.indexOf(activations[0]);
      // The grouped renderer consumes the JSON tag next to its activation.
      // Literal deferral moves this data into the selected route template.
      const shapeData = activations[0].includes('const shapeData=document.currentScript.previousElementSibling,shapeSites=JSON.parse(shapeData.textContent);')
        && reference[activationIndex - 1]?.startsWith('<script type="application/json">')
        ? activationIndex - 1 : -1;
      if (doors.length !== 1 || !Bun.deepEquals(
        reference.filter((_, index) => index !== activationIndex && index !== shapeData),
        candidate.filter(script => script !== doors[0] && !maps.includes(script)),
      )) {
        report.failures.push([name, file, 'scripts outside the selected activation differ']);
      }
      if (!head(old) || head(next) !== head(old)) report.failures.push([name, file, 'document head differs']);
      if (markup(next) !== markup(old)) report.failures.push([name, file, 'baked markup differs']);
      changedDocuments++;
    } else {
      report.failures.push([name, file, 'authored file differs']);
    }
  }
  if (!changedDocuments) report.failures.push([name, 'no document deferred code']);
  report.admitted.push({name, documents: oldFiles.filter(file => file.endsWith('.html')).length,
    files: oldFiles.length, added: added.size, changedDocuments});
}

test('the literal comparison takes the boot by type and checks the import map on its own', () => {
  const work = mkdtempSync(join(tmpdir(), 'literal-comparison-'));
  const write = (root, file, text) => {
    mkdirSync(dirname(join(root, file)), {recursive: true});
    writeFileSync(join(root, file), text);
  };
  const before = join(work, 'before'), after = join(work, 'after');
  const head = '<!doctype html><html lang="en"><head><title>t</title></head><body><p>baked</p>';
  const tail = '<script>self.other=1</script></body></html>', plain = head + '</body></html>';
  const chunks = {'regions/c.js': 'export default function({r}){return r}', 'regions/t.js': 'export default $c=>[]'};
  const regions = {continuation: '/regions/c.js', templates: {home: '/regions/t.js'}};
  const integrity = Object.fromEntries(Object.entries(chunks).map(([file, text]) => ['/' + file, chunkDigest(text)]));
  // Both forms: the loader names the continuation by URL, or by a bare specifier the map resolves.
  const publish = (bare, map = bare ? {imports: {'regions/': '/regions/'}, integrity} : {integrity}, extra = '') => {
    rmSync(after, {recursive: true, force: true});
    for (const [file, text] of Object.entries(chunks)) write(after, file, text);
    write(after, 'b/index.html', plain);
    const boot = `<script>import(${JSON.stringify(bare ? 'regions/c.js' : '/regions/c.js')})</script>`;
    write(after, 'index.html', head + boot + `<script type="importmap">${JSON.stringify(map)}</script>` + extra + tail);
  };
  const compare = () => {
    const report = byteReport();
    compareLiteralPublication(report, 'case', before, after, regions);
    return report.failures;
  };
  try {
    write(before, 'index.html', head + '<script>function routeURL(){}</script>' + tail);
    write(before, 'b/index.html', plain);
    for (const bare of [false, true]) {
      publish(bare);
      assert.deepEqual(compare(), [], 'a correct document whose boot and map both name the continuation');
    }
    publish(true);
    write(after, 'b/index.html', head + '<script>throw Error("unexpected script")</script></body></html>');
    assert.deepEqual(compare(), [['case', 'b/index.html', 'unselected document differs']]);
    publish(true, {imports: {'regions/': '/regions/'}, integrity: {...integrity, '/regions/c.js': integrity['/regions/t.js']}});
    assert.deepEqual(compare(), [['case', 'index.html', 'import map integrity differs from the published chunks']]);
    publish(true, undefined, '<script type="importmap">{}</script>');
    assert.deepEqual(compare(), [['case', 'index.html', 'import map count 2']]);
    publish(true, undefined, '<script>self.added=1</script>');
    assert.deepEqual(compare(), [['case', 'index.html', 'scripts outside the selected activation differ']]);
  } finally {
    rmSync(work, {recursive: true, force: true});
  }
});

export function compareCorpusBuild(report, name, app, dev, out, {root, baseline, executable},
  expectedAdmission = false, candidateApp = app) {
  const build = (cli, dest, input) => {
    const run = Bun.spawnSync([cli, '--static-web', 'build', input, '--out', dest, '--json',
      ...(dev ? ['--dev'] : [])], {cwd: root, stdout: 'pipe', stderr: 'pipe'});
    return JSON.parse(run.stdout.toString());
  };
  const main = out + '-main', lane = out + '-lane';
  try {
    const before = build(baseline, main, app), after = build(executable, lane, candidateApp);
    if (before.exit_code !== 0 || after.exit_code !== 0) {
      if (before.exit_code !== after.exit_code || !Bun.deepEquals(before.findings, after.findings)) {
        report.failures.push([name, 'publication differs', before.findings, after.findings]);
      } else report.refused.push(name);
      if (name.includes('/generated-') || expectedAdmission || Object.hasOwn(admissionFixtures, name.split('/')[1])) {
        report.failures.push([name, 'a required app was refused']);
      }
      return;
    }
    report.accepted++;
    const continuation = before.result.regions?.continuation;
    const admission = !continuation && !!after.result.regions?.continuation;
    const errors = report.failures.length;
    if (admission !== expectedAdmission) {
      report.failures.push([name, expectedAdmission ? 'required deferred regions' : 'unexpected deferred regions']);
    }
    if (admission && expectedAdmission) {
      compareLiteralPublication(report, name, main, lane, after.result.regions);
      return;
    }
    const oldFiles = new Set(allFiles(main)), newFiles = new Set(allFiles(lane));
    for (const file of new Set([...oldFiles, ...newFiles])) {
      readBytePair(report, name + '/' + file,
        oldFiles.has(file) && readFileSync(join(main, file)),
        newFiles.has(file) && readFileSync(join(lane, file)), continuation);
    }
    if (!continuation && report.failures.length === errors) report.identical++;
  } catch (error) {
    report.failures.push([name, error.message]);
  } finally {
    for (const dir of [main, lane]) rmSync(dir, {force: true, recursive: true});
  }
}

export function publicationBytes(options) {
  const {baseline, executable} = options;
  test.skipIf(!baseline)('existing doors add only the guard and unselected publications retain their bytes', () => {
    assert.ok(executable, 'Set EXACT_ROUTE_LOADING_CLI to the candidate CLI and EXACT_ROUTE_LOADING_MAIN to the control CLI');
    const report = byteReport();
    const work = options.work();
    const inputs = byteCorpus({...options, work});
    for (const [i, [name, app]] of inputs.entries()) {
      const modes = name === 'private-literal' ? [['release', false]] : [['release', false], ['development', true]];
      for (const [mode, dev] of modes) {
        const expectedAdmission = !dev && (admissionFixtures[name]?.[0] || name === 'cohort-flattened' || name === 'private-literal');
        compareCorpusBuild(report, mode + '/' + name, app, dev, join(work, 'pair-' + i), options,
          !!expectedAdmission);
      }
    }
    if (process.env.EXACT_ROUTE_LOADING_BYTES) {
      writeFileSync(process.env.EXACT_ROUTE_LOADING_BYTES, JSON.stringify(report, null, 2) + '\n');
    }
    console.log(JSON.stringify({inputs: inputs.length, accepted: report.accepted,
      refused: report.refused.length, selected: report.selected.length, admitted: report.admitted.length, identical: report.identical,
      unchanged: report.unchanged, unchangedFiles: report.unchangedFiles}));
    assert.ok(report.accepted >= 50, 'the byte check keeps its publication coverage');
    assert.ok(report.admitted.some(row => row.name === 'release/cohort-literal'));
    assert.ok(report.admitted.some(row => row.name === 'release/cohort-flattened'));
    assert.ok(report.selected.length > 1 && report.unchanged > report.selected.length);
    assert.deepEqual(report.failures, []);
  }, 600000);
}
