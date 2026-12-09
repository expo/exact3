// An `--inline` build's entry chunk, safe verbatim inside `<script type="module">`, so the inline bytes are app.js's.
// HTML's script data state (HTML Living Standard §13.2.5): `</script`, in any case, can end the element, `<!--` enters
// the escaped state, where a later `<script` keeps `</script>` from ending it, and `-->` leaves it. None is written.
import { parseSync, Visitor } from 'rolldown/utils';

const HAZARD = /<!--|-->|<\/script/i;
// The one character of each hazard that is rewritten: `<` of `<!--` and `</script`, `>` of `-->`.
const HAZARD_CHAR = /<(?=!--|\/script)|(?<=--)>/gi;
const ESCAPED = { '<': 'x3c', '>': 'x3e' };

/** `code` with no `<!--`, `-->` or `</script` in any case. Inside a string, an untagged template or a regular
 * expression, the `<` that opens `<!--` or `</script` is written `\x3c` and the `>` that closes `-->` is written
 * `\x3e`, which each reads as the same character. A postfix `--` followed by `>` gets a space before the `>`.
 * A tag anywhere else (a tagged template's raw text, a comment) throws, as does a regular expression's `(?<!--`,
 * where `\x3c` would not parse. `parse` is Rolldown's, whose offsets are UTF-16 like `code`'s. */
const hasUnsafeLookbehind = slice => {
  for (let i = slice.indexOf('(?<!--'); i >= 0; i = slice.indexOf('(?<!--', i + 1)) {
    let slashes = 0;
    for (let j = i - 1; j >= 0 && slice[j] === '\\'; j--) slashes++;
    if (slashes % 2 === 0) return true;
  }
  return false;
};

export function safeInlineScript(code, fileName = 'app.js', parse = parseSync) {
  if (!HAZARD.test(code)) return code;
  const edits = [];
  const escapeRange = (from, to, regex) => {
    const slice = code.slice(from, to);
    if (!HAZARD.test(slice)) return;
    if (regex && hasUnsafeLookbehind(slice)) {
      throw new Error(`${fileName}: the regular expression ${slice} has a lookbehind (?<!-- that cannot be written safely inline; write it (?<!-{2}`);
    }
    edits.push([from, to, slice.replace(HAZARD_CHAR, (char, offset) => {
      // An escaped `\<` or `\>` keeps its backslash: `\` then `x3c`.
      let slashes = 0;
      for (let i = offset - 1; i >= 0 && slice[i] === '\\'; i--) slashes++;
      return (slashes % 2 ? '' : '\\') + ESCAPED[char];
    })]);
  };
  const tagged = new Set();
  new Visitor({
    TaggedTemplateExpression: node => { if (node.quasi) tagged.add(node.quasi); },
    Literal: node => {
      if (typeof node.value === 'string') escapeRange(node.start + 1, node.end - 1, false);
      else if (node.regex) escapeRange(node.start + 1, node.end, true);
    },
    TemplateLiteral: node => {
      if (tagged.has(node)) return;
      for (const q of node.quasis) escapeRange(q.start, q.end, false);
    },
    // `n-->0` is `n-- > 0`; written with the space, it holds no `-->`.
    UpdateExpression: node => {
      if (!node.prefix && node.operator === '--' && code[node.end] === '>') edits.push([node.end, node.end, ' ']);
    },
  }).visit(parse(fileName, code).program);
  let out = code;
  for (const [from, to, rep] of edits.sort((a, b) => b[0] - a[0])) out = out.slice(0, from) + rep + out.slice(to);
  if (HAZARD.test(out)) throw new Error(`${fileName}: the inline entry still holds an HTML script-data tag (</script, <!-- or -->) outside a string, template or regular expression`);
  return out;
}

/** A Rolldown plugin that makes each entry chunk safe after minification, so the file on disk is the inline text. */
export const inlineScript = () => ({ name: 'exact-inline-script', generateBundle(_, bundle) {
  for (const chunk of Object.values(bundle)) if (chunk.type === 'chunk' && chunk.isEntry) chunk.code = safeInlineScript(chunk.code, chunk.fileName);
} });
