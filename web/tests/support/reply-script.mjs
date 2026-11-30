import { parseAst } from 'rolldown/parseAst';

export function* syntax(node) {
  if (!node || typeof node !== 'object') return;
  if (node.type) yield node;
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) for (const child of value) yield* syntax(child);
    else yield* syntax(value);
  }
}

export function exactlyOne(matches, label) {
  if (matches.length !== 1) throw Error(`Expected one ${label}, found ${matches.length}`);
  return matches[0];
}

export function excludedVisits(test) {
  if (test.type === 'LogicalExpression' && test.operator === '||') {
    const left = excludedVisits(test.left), right = excludedVisits(test.right);
    return left && right ? [...left, ...right] : null;
  }
  return test.type === 'BinaryExpression' && test.operator === '===' &&
    test.left.type === 'MemberExpression' && test.left.computed && test.left.property.value === 1 &&
    typeof test.right.value === 'string' ? [test.right.value] : null;
}

export function guardedVisitInputs(nodes) {
  return nodes.filter(node => node.type === 'CallExpression' && node.callee.name === 'kept'
    && /^n\d+$/.test(node.arguments[0]?.value) && node.arguments[2]?.type === 'ArrayExpression')
    .flatMap(node => node.arguments[2].elements.filter(dep => dep?.type === 'ConditionalExpression'
      && dep.consequent.name === 'undefined' && excludedVisits(dep.test)));
}

export function resourceValue(node, index) {
  return node.type === 'MemberExpression' && node.property.name === 'value' &&
    node.object.type === 'MemberExpression' && node.object.object.name === 'resources' &&
    node.object.property.value === index;
}

export function withoutStartupRefusal(html) {
  return editActivation(html, nodes => {
    const activate = exactlyOne(nodes.filter(node => node.type === 'FunctionDeclaration' &&
      node.id?.name === 'activate'), 'startup activation');
    const refusal = exactlyOne([...syntax(activate.body)].filter(node => node.type === 'ThrowStatement' &&
      node.argument.object?.name === 'turn' && node.argument.property?.name === 'error'), 'startup refusal');
    return [[refusal.start, refusal.end, ';']];
  });
}

export function editActivation(html, changes) {
  const scripts = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)];
  const activations = scripts.flatMap(match => {
    const nodes = [...syntax(parseAst(match[1]))];
    const roots = nodes.filter(node => node.type === 'VariableDeclaration' && node.declarations.some(d =>
      d.id.name === 'r' && d.init?.type === 'MemberExpression' && d.init.property.name === 'parentElement'
        && d.init.object.property?.name === 'currentScript'));
    return roots.map(root => ({match,nodes,root}));
  });
  const {match,nodes,root} = exactlyOne(activations,'reply activation');
  const source = match[1];
  const edits = changes(nodes,root,source);
  const script = edits.sort(([a],[b]) => b-a)
    .reduce((text,[start,end,replacement]) => text.slice(0,start)+replacement+text.slice(end),source);
  const start = match.index + '<script>'.length;
  return html.slice(0,start) + script + html.slice(start+source.length);
}
