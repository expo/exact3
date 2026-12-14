import {expect, test} from 'bun:test';
import {copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {webPublisher} from './support/browser.mjs';

async function exercise(fixture, run) {
  const dir = mkdtempSync(join(tmpdir(), 'exact-routed-edit-'));
  let browser;
  try {
    const app = join(dir, 'app');
    mkdirSync(app);
    copyFileSync(new URL(`./routes/${fixture}.contract`, import.meta.url), join(app, 'app.contract'));
    writeFileSync(join(app, 'app.json'), JSON.stringify({name:'Edits', app:{id:'dev.exact.edits', name:'Edits'}}));
    browser = await suiteBrowser();
    for (const flags of [[], ['--dev']]) {
      const out = join(dir, flags.length ? 'development' : 'release');
      const built = Bun.spawnSync([webPublisher(process.env.EXACT_WEB_PUBLISHER), '--static-web', 'build', app, ...flags, '--out', out, '--json']);
      expect(built.exitCode, built.stdout.toString() + built.stderr.toString()).toBe(0);
      const page = await browser.newPage();
      try {
        page.setDefaultTimeout(5000);
        const serve = route => {
          const path = new URL(route.request().url()).pathname;
          return route.fulfill({path:join(out, path === '/' ? 'index.html' : path)});
        };
        await page.route('https://app.test/**', serve);
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await run(page, {
          serve,
          click: name => page.getByRole('button', {name, exact:true}).click(),
          show: text => page.getByText(text, {exact:true}).waitFor(),
          edit: name => page.getByRole('textbox', {name, exact:true}),
        });
        expect(errors).toEqual([]);
      } finally {
        await page.close();
      }
    }
  } finally {
    await browser?.close();
    rmSync(dir, {recursive:true, force:true});
  }
}

test('each mounted route supplies its captured ID and the edited value to a mutation', () =>
  exercise('captured-input-mutation', async page => {
    await page.route('https://tabs.example/**', route => route.fulfill({json:route.request().postDataJSON()}));
    await page.goto('https://app.test/');
    for (const [id, title] of [['a', 'First'], ['b', 'Second']]) {
      await page.getByRole('button', {name:'Product ' + id.toUpperCase()}).click();
      const [request] = await Promise.all([
        page.waitForRequest(req => req.method() === 'PATCH'),
        page.getByRole('textbox', {name:'Rename'}).fill(title),
      ]);
      expect(new URL(request.url()).pathname).toBe('/products/' + id);
      expect(request.postDataJSON()).toEqual({id, title});
      expect(await page.getByTestId('last').textContent()).toBe(id + ':' + title);
    }
  }), 45000);

test('two fixed child reads belong to each visit, including a second visit to the same URL', () =>
  exercise('visits', async (page, {click, show}) => {
    const log = [], held = [];
    await page.route('https://notes.example/**', route => {
      const id = Number(route.request().url().split('/').pop());
      log.push(id);
      const version = log.filter(item => item === id).length;
      const deliver = () => route.fulfill({json:{id, title:`Record ${id}-${version}`}});
      if (version === 3) held.push(deliver);
      else return deliver();
    });
    async function check(id, version = 1) {
      await show(`Record ${id}-${version}`);
      await show(`Record ${id + 10}-${version}`);
    }
    await page.goto('https://app.test/');
    await click('Open');
    await check(1);
    await click('Next');
    await check(2);
    await click('Next');
    await check(1, 2);
    await click('Back');
    await check(2);
    const requests = [1, 11].map(id => page.waitForRequest('https://notes.example/notes/' + id));
    await click('Next');
    await Promise.all(requests);
    await click('Back');
    await check(2);
    expect(held).toHaveLength(2);
    for (const deliver of held.reverse()) await deliver();
    await click('Back');
    await check(1);
    expect(log.sort((a,b) => a-b)).toEqual([1,1,1,2,11,11,11,12]);
  }), 45000);

test('an unresolved save outlives an editor without replaying an append or replacing a draft', () =>
  exercise('settings', async (page, {click, edit, show}) => {
    const writes = [], checks = [], reads = [];
    const rows = [null, {id:1,revision:1,summary:'A'}, {id:2,revision:1,summary:'B'}];
    const ledger = new Map();
    function decide({id, operation, base, field, value}) {
      if (!ledger.has(operation)) {
        const row = rows[id];
        const accept = row.revision === base;
        if (accept) {
          row.revision++;
          row.summary = field + '=' + value;
        }
        ledger.set(operation, {id, operation, decision:accept ? 'committed' : 'rejected', revision:row.revision});
      }
      return ledger.get(operation);
    }

    let release, delayedRead;
    await page.route('https://settings.example/**', route => {
      const request = route.request();
      const path = new URL(request.url()).pathname;
      if (path.startsWith('/read/')) {
        const id = Number(path.split('/').pop());
        reads.push(id);
        if (reads.length === 3) {
          delayedRead = () => route.fulfill({json:{id, revision:1, summary:'stale'}});
          return;
        }
        return route.fulfill({json:rows[id]});
      }
      const data = request.postDataJSON();
      if (path === '/append') {
        writes.push(data);
        if (data.operation === 1) {
          decide(data);
          release = () => route.abort('failed');
          return;
        }
        if (data.operation === 3) return route.abort('failed');
        return route.fulfill({json:decide(data)});
      }
      checks.push(data);
      if (checks.length === 1) return route.fulfill({json:{...ledger.get(1), operation:99}});
      const receipt = decide(data);
      if (checks.length === 3) return route.abort('failed');
      return route.fulfill({json:receipt});
    });
    await page.goto('https://app.test/');
    await click('Edit A');
    await show('Loaded 1 A');
    await edit('Name').fill('Alice');
    await click('Save name');
    await show('Sending 1 name');
    await click('Back');
    await click('Edit B');
    await show('Loaded 1 B');
    await edit('City').fill('Oslo');
    expect(await page.getByRole('button', {name:'Save city'}).count()).toBe(0);
    await release();
    await show('Unknown 1 name');
    await click('Resolve');
    await show('Unknown 1 name');
    await click('Resolve');
    await show('Saved 1 name');
    expect(await edit('City').inputValue()).toBe('Oslo');
    await click('Save city');
    await show('Saved 2 city');
    const asked = page.waitForRequest('https://settings.example/read/2');
    await click('Reload');
    await asked;
    await click('Reload');
    await show('Loaded 2 city=Oslo');
    await delayedRead();
    await edit('Unit').fill('kg');
    await click('Save unit');
    await show('Unknown 2 unit');
    await click('Resolve');
    await show('Unknown 2 unit');
    await click('Resolve');
    await show('Rejected 2 unit');
    expect(decide(writes[2]).decision).toBe('rejected');
    await edit('Goal').fill('10');
    await click('Save goal');
    await show('Saved 2 goal');
    expect(rows[2].revision).toBe(3);
    expect(reads).toEqual([1,2,2,2]);
    expect(writes.map(w => [w.id,w.operation,w.base,w.field,w.value])).toEqual([
      [1,1,1,'name','Alice'], [2,2,1,'city','Oslo'], [2,3,2,'unit','kg'], [2,4,2,'goal','10'],
    ]);
    expect(checks).toEqual([{id:1,operation:1},{id:1,operation:1},{id:2,operation:3},{id:2,operation:3}]);
  }), 45000);

test('two editors cannot both append against the same revision', () =>
  exercise('settings', async (page, {click, show, edit, serve}) => {
    const peer = await page.context().newPage();
    peer.setDefaultTimeout(5000);
    try {
      await peer.route('https://app.test/**', serve);
      const row = {id:1, revision:1, summary:'A'};
      const writes = [];
      let deliver;
      for (const editor of [page, peer]) {
        // Each connection has an independent operation namespace. Both edit the same row.
        await editor.route('https://settings.example/**', route => {
          const request = route.request();
          if (request.method() === 'GET') return route.fulfill({json:row});
          const {id, operation, base, value} = request.postDataJSON();
          writes.push({id, operation, base, value});
          const apply = () => {
            const accepted = base === row.revision;
            if (accepted) {
              row.summary = value;
              row.revision++;
            }
            return route.fulfill({json:{
              id, operation, revision:row.revision, decision:accepted ? 'committed' : 'rejected',
            }});
          };
          if (editor === page) deliver = apply;
          else return apply();
        });
        await editor.goto('https://app.test/');
        await editor.getByRole('button', {name:'Edit A'}).click();
        await editor.getByText('Loaded 1 A').waitFor();
      }
      await edit('Name').fill('Older');
      await Promise.all([page.waitForRequest('https://settings.example/append'), click('Save name')]);
      await peer.getByRole('textbox', {name:'Name'}).fill('Newer');
      await peer.getByRole('button', {name:'Save name'}).click();
      await peer.getByText('Saved 1 name').waitFor();
      await deliver();
      await show('Rejected 1 name');
      expect(await page.getByRole('button', {name:'Save name'}).count()).toBe(0);
      await click('Reload');
      await show('Loaded 2 Newer');
      expect(await edit('Name').inputValue()).toBe('Older');
      expect(writes).toEqual([
        {id:1, operation:1, base:1, value:'Older'},
        {id:1, operation:1, base:1, value:'Newer'},
      ]);
    } finally {
      await peer.close();
    }
  }), 45000);

// These are the producer's expected runs. Preserve spaces before each tab.
const vectors = (await Bun.file(new URL('../../markdown/tests/replies.tsv', import.meta.url)).text())
  .trimEnd().split('\n').map(line => line.split('\t').slice(1).map(field => {
    const cut = field.indexOf(':');
    const style = field.slice(0, cut);
    return {text:field.slice(cut + 1), strong:style === 'strong', code:style === 'code'};
  }));

test('history commits contiguous pages, bounds retention and restarts only by explicit snapshot', () =>
  exercise('replies', async (page, {click, show}) => {
    const entry = (seq, runs = vectors[1]) => ({seq, subject:'Build', runs});
    const endpoint = 'https://history.example/page';
    let answer, release;
    // Split the response the host reads inside a UTF-8 code point.
    await page.addInitScript(url => {
      const fetch = window.fetch;
      window.fetch = async (...args) => {
        const response = await fetch(...args);
        if (args[0] !== url || window.splitAt) return response;
        const bytes = new Uint8Array(await response.arrayBuffer());
        window.splitAt = bytes.indexOf(0xc3) + 1;
        return new Response(new ReadableStream({
          start(c) {
            c.enqueue(bytes.slice(0, window.splitAt));
            c.enqueue(bytes.slice(window.splitAt));
            c.close();
          },
        }), {headers:response.headers});
      };
    }, endpoint);
    const requests = [];
    await page.route(endpoint, route => {
      const data = route.request().postDataJSON();
      requests.push(data);
      if (answer === null) {
        release = () => route.fulfill({json:{...data, entries:[entry(2)], more:false, expired:false, current:data.feed}});
        return;
      }
      if (answer === 'drop') return route.abort('failed');
      return route.fulfill({json:{...data, more:false, expired:false, current:data.feed, ...answer}});
    });
    await page.goto('https://app.test/');
    async function load(button, response, status) {
      answer = response;
      const [request] = await Promise.all([page.waitForRequest(endpoint), click(button)]);
      await show(status);
      return request.postDataJSON();
    }
    const row = seq => page.getByTestId('entry-' + seq);
    const entries = Array.from({length:8}, (_, i) => entry(i + 1, vectors[i]));
    expect(await load('Refresh', {entries, more:true}, 'Loaded')).toEqual({feed:'first',after:0,snapshot:false});
    await show('Feed first at 8');
    expect(await page.evaluate(() => window.splitAt)).toBeGreaterThan(0);
    expect(await row(1).textContent()).toBe('BuildReady for café');
    expect(await row(2).textContent()).toBe('BuildChanged 🐚');
    expect(await row(3).textContent()).toBe('Build<b>literal</b>');
    expect(await row(4).textContent()).toBe('Build[link](https://example.org)');
    expect(await page.locator('a, b').count()).toBe(0);
    expect(await row(1).getByText('Ready').evaluate(el => getComputedStyle(el).fontWeight)).toBe('700');
    expect(await row(1).getByText('café').evaluate(el => getComputedStyle(el).fontFamily)).toContain('monospace');
    expect(await load('More', {entries:[entry(9)]}, 'Loaded')).toEqual({feed:'first',after:8,snapshot:false});
    await show('Feed first at 9');
    expect(await row(1).count()).toBe(0);
    expect(await row(2).count()).toBe(1);
    await load('Refresh', {entries:[]}, 'Up to date');
    for (const bad of [
      {entries:[entry(9)]}, {entries:[entry(11)]}, {entries:[entry(10),entry(10)]},
      {entries:[entry(10.5)]}, {entries:[],more:true}, {entries:[entry(10)],after:8},
      {entries:[entry(10)],current:'second'}, {entries:[entry(10,[])]},
      {entries:[entry(10,Array(33).fill(vectors[0][0]))]},
      {entries:[entry(10,[{...vectors[0][0],text:'x'.repeat(2049)}])]},
      {entries:Array.from({length:9}, (_,i) => entry(i + 10))},
    ]) {
      expect((await load('Refresh', bad, 'Invalid page')).after).toBe(9);
      expect(await row(10).count()).toBe(0);
    }
    await load('Refresh', {entries:[{seq:10}]}, 'Read failed');
    await load('Refresh', 'drop', 'Read failed');
    await load('Refresh', {entries:[], expired:true}, 'History expired');
    await load('Snapshot', {entries:[entry(1)]}, 'Invalid page');
    await show('Feed first at 9');
    expect(await row(9).count()).toBe(1);
    expect(await load('Snapshot', {entries:[entry(1)], current:'second'}, 'Loaded'))
      .toEqual({feed:'first',after:9,snapshot:true});
    await show('History replaced');
    await show('Feed second at 1');
    expect(await row(9).count()).toBe(0);
    answer = null;
    await Promise.all([page.waitForRequest(endpoint), click('Refresh')]);
    await show('Loading');
    expect(requests.at(-1)).toEqual({feed:'second',after:1,snapshot:false});
    await page.reload();
    await show('Feed first at 0');
    await release();
    expect(await row(2).count()).toBe(0);
  }), 45000);
