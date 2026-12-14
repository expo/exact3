import { editActivation, exactlyOne, syntax } from '../support/reply-script.mjs';
import { identical, once, shortest } from '../support/differential.mjs';
import { compare } from './compare.mjs';
import { modes, schedules } from './generate.mjs';

function omitInput(html, testId, chooseKept, chooseInput) {
  return editActivation(html, (nodes, root, source) => {
    const property = (record, name) => record.properties?.find(p => p.key?.name === name || p.key?.value === name)?.value;
    const rows = nodes.filter(node => node.type === 'ObjectExpression' &&
      property(property(node,'attrs') ?? {}, 'data-testid')?.value === testId);
    const row = exactlyOne(rows, testId + ' row');
    const call = chooseKept(nodes, row, property);
    if (call?.callee?.name !== 'kept' || call.arguments[2].type !== 'ArrayExpression') {
      throw Error(`Expected a declared input array for ${testId}`);
    }
    const inputs = call.arguments[2];
    const dropped = exactlyOne(inputs.elements.filter(chooseInput), testId + ' input');
    const replacement = '[' + inputs.elements.filter(node => node !== dropped)
      .map(node => source.slice(node.start,node.end)).join(',') + ']';
    return [[inputs.start, inputs.end, replacement]];
  });
}

const faults = [
  {
    name:'scope pruning parses an empty derive key',
    mutate: html => once(html,
      'for(const key of old.entries)if(!within(path(path(key)),cachePaths))',
      "for(const key of old.entries)if(!within((key.startsWith('d|')&&JSON.parse(path(path(key))),path(path(key))),cachePaths))"),
    cause:'refused accepted turn',
    matches:(row,before,after) => /Unexpected end of JSON input/.test(row.actual)
      && after.exceptions === before.exceptions + 1 && identical(after.state,before.state),
  },
  {
    name:'section cache omits the query slot',
    mutate: html => omitInput(html, 'section-search', (nodes,row) => {
      const render = exactlyOne(nodes.filter(node => node.type === 'FunctionDeclaration' &&
        node.body.body.some(statement => statement.type === 'ReturnStatement' && statement.argument === row)), 'section factory');
      return exactlyOne(nodes.filter(node => node.type === 'CallExpression' &&
        node.callee.name === 'kept' && node.arguments[3]?.name === render.id.name), 'section kept call');
    }, node => node.name === 's1'),
    cause:'search section membership',
    matches:(row,before) => row.expected.length === 4 && row.actual.length === 8
      && identical(row.actual,before.sections['section-search']),
  },
  {
    name:'navigation frame cache omits the selected route',
    mutate: html => omitInput(html, 'frame',
      (_nodes,row,property) => property(property(row,'attrs'),'aria-label'),
      node => [...syntax(node)].some(part => part.type === 'CallExpression' && part.callee.name === 'routeTop')),
    cause:'navigation frame binding',
    matches:row => row.expected.frame?.['aria-label'] === 'other' && row.actual.frame?.['aria-label'] === 'home',
  },
];

export function seedJobs(fixtures) {
  const f = fixtures.find(f=>f.tabs === 2 && f.rows === 8 && !f.retired);
  if (!f) throw Error('The seeded faults need a covered two-tab fixture');
  const trials = [...schedules(f,0)].filter(s=>['single:type','single:refuse','single:tab-other','scope:other'].includes(s.seed));
  return modes.flatMap(mode=>trials.flatMap(trial=>[
    {...trial,fixture:f.id,mode,instrument:true,diagnosticTrial:true},
    ...faults.map(({name,mutate})=>({...trial,scenario:trial.seed,seed:`${name}/${trial.seed}`,
      fault:name,fixture:f.id,mode,instrument:true,diagnosticTrial:true,mutate})),
  ]));
}

export function verifySeeds(traces, answers) {
  const evidence = [];
  const clean = new Map();
  const differences = traces.map((trace,i)=>{
    const rows = trace.diagnosticTrial ? [...compare(trace,answers[i])] : [];
    if (trace.diagnosticTrial && !trace.fault) clean.set(`${trace.mode}/${trace.seed}`, rows);
    return rows;
  });
  for (const {name,cause,matches} of faults) for (const mode of modes) {
    const candidates = traces.flatMap((trace,i)=>{
      if (trace.fault !== name || trace.mode !== mode || trace.errors.length) return [];
      const controls = clean.get(`${mode}/${trace.scenario}`);
      if (!controls || controls.some(row=>row.cause === cause)) return [];
      return differences[i].filter(row=>row.cause === cause
        && matches(row,trace.frames[row.step-1],trace.frames[row.step]));
    });
    const first = candidates.reduce((best,row)=>!best || row.step < best.step ? row : best,null);
    if (!first) {
      evidence.push({name,mode,cause,problem:`${mode}: seed "${name}" did not fail as "${cause}"`});
      continue;
    }
    evidence.push({name,mode,cause,step:first.step,prefix:first.prefix,expected:first.expected,actual:first.actual});
  }
  const probe = shortest([...clean.values()].flat());
  if (probe.length) evidence.push(...probe.map(row=>({...row,problem:`Clean diagnostic page disagrees on ${row.cause} at ${row.seed}`})));
  return evidence;
}
