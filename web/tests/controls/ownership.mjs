// Inspect the publisher's audit build. The printer marks each member access it owns.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseAst } from 'rolldown/parseAst';
import { tool } from '../../../tools/browser/paths.mjs';
import { contract } from './model/emitted.mjs';
import { controlled, needs, selects } from './model/check.mjs';
import { sequences } from './model/sequences.mjs';

const repo = resolve(import.meta.dirname, '../../..');
const exact = tool(repo, 'exact', ['-p', 'exact-cli', '--bin', 'exact']);
const marker = '/*control*/';
const seed = process.argv.find(word => word.startsWith('--seed='))?.slice('--seed='.length);
const properties = new Set(['value', 'checked', 'selectedIndex']);
const plainValues = new Set([
  'f@gather', 'link@leafReplace', 'local@routeWrite', 'routeLocal(slot,key)@routeWrite',
  'mutation@deliver', 'resource@deliver', 'row@deliver', 'row@platformGate', 'row@platformReplay',
]);
const failures = [];
const accesses = { owned: 0, writes: 0, deliveries: 0 };
let seeded = false;
function inspect(source, label, seedHere = false) {
  let mutation;
  function visit(node, parent, owner) {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'FunctionDeclaration') owner = node.id.name;
    if (node.type === 'MemberExpression') {
      const property = node.computed ? node.property.value : node.property.name;
      if (properties.has(property)) {
        const receiver = source.slice(node.object.start, node.object.end);
        const marked = source.slice(node.object.end, node.property.start).includes(marker);
        const write = parent?.type === 'AssignmentExpression' && parent.left === node ||
          parent?.type === 'UpdateExpression' || parent?.type === 'UnaryExpression' && parent.operator === 'delete';
        const delivery = receiver === 'e.target' || owner === 'controlRead';
        if (marked) accesses.owned++;
        if (write && (property !== 'value' || !plainValues.has(receiver + '@' + owner))) {
          accesses.writes++;
          if (!marked) failures.push(`${label}: write to ${receiver}.${property} is outside the control part`);
        }
        if (delivery) {
          accesses.deliveries++;
          if (!marked) failures.push(`${label}: delivering read of ${receiver}.${property} is outside the control part`);
        }
        if (seedHere && marked && !mutation && (seed === 'write' ? write : delivery)) {
          const from = source.indexOf(marker, node.object.end);
          mutation = source.slice(0, from) + source.slice(from + marker.length);
        }
      }
    }
    for (const child of Object.values(node)) {
      if (Array.isArray(child)) for (const element of child) visit(element, node, owner);
      else if (child?.type) visit(child, node, owner);
    }
  }
  visit(parseAst(source), null, '');
  if (mutation) {
    seeded = true;
    inspect(mutation, 'seeded writer');
  }
}
function inspectFiles(directory, label, seedHere = false) {
  for (const file of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, file.name), name = `${label}/${file.name}`;
    if (file.isDirectory()) inspectFiles(path, name, seedHere);
    else if (file.name.endsWith('.js')) inspect(readFileSync(path, 'utf8'), name, seedHere);
    else if (file.name.endsWith('.html')) {
      for (const [, script] of readFileSync(path, 'utf8').matchAll(/<script(?: type="module")?>([\s\S]*?)<\/script>/g)) inspect(script, name, seedHere);
    }
  }
}

function publish(app, output, sequence, development, beside, prelude = '') {
  const { source } = contract(sequence, beside);
  writeFileSync(join(app, 'app.contract'), prelude + source);
  return JSON.parse(execFileSync(exact, ['--static-web', 'build', app, '--out', output, '--json', ...(development ? ['--dev'] : [])], { encoding: 'utf8' }));
}
function modelPlan(q, beside) {
  const controls = Object.values(q.world.controls).map(c => ({
    kind: c.kind,
    bound: c.literal === undefined && !c.unbound,
    editable: c.editable,
    on: Object.keys(c.on ?? {}),
    // The driver associates reset controls with a form after publication.
  }));
  if (beside) controls.push({ kind: 'checkbox', bound: true, on: ['input'] });
  const turns = controls.some(c => c.on.length) || q.events.some(([kind]) =>
    ['turn', 'timer', 'reply', 'route', 'other', 'remove', 'mount', 'disable', 'enable', 'bounds'].includes(kind));
  return { controls, turns };
}

