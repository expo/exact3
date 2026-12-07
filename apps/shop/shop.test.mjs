import {afterAll, beforeAll, describe, expect, test} from 'bun:test';
import {cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {webPublisher} from '../../web/tests/support/browser.mjs';
import {documentFor} from '../../web/tests/routes-publication.mjs';

const app = import.meta.dir;
const read = file => JSON.parse(readFileSync(join(app, 'data', file + '.json'), 'utf8')).data;

test('all four search pages contain exactly the catalogue titles matching jacket', () => {
  const catalogue = new Map(read('home').products.nodes.map(card => [card.id, card]));
  for (let i = 1; i <= 4; i++) {
    const {nodes} = read(`collection-${i}`).collection.products;
    expect(nodes).toHaveLength(i === 4 ? 12 : 24);
    for (const card of nodes) {
      if (catalogue.has(card.id)) expect(catalogue.get(card.id)).toEqual(card);
      catalogue.set(card.id, card);
    }
  }
  const matches = [...catalogue.values()].filter(card => /jacket/i.test(card.title));
  expect(catalogue.size).toBe(85);
  expect(matches).toHaveLength(81);
  const results = [];
  for (let i = 1; i <= 4; i++) {
    const {nodes, pageInfo, totalCount} = read(`search-${i}`).search;
    expect(totalCount).toBe(matches.length);
    expect(nodes).toHaveLength(i === 4 ? 9 : 24);
    results.push(...nodes);
    expect(pageInfo).toEqual({hasNextPage: i < 4, endCursor: `jacket-${results.length}`});
  }
  const byId = (a, b) => a.id.localeCompare(b.id);
  expect(results.sort(byId)).toEqual(matches.sort(byId));
});

test('the reply check reports missing, edited and unexpected files in one run', () => {
  const copy = mkdtempSync(join(tmpdir(), 'shop-replies-'));
  try {
    const script = join(copy, 'generate_data.py');
    const data = join(copy, 'data');
    cpSync(join(app, 'generate_data.py'), script);
    cpSync(join(app, 'data'), data, {recursive: true});
    const check = () => Bun.spawnSync(['python3', script, '--check']);
    expect(check().exitCode).toBe(0);
    rmSync(join(data, 'search-4.json'));
    writeFileSync(join(data, 'home.json'), '{}\n');
    writeFileSync(join(data, 'unexpected.json'), '{}\n');
    const refused = check();
    expect(refused.exitCode).toBe(1);
    const diagnostic = refused.stderr.toString();
    expect(diagnostic).toContain('search-4.json: missing reply');
    expect(diagnostic).toContain('home.json: reply bytes differ');
    expect(diagnostic).toContain('unexpected.json: unexpected reply');
    expect(existsSync(join(data, 'search-4.json'))).toBe(false);
    expect(readFileSync(join(data, 'home.json'), 'utf8')).toBe('{}\n');
    expect(readFileSync(join(data, 'unexpected.json'), 'utf8')).toBe('{}\n');
  } finally {
    rmSync(copy, {recursive: true, force: true});
  }
});

describe('shop publication', () => {
  let browser, out;
  const publications = new Map();
  // The seed pages on every reach of the list's end, as if the last page had not failed.
  const unguarded = [
    ['    if !failed(nextCollection) {\n      pageCollection()\n    }\n', '    pageCollection()\n'],
    ['    if !failed(nextSearch) {\n      pageSearch()\n    }\n', '    pageSearch()\n'],
  ];
  beforeAll(async () => {
    out = mkdtempSync(join(tmpdir(), 'shop-publications-'));
    const seeded = join(out, 'seeded-app');
    cpSync(app, seeded, {recursive: true});
    let contract = readFileSync(join(seeded, 'app.contract'), 'utf8');
    for (const [from, to] of unguarded) {
      if (contract.split(from).length !== 2) throw Error(`the seed's text must occur once in app.contract: ${from}`);
      contract = contract.replace(from, to);
    }
    writeFileSync(join(seeded, 'app.contract'), contract);
    const exact = webPublisher();
    for (const [mode, source] of [['release', app], ['development', app], ['seeded', seeded]]) {
      const site = join(out, mode);
      const args = ['--static-web', 'build', source, '--out', site];
      if (mode === 'development') args.push('--dev');
      const build = Bun.spawnSync([exact, ...args]);
      if (build.exitCode !== 0) throw Error(build.stdout.toString() + build.stderr.toString());
      const routes = await Bun.file(join(site, 'routes.json')).json();
      publications.set(mode, Bun.serve({
        hostname: '127.0.0.1',
        port: 0,
        fetch(request) {
          const row = documentFor(routes, new URL(request.url).pathname);
          return new Response(Bun.file(join(site, row.document)), {status: row.status ?? 200});
        },
      }));
    }
    browser = await suiteBrowser('chromium');
  }, 120_000);
  afterAll(async () => {
    try {
      await browser?.close();
    } finally {
      for (const server of publications.values()) server.stop(true);
      if (out) rmSync(out, {recursive: true, force: true});
    }
  });

  async function visit(mode, path, reply, exercise, requests = []) {
    const context = await browser.newContext({viewport: {width: 390, height: 844}});
    const errors = [];
    try {
      await context.route('https://shop.example/**', async route => {
        const headers = {'access-control-allow-origin': '*'};
        if (new URL(route.request().url()).pathname !== '/api') {
          await route.fulfill({status: 204});
          return;
        }
        const {operationName, variables} = route.request().postDataJSON();
        requests.push({operationName, variables});
        await route.fulfill({...await reply(operationName, variables), headers});
      });
      const page = await context.newPage();
      page.setDefaultTimeout(5000);
      page.on('pageerror', error => errors.push(error.message));
      await page.goto(new URL(path, publications.get(mode).url).href);
      await exercise(page, requests);
      expect(errors).toEqual([]);
    } finally {
      await context.close();
    }
  }

  async function shown(page, id, label) {
    const node = page.getByTestId(id).filter({visible: true, hasText: label});
    await node.waitFor();
    return node;
  }

  const lists = [
    {operation: 'CollectionProducts', path: '/collection/outer-layers', list: 'product-grid',
      card: 'product-card', key: 'outer-layers', file: 'collection'},
    {operation: 'Search', path: '/search', list: 'search-results',
      card: 'search-result', key: 'jacket', file: 'search'},
  ];

  // The first page and the page after the second fail once each; Retry repeats each.
  function paging(mode, {operation, path, list, card, key, file}, requests = []) {
    const after = `${key}-48`;
    const failures = new Set([null, after]);
    return visit(mode, path, (name, variables) => {
      if (name === 'Home') return {json: {data: read('home')}};
      if (failures.delete(variables.after)) return {status: 503, body: 'Page unavailable'};
      const page = 1 + Number(variables.after?.split('-').at(-1) ?? 0) / 24;
      return {json: {data: read(`${file}-${page}`)}};
    }, async page => {
      if (file === 'search') await page.getByTestId('search-input').fill('jacket');
      await (await shown(page, 'error-retry', 'Retry')).click();
      await shown(page, `${card}-0`, 'Hearthline Jacket');
      const grid = page.getByTestId(list);
      const end = () => grid.evaluate(node => { node.scrollTop = node.scrollHeight; });
      const reply = read(`${file}-3`);
      const firstOfThird = (file === 'search' ? reply.search : reply.collection.products).nodes[0];
      await end();
      await page.getByTestId(`${card}-24`).waitFor();
      await end();
      await shown(page, 'error-retry', 'Retry');
      // The error row leaving the window re-arms the list's edge, so the end is reached
      // again with it last; that reach requests nothing, and only Retry repeats the page.
      await grid.evaluate(node => { node.scrollTop = 0; });
      await page.getByTestId('error-retry').waitFor({state: 'detached'});
      await end();
      const retry = await shown(page, 'error-retry', 'Retry');
      const response = page.waitForResponse(seen => {
        const request = seen.request();
        return request.method() === 'POST' && request.postDataJSON()?.operationName === operation;
      });
      await retry.click();
      await response;
      const cursors = requests.filter(row => row.operationName === operation)
        .map(row => row.variables.after);
      expect(cursors).toEqual([null, null, `${key}-24`, after, after]);
      await shown(page, `${card}-48`, firstOfThird.title);
      await grid.evaluate(node => { node.scrollTop = 0; });
      await shown(page, `${card}-0`, '$123.58');
    }, requests);
  }

  for (const mode of ['release', 'development']) {
    test(`${mode}: a missing product settles and Retry requests the same handle`, async () => {
      const started = Promise.withResolvers();
      const settle = Promise.withResolvers();
      await visit(mode, '/product/missing', async operation => {
        if (operation === 'Home') return {json: {data: read('home')}};
        started.resolve();
        await settle.promise;
        return {json: {data: read('product-missing')}};
      },
        async (page, requests) => {
          try {
            await started.promise;
            await page.getByTestId('back').filter({visible: true}).waitFor();
            expect(await page.getByTestId('loading').filter({visible: true}).count()).toBe(0);
            expect(await page.getByTestId('error-retry').filter({visible: true}).count()).toBe(0);
          } finally {
            settle.resolve();
          }
          const retry = await shown(page, 'error-retry', 'Retry');
          const response = page.waitForResponse(seen =>
            seen.request().method() === 'POST' && seen.request().postDataJSON()?.operationName === 'Product');
          await retry.click();
          await response;
          await shown(page, 'error-retry', 'Retry');
          expect(requests.filter(row => row.operationName === 'Product').map(row => row.variables))
            .toEqual([{handle: 'missing'}, {handle: 'missing'}]);
        });
    }, 20_000);

    for (const list of lists) {
      test(`${mode}: Retry repeats the failed ${list.file} page and appends its cards`, () => paging(mode, list), 20_000);
    }

    test(`${mode}: Start shopping resets Home tab to root from a deep collection stack`, async () => {
      await visit(mode, '/', (name, variables) => {
        if (name === 'Home') return {json: {data: read('home')}};
        if (name === 'CollectionProducts') return {json: {data: read('collection-1')}};
        return {json: {data: read('product-breakwater')}};
      }, async page => {
        await shown(page, 'best-seller-0', 'Breakwater Jacket');
        await page.getByTestId('collection-chip-0').click();
        await shown(page, 'product-card-0', 'Hearthline Jacket');
        expect(new URL(page.url()).pathname).toBe('/collection/outer-layers');
        await page.getByTestId('tab-cart').click();
        await shown(page, 'cart-empty', 'Your cart is empty');
        await page.getByTestId('start-shopping').click();
        await shown(page, 'best-seller-0', 'Breakwater Jacket');
        expect(new URL(page.url()).pathname).toBe('/');
      });
    }, 20_000);
  }

  for (const list of lists) {
    test(`seeded: a reach that repeats the failed ${list.file} page before Retry is refused`, async () => {
      const requests = [];
      const refused = await paging('seeded', list, requests).then(() => null, error => error);
      expect(refused?.name).toBe('TimeoutError');
      expect(refused.message).toContain("getByTestId('error-retry')");
      const repeats = requests.filter(row => row.operationName === list.operation && row.variables.after === `${list.key}-48`);
      expect(repeats).toHaveLength(2);
    }, 20_000);
  }
});
