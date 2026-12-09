// A module of the tree with `edits` made to its source, for a test's seeds: written to a directory of its own, never
// into the tree, with each relative import and `import.meta.url` (found by parsing, never by searching text) naming
// the original's, and removed once loaded. Each anchor must match once.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseSync } from 'rolldown/utils';

export async function seededModule(from, edits) {
  const name = basename(from);
  let source = readFileSync(from, 'utf8');
  for (const [anchor, to] of edits) {
    const parts = source.split(anchor);
    if (parts.length !== 2) throw new Error(`seed anchor in ${name} must match once: ${anchor}`);
    source = parts.join(to);
  }
  const parsed = parseSync(name, source), spans = [];
  if (parsed.errors.length) throw new Error(`seeded ${name}: ${JSON.stringify(parsed.errors)}`);
  const visit = node => {
    if (Array.isArray(node)) return node.forEach(visit);
    if (!node || typeof node !== 'object') return;
    const specifier = /^(ImportDeclaration|ExportNamedDeclaration|ExportAllDeclaration|ImportExpression)$/.test(node.type) ? node.source : null;
    if (specifier?.type === 'Literal' && /^\.\.?\//.test(specifier.value))
      spans.push([specifier.start, specifier.end, JSON.stringify(pathToFileURL(resolve(dirname(from), specifier.value)).href)]);
    if (node.type === 'MemberExpression' && node.object?.type === 'MetaProperty' && !node.computed && node.property.name === 'url')
      return spans.push([node.start, node.end, JSON.stringify(pathToFileURL(from).href)]);
    for (const value of Object.values(node)) if (value && typeof value === 'object') visit(value);
  };
  visit(parsed.program);
  for (const [at, end, text] of spans.sort((a, b) => b[0] - a[0])) source = source.slice(0, at) + text + source.slice(end);
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-seeded-module-')), file = resolve(dir, name);
  writeFileSync(file, source);
  try { return await import(pathToFileURL(file).href); } finally { rmSync(dir, { recursive: true, force: true }); }
}
