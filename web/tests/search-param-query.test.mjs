import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const root = resolve(import.meta.dir, '../..');
const routesRs = readFileSync(resolve(root, 'web/src/routes.rs'), 'utf8');
const routeRequestsRs = readFileSync(resolve(root, 'web/src/route_requests.rs'), 'utf8');
const routeSessionJs = readFileSync(resolve(root, 'web/src/route-session.js'), 'utf8');
const routeWindowRs = readFileSync(resolve(root, 'web/src/route_window.rs'), 'utf8');
const routeUrlInputJs = readFileSync(resolve(root, 'web/src/route-url-input.js'), 'utf8');
const routeUrlEncodeJs = readFileSync(resolve(root, 'web/src/route-url-encode.js'), 'utf8');

function extractSearchParamExpr(source, pattern, entryExpr, nameExpr) {
  const match = source.match(pattern);
  expect(match, `missing SearchParam format in source`).not.toBeNull();
  return match[1]
    .replaceAll('{entry}', entryExpr)
    .replaceAll('{name}', nameExpr)
    .replaceAll('{}', nameExpr)
    .replaceAll('{{', '{')
    .replaceAll('}}', '}');
}

function evalSearchParam(jsExpr, url, name) {
  const entry = [0, 'home', url, 'home', [], ''];
  const fn = new Function('entry', 'name', 'routeTop', `return ${jsExpr};`);
  return fn(entry, name, () => entry);
}

function extractRouteQ() {
  const m = routeSessionJs.match(/\/\*id-queries\{\*\/([\s\S]*?)\/\*\}else\{\*\//);
  expect(m).not.toBeNull();
  return new Function(`${routeUrlInputJs}\n${m[1]}\nreturn routeQ;`)();
}

function extractRouteWinKey() {
  const m = routeWindowRs.match(/function routeWinKey\([\s\S]*?return routeWinOrigin\?[^\\]+/);
  expect(m).not.toBeNull();
  const body = m[0].replaceAll('{{', '{').replaceAll('}}', '}');
  return new Function(
    'routeWinIdQ',
    'routeWinOrigin',
    `${routeUrlInputJs}\n${routeUrlEncodeJs}\n${body}\nreturn routeWinKey;`
  );
}

const routesExpr = extractSearchParamExpr(
  routesRs,
  /SearchParam\s*=>\s*\{[\s\S]*?format!\("([^"]+)"\)/,
  'entry',
  'name'
);

const routeRequestsExpr = extractSearchParamExpr(
  routeRequestsRs,
  /Term::Query\(q\)\s*=>\s*format!\("([^"]+)",\s*quote\(q\)\)/,
  'routeTop()',
  'name'
);

test('routes.rs searchParam preserves values containing ? and =', () => {
  const url = '/login?next=/search?q=1&token=abc==&expr=a=b&url=https://a.test/?x=1&empty=&flag';
  expect(evalSearchParam(routesExpr, url, 'next')).toBe('/search?q=1');
  expect(evalSearchParam(routesExpr, url, 'token')).toBe('abc==');
  expect(evalSearchParam(routesExpr, url, 'expr')).toBe('a=b');
  expect(evalSearchParam(routesExpr, url, 'url')).toBe('https://a.test/?x=1');
  expect(evalSearchParam(routesExpr, url, 'empty')).toBe('');
  expect(evalSearchParam(routesExpr, url, 'missing')).toBe('');
  // Percent-encoded values with ? and = survive too.
  const encoded = '/login?next=%2Fsearch%3Fq%3D1&token=abc%3D%3D';
  expect(evalSearchParam(routesExpr, encoded, 'next')).toBe('/search?q=1');
  expect(evalSearchParam(routesExpr, encoded, 'token')).toBe('abc==');
  // First occurrence wins (URLSearchParams.get / exact_location::search_param_url parity).
  expect(evalSearchParam(routesExpr, '/?k=first&k=second', 'k')).toBe('first');
  // Malformed percent escape does not crash or corrupt other params.
  expect(evalSearchParam(routesExpr, '/?bad=%ZZ&q=ok', 'q')).toBe('ok');
});

test('route_requests.rs Term::Query preserves values containing ? and =', () => {
  const url = '/login?next=/a?b=1&token=abc==&expr=x=y=z';
  expect(evalSearchParam(routeRequestsExpr, url, 'next')).toBe('/a?b=1');
  expect(evalSearchParam(routeRequestsExpr, url, 'token')).toBe('abc==');
  expect(evalSearchParam(routeRequestsExpr, url, 'expr')).toBe('x=y=z');
  expect(evalSearchParam(routeRequestsExpr, '/?k=first&k=second', 'k')).toBe('first');
  expect(evalSearchParam(routeRequestsExpr, '/plain', 'next')).toBe('');
});

test('route-session.js routeQ preserves query values containing ? and =', () => {
  const routeQ = extractRouteQ();
  expect(routeQ('/notes/1?next=/a?b=1&token=abc==', 'next')).toBe('/a?b=1');
  expect(routeQ('/notes/1?next=/a?b=1&token=abc==', 'token')).toBe('abc==');
  expect(routeQ('/notes/1?rev=v1?x=2&other=1', 'rev')).toBe('v1?x=2');
  expect(routeQ('/notes/1?rev=v1?x=2&other=1', 'other')).toBe('1');
  expect(routeQ('/notes/1', 'rev')).toBeNull();
});

test('route_window.rs routeWinKey preserves query values containing ? and =', () => {
  const makeWinKey = extractRouteWinKey();
  const routeWinKey = makeWinKey({ note: [['next', ''], ['token', '']] }, 'https://app.test');
  const key = routeWinKey({ row: { name: 'note' }, url: '/notes/1?next=/a?b=1&token=abc==' }, 1);
  expect(key).toBe('https://app.test/notes/1?next=%2Fa%3Fb%3D1&token=abc%3D%3D');
});