let fixtures = 0, matrix = 0;
const directory = mkdtempSync(join(tmpdir(), 'control-ownership-'));
try {
  writeFileSync(join(directory, 'app.json'), readFileSync(join(repo, 'apps/hello/app.json'), 'utf8').replace('  "contractEdition": "slate-1",\n', ''));
  for (const q of sequences.filter(q => !q.emitted)) for (const development of [false, true]) for (let beside of [false, true]) {
    const label = `${q.id}/${development ? 'development' : 'release'}/${beside ? 'beside' : 'alone'}`;
    const out = join(directory, 'site-' + fixtures);
    let result;
    try { result = publish(directory, out, q, development, beside); }
    catch (error) {
      if (beside) { failures.push(`${label}: publication refused ${error.stdout}`); continue; }
      beside = true;
      try { result = publish(directory, out, q, development, beside); }
      catch (error) { failures.push(`${label}: publication beside a checkbox refused ${error.stdout}`); continue; }
    }
    fixtures++;
    const seedHere = !!seed && !seeded && q.id === 'own-accepted' && !development && !beside;
    inspectFiles(out, label, seedHere && seed !== 'selection');
    const plan = modelPlan(q, beside);
    const expected = selects(plan);
    const expectedControls = plan.controls.map(control => needs(control, plan.turns, controlled(plan)).sort()).filter(parts => parts.length).sort();
    const report = result.result?.control_needs?.['index.html'];
    const reported = report?.union ?? [];
    const reportedControls = (report?.controls ?? []).map(([, parts]) => parts).sort();
    if (seedHere && seed === 'selection' && reported.includes('writer')) {
      reported.splice(reported.indexOf('writer'), 1);
      seeded = true;
    }
    if (JSON.stringify(reported) !== JSON.stringify(expected) || JSON.stringify(reportedControls) !== JSON.stringify(expectedControls)) {
      failures.push(`${label}: publisher selects ${JSON.stringify([reported, reportedControls])}, model selects ${JSON.stringify([expected, expectedControls])}`);
    }
  }
  const expectedPages = sequences.filter(q => !q.emitted).length * 4;
  if (fixtures !== expectedPages) failures.push(`accepted ${fixtures} fixture pages, expected ${expectedPages}`);
  const routed = { world: { slots: { field: 'Cold' }, controls: { field: {} } }, events: [['activate']] };
  const routes = 'routes nav\n  home "/" render=build\n  away "/away" render=build\n  notfound render=build\n';
  for (const development of [false, true]) {
    const mode = development ? 'development' : 'release';
    const out = join(directory, 'native-routes-' + mode);
    const result = publish(directory, out, routed, development, false, routes);
    const reported = result.result?.control_needs ?? {};
    const expected = selects(modelPlan(routed, false));
    for (const file of ['index.html', 'away/index.html', '404.html']) {
      const actual = reported[file]?.union ?? [];
      if (JSON.stringify(actual) !== JSON.stringify(expected)) {
        failures.push(`${mode} ${file}: a route without a turn selects ${JSON.stringify(actual)}, wanted ${JSON.stringify(expected)}`);
      }
    }
    inspectFiles(out, mode);
  }
  const matrixPath = resolve(process.argv[2]);
  const receipt = JSON.parse(readFileSync(join(matrixPath, 'matrix.json')));
  for (const row of receipt.cases.filter(row => row.accepted)) {
    inspectFiles(join(matrixPath, row.name), row.name);
    matrix++;
  }
  const minimum = 73 * 74 / 2 - 7;
  if (matrix !== receipt.accepted || matrix < minimum) failures.push(`accepted ${matrix} matrix cases, expected ${receipt.accepted} and at least ${minimum}`);
  if (seed && !seeded) failures.push(`no published access for seed ${seed}`);
} finally {
  rmSync(directory, { recursive: true, force: true });
}
if (!accesses.owned || !accesses.writes || !accesses.deliveries) failures.push('audit needs owned accesses, writes and delivering reads');
for (const failure of [...new Set(failures)]) console.error(failure);
console.log(JSON.stringify({ fixtures, matrix, ...accesses, failures: failures.length }));
process.exitCode = Number(failures.length !== 0);
