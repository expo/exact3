import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { parseAst } from 'rolldown/parseAst';

export function walk(node, visit) {
  if (!node || typeof node !== 'object') return;
  visit(node);
  for (const value of Object.values(node)) if (Array.isArray(value)) value.forEach(n => walk(n, visit)); else if (value?.type) walk(value, visit);
}
function edit(source, edits) {
  for (const [start, end, text] of edits.sort((a, b) => b[0] - a[0])) source = source.slice(0, start) + text + source.slice(end);
  return source;
}
export function instrument(source, file) {
  const edits = [];
  walk(parseAst(source), node => {
    if (node.type === 'AwaitExpression') {
      edits.push([node.argument.start, node.argument.start, ` pause(${JSON.stringify(file + ':' + source.slice(0, node.start).split('\n').length)}, (`]);
      edits.push([node.argument.end, node.argument.end, '))']);
    }
  });
  return edit(source, edits);
}

// The emitted graph is executed intact except for the encoder/device and codecs
// at the harness's fake wasm boundary. Await and module instrumentation happens
// after bundling, so the delivered branch deletion and import graph are exercised.
export async function emitted(directory) {
  const modules = {};
  async function read(file) {
    if (modules[file]) return;
    const source = await readFile(join(directory, file), 'utf8'), ast = parseAst(source);
    const exports = Object.fromEntries(ast.body.filter(n => n.type === 'ExportNamedDeclaration').flatMap(n => n.specifiers.map(s => [s.exported.name, s.local.name])));
    const seams = Object.fromEntries(['bindEncoder', 'encode', 'decodeReplies', 'decodeReport'].filter(n => exports[n]).map(n => [exports[n], n]));
    walk(ast, n => {
      if (n.type === 'CallExpression' && n.callee.type === 'MemberExpression' && n.callee.property.name === 'digest' && n.arguments[1]?.type === 'CallExpression') seams[n.arguments[1].callee.name] = 'recordedFrame';
    });
    const edits = [], imports = [];
    for (const n of ast.body) {
      if (n.type === 'ExportNamedDeclaration') edits.push([n.start, n.end, '']);
      if (n.type === 'ImportDeclaration') {
        imports.push(n.source.value);
        const fields = n.specifiers.map(s => `${JSON.stringify(s.imported.name)}: ${s.local.name}`);
        edits.push([n.start, n.end, `const { ${fields.join(', ')} } = loadStatic(${JSON.stringify(n.source.value)});`]);
      }
      if (n.type === 'FunctionDeclaration' && seams[n.id.name]) edits.push([n.body.start, n.body.end, `{ return seam.${seams[n.id.name]}(...arguments); }`]);
      if (n.type === 'VariableDeclaration') for (const d of n.declarations) if (seams[d.id.name]) edits.push([d.init.start, d.init.end, `seam.${seams[d.id.name]}`]);
    }
    walk(ast, n => { if (n.type === 'ImportExpression') { const path = n.source.value ?? (n.source.expressions?.length === 0 && n.source.quasis[0].value.cooked); assert.equal(typeof path, 'string'); imports.push(path); } });
    modules[file] = instrument(edit(source, edits), file) + `\nconst bundleExports = { ${Object.entries(exports).map(([name, binding]) => `${JSON.stringify(name)}: ${binding}`).join(', ')} };`;
    for (const path of imports) await read(path);
  }
  await read('./worker.mjs');
  return modules;
}
