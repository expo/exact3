import { test, expect } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseSync } from 'rolldown/utils';
import { safeInlineScript } from './inline-script.mjs';

// An `--inline` entry chunk is written so it is safe verbatim in `<script type="module">`: no `</script` in any case,
// no `<!--` and no `-->` (HTML's script data state), each in a string, a template or a regular expression written with
// `\x3c` or `\x3e`, and an operator `-->` spaced, with the values the code computes unchanged. `misescaped(escape)`
// names each case `escape` leaves unsafe or changes.
const scriptDataTag = /<!--|-->|<\/script/i;
const inlineCases = [
  ['string', 'const v = "a</script>b";', 'a</script>b'],
  ['upper case', 'const v = "</SCRIPT>";', '</SCRIPT>'],
  ['mixed case and a space', "const v = '</ScRiPt >';", '</ScRiPt >'],
  ['self-closing', 'const v = "</script/";', '</script/'],
  ['bare, at the end of a string', 'const v = "a</sCrIpT";', 'a</sCrIpT'],
  ['a longer tag name', 'const v = "</scripts>";', '</scripts>'],
  ['comment opener', 'const v = "<!-- <script>";', '<!-- <script>'],
  ['comment closer', 'const v = "a-->b";', 'a-->b'],
  ['both comment marks at once', 'const v = "<!-->";', '<!-->'],
  ['template', 'const v = `<!-- ${1} </SCRIPT> -->`;', '<!-- 1 </SCRIPT> -->'],
  ['escaped angle', 'const v = "\\<!--";', '<!--'],
  ['escaped backslash', 'const v = "\\\\<!--";', '\\<!--'],
  ['escaped closing angle', 'const v = "--\\>";', '-->'],
  ['regular expression', 'const v = /<!--|<\\/script>|-->/i.test("</SCRIPT>");', true],
  ['a closer in a regular expression', 'const v = /a-->/.exec("a-->")[0];', 'a-->'],
  ['escaped paren before ?<!-- in a regular expression', 'const v = [/\\(?<!--/.test("<!--"), /\\(?<!--/.test("(<!--")];', [true, true]],
  // Offsets are UTF-16: text of several bytes per character before the hazard moves no edit.
  ['non-ASCII text before a hazard', 'const a = "é😀日本"; const v = a + "</script>" + `😀<!--`;', 'é😀日本</script>😀<!--'],
  ['a postfix decrement compared', 'let i = 3, v = 0; for (; i-->0;) v++;', 3],
  ['a postfix decrement compared at least', 'let n = 2; const v = [n-->=2, n];', [true, 1]],
];
const misescaped = escape => inlineCases.filter(([, code, value]) => {
  let out;
  try { out = escape(code); } catch { return true; }
  return scriptDataTag.test(out) || JSON.stringify(new Function(`${out} return v;`)()) !== JSON.stringify(value);
}).map(([name]) => name);

test('an --inline entry holds no HTML script-data tag and computes what it did', () => {
  expect(misescaped(safeInlineScript)).toEqual([]);
  // A tag outside a string, template or regular expression cannot be escaped: the build refuses it.
  expect(() => safeInlineScript('const v = String.raw`</script>`;')).toThrow(/script-data tag/);
  expect(() => safeInlineScript('const v = String.raw`-->`;')).toThrow(/script-data tag/);
  expect(() => safeInlineScript('const v = a<!--b;')).toThrow(/script-data tag/);
  expect(() => safeInlineScript('/* --> */ const v = 1;')).toThrow(/script-data tag/);
  // `\x3c` in a lookbehind's `(?<!` would not parse, so the build names it and the spelling that works.
  expect(() => safeInlineScript('const v = /(?<!--)x/.test("-x");')).toThrow(/lookbehind \(\?<!-- .*\(\?<!-\{2\}/);
  expect(() => safeInlineScript('const v = /\\\\(?<!--)x/.test("\\\\-x");')).toThrow(/lookbehind \(\?<!-- .*\(\?<!-\{2\}/);
  const spelled = safeInlineScript('const v = /(?<!-{2})x/.test("--x");');
  expect(new Function(`${spelled} return v;`)()).toBe(false);
});

// The seed: the escaping as it was, `</script` in lower case alone, which the check above refuses.
test('seeded: escaping lower-case </script alone is refused', () => {
  expect(misescaped(code => code.replaceAll('</script', '<\\/script'))).toEqual([
    'upper case', 'mixed case and a space', 'bare, at the end of a string', 'comment opener', 'comment closer',
    'both comment marks at once', 'template', 'escaped angle', 'escaped backslash', 'regular expression',
    'a closer in a regular expression', 'escaped paren before ?<!-- in a regular expression', 'non-ASCII text before a hazard', 'a postfix decrement compared',
    'a postfix decrement compared at least',
  ]);
});

// The seed: a parser reporting UTF-8 byte offsets, which moves each edit after text of several bytes per character.
test('seeded: edits at UTF-8 byte offsets are refused', () => {
  const byteOffsets = (fileName, code) => {
    const at = i => new TextEncoder().encode(code.slice(0, i)).length;
    const remap = node => {
      if (Array.isArray(node)) return node.map(remap);
      if (!node || typeof node !== 'object') return node;
      const out = {};
      for (const [k, v] of Object.entries(node)) out[k] = (k === 'start' || k === 'end') && typeof v === 'number' ? at(v) : remap(v);
      return out;
    };
    return { program: remap(parseSync(fileName, code).program) };
  };
  expect(misescaped(code => safeInlineScript(code, 'app.js', byteOffsets))).toEqual(['non-ASCII text before a hazard']);
});

// A real `--inline` build: the app's text spells `<!--`, `<script>` and `</SCRIPT>` in several cases; the shell's entry
// holds app.js's bytes verbatim, and neither holds an HTML script-data tag.
test('an --inline build inlines app.js byte for byte, with no HTML script-data tag', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  const dir = realpathSync(mkdtempSync(resolve(tmpdir(), 'exact-inline-script-')));
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Inline', app: { id: 'test.inline', name: 'Inline' } }));
    writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    column\n      text "<!-- <script></script>" testId="a"\n      text "</SCRIPT> and </ScRiPt >" testId="b"\n');
    const out = resolve(dir, 'dist');
    const built = spawnSync(process.execPath, ['host/web-js/build.mjs', 'inline', '--out', out, '--inline', '--render', 'none'], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, encoding: 'utf8' });
    expect(built.status, built.stdout + built.stderr).toBe(0);
    const onDisk = readFileSync(resolve(out, 'app.js'), 'utf8'), html = readFileSync(resolve(out, 'index.html'), 'utf8');
    const open = '<script type="module">', start = html.lastIndexOf(open);
    expect(start).toBeGreaterThan(0);
    expect(html.slice(start + open.length, html.indexOf('</script>', start + open.length))).toBe(onDisk);
    expect(scriptDataTag.test(onDisk)).toBe(false);
    // The app's text is there, its `<!--` written `\x3c!--`.
    expect(onDisk).toContain('\\x3c!-- <script><\\/script>');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 600_000);
