import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve, sep} from 'node:path';

const root = resolve(import.meta.dir, '../../..');
const calls = /\bBun\s*\.\s*(?:serve|listen)\s*\(|\.\s*listen\s*\(/g;
const bunHost = /^\s*\{\s*(?:(?:port|idleTimeout)\s*(?::\s*[^,{}]+)?\s*,\s*)*hostname\s*:\s*(['"])127\.0\.0\.1\1\s*(?=[,}])/;
const nodeHost = /^\s*(?:[^,(){}]+,\s*(['"])127\.0\.0\.1\1\s*(?=[,)]|$)|\{\s*(?:port\s*:\s*[^,{}]+,\s*)?host\s*:\s*(['"])127\.0\.0\.1\2\s*(?=[,}]))/;
const localhost = /https?:\/\/(?:\$\{[^}\n]+\}\.)?(?:[\w.-]+\.)?localhost:(?=\$\{|\d|['"]\s*\+)|\.hostname\s*=\s*(['"])localhost\1|http:\/\/\$\{host\}:\$\{server\.port\}/g;

const exceptions = new Map([
  // The port retry helper forwards an explicit host, which defaults to IPv4 loopback.
  ['tools/browser/launch.mjs', /^\.listen\(port, host\)/],
  // The request hostname selects the fixture and keeps fixture origins distinct.
  ['web/tests/control-differential/drive.mjs', /^http:\/\/\$\{host\}:\$\{server\.port\}/],
  // The request hostname selects the publication while its canonical paths stay intact.
  ['web/tests/idref-browser.test.mjs', /^http:\/\/\$\{basename\(out\)\}\.localhost:/],
  // A separate origin gives each generated case its own storage and history.
  ['web/tests/routed-turn-differential/browser.mjs', /^http:\/\/\$\{name\}\.turn\.localhost:/],
  // The departure test crosses sites while the fixture serves both documents.
  ['web/tests/viewport-topology-browser.test.mjs', /^\.hostname\s*=\s*(['"])localhost\1/],
]);

function findings(file, source) {
  const results = [];
  const report = (match, fix) => {
    if (exceptions.get(file)?.test(source.slice(match.index))) return;
    const line = source.slice(0, match.index).split('\n').length;
    results.push(`${file}:${line}: ${fix}`);
  };
  for (const call of source.matchAll(calls)) {
    const bun = call[0].startsWith('Bun');
    const argumentsAt = source.slice(call.index + call[0].length);
    if (!(bun ? bunHost : nodeHost).test(argumentsAt)) {
      report(call, bun ? 'Pass hostname: "127.0.0.1" in the Bun server options before the handler.' :
        'Pass "127.0.0.1" as the listen host.');
    }
  }
  for (const url of source.matchAll(localhost)) report(url, 'Build this test URL with 127.0.0.1.');
  return results;
}

const seededSource = [
  'Bun.serve({port: 0,',
  '  fetch() { return Response.json({hostname: "127.0.0.1"}); }});',
  'server.listen(0, ready);',
  'const url = `http://localhost:${server.port}/`;',
  'const other = "http://localhost:" + server.port;',
  'Bun.listen({port: 0, host: "127.0.0.1", socket});',
  'server.listen({port: 0, hostname: "127.0.0.1"}, ready);',
  'Bun.serve({port: 0, hostname: "127.0.0.1", fetch});',
  'Bun.listen({port: 0, hostname: "127.0.0.1", socket});',
  'server.listen({port: 0, host: "127.0.0.1"}, ready);',
].join('\n');
assert.deepEqual(findings('seed.mjs', seededSource).map(result => result.split(':', 2).join(':')),
  ['seed.mjs:1', 'seed.mjs:3', 'seed.mjs:6', 'seed.mjs:7', 'seed.mjs:4', 'seed.mjs:5']);

const sources = ['web/tests', 'tools/browser'].flatMap(directory =>
  [...new Bun.Glob(`${directory}/**/*.{js,mjs,cjs,ts,mts,cts,jsx,tsx}`).scanSync({cwd: root, onlyFiles: true})]);
const results = sources.sort().filter(file => resolve(root, file) !== import.meta.path)
  .flatMap(file => findings(file.split(sep).join('/'), readFileSync(resolve(root, file), 'utf8')));
for (const result of results) console.error(result);
console.log(`Test loopback addresses: ${results.length} findings across ${sources.length - 1} source files.`);
if (results.length) process.exitCode = 1;
