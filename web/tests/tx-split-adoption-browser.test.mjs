import {test, expect} from 'bun:test';
import {existsSync, mkdtempSync, readFileSync, rmSync, statSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';

const root = resolve(import.meta.dir, '../..');

function instrumentColdActivation(html) {
  let done = false;
  return html.replace(/<script>([\s\S]*?)<\/script>/g, (full, body) => {
    if (body.length < 3000 || done) return full;
    done = true;
    let out =
      'window.__TX={adoptCalls:0,adoptBails:0,coldHits:0,patchFresh:0,patchFreshHead:0,viewCalls:0,identityHits:0,attrLoops:0,preButtons:Array.from(document.querySelectorAll("button")),preArticles:Array.from(document.querySelectorAll("article"))};\n' +
      body;
    out = out.replace(
      'function adopt(parent,rows){',
      'function adopt(parent,rows){if(parent===r)window.__TX.adoptCalls++;',
    );
    out = out.replace(
      'if(children.length!==rows.length)return;',
      'if(children.length!==rows.length){window.__TX.adoptBails++;return;}',
    );
    out = out.replace(
      'if(k.length===live.length){coldKids=k;rows=live;}',
      'if(k.length===live.length){window.__TX.coldHits++;coldKids=k;rows=live;}',
    );
    out = out.replace(
      'if(node&&node._row===row){',
      'if(node&&node._row===row){window.__TX.identityHits++;',
    );
    out = out.replace(
      'for(const name in row.attrs){const value=row.attrs[name];',
      'window.__TX.attrLoops++;for(const name in row.attrs){const value=row.attrs[name];',
    );
    out = out.replace(
      'const fresh=!node;',
      'const fresh=!node;if(fresh){if(row.attrs?.["data-head"]!==undefined)window.__TX.patchFreshHead++;else window.__TX.patchFresh++;}',
    );
    out = out.replace(
      'prepared=view();',
      'window.__TX.viewCalls++;prepared=view();',
    );
    return `<script>${out}</script>`;
  });
}

function extractBootModule(html, dir) {
  const m = html.match(/<script type="importmap">([\s\S]*?)<\/script>/);
  if (!m) return null;
  const map = JSON.parse(m[1]);
  const entries = Object.entries(map.integrity || {});
  if (entries.length !== 1) return null;
  const path = entries[0][0].replace(/^\//, '');
  const full = join(dir, path);
  return existsSync(full) ? {path, src: readFileSync(full, 'utf8')} : null;
}

test('Waves 0-2 & Cold-Dormant Wake-Up, fast /order hydration, zero SSR destruction, parallel deferred nav, hoisted sibling mutations, SRI tamper refusal, and offline Back', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-tx-split-w2-'));
  let browser, server;
  try {
    const child = Bun.spawn(
      ['cargo', 'test', '-q', '-p', 'exact-static-web', '--test', 'tx_split_adoption', 'build_tx_split_storefront_fixture', '--', '--nocapture'],
      {cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0', EXACT_TX_SPLIT_OUT: dir}, stdout: 'pipe', stderr: 'inherit'},
    );
    const out = await new Response(child.stdout).text();
    expect(await child.exited, out).toBe(0);

    // 1. Static assertions on emitted HTML + Cold-Dormant boot modules (+ ).
    const homeHtml = readFileSync(join(dir, 'index.html'), 'utf8');
    const orderHtml = readFileSync(join(dir, 'order/index.html'), 'utf8');
    const cateringHtml = readFileSync(join(dir, 'catering/index.html'), 'utf8');
    const inlineScripts = (html) => [...html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
    const mainScript = (html) => inlineScripts(html).find((s) => s.length > 1500);
    const homeDoorJs = mainScript(homeHtml);
    const cateringDoorJs = mainScript(cateringHtml);
    const orderJs = mainScript(orderHtml);

    // `/` and `/catering` (no reactive Each, no tabs) use Cold-Dormant Wake-Up:
    // compact inline Wake-Up Door (< 3.2 KB raw), single-entry SRI importmap in <head>,
    // and full session activation in SRI-verified regions/<boot>.js with Merkle-chained hashes.
    const homeBoot = extractBootModule(homeHtml, dir);
    const cateringBoot = extractBootModule(cateringHtml, dir);
    expect(homeBoot, '/ extracts cold boot module').not.toBeNull();
    expect(cateringBoot, '/catering extracts cold boot module').not.toBeNull();
    expect(homeDoorJs.length, '/ inline Wake-Up Door stays compact').toBeLessThan(3200);
    expect(cateringDoorJs.length, '/catering inline Wake-Up Door stays compact').toBeLessThan(3200);
    expect(homeHtml.includes('data-k="n'), '/ strips redundant cold data-k="n..."').toBe(false);
    expect(cateringHtml.includes('data-k="n'), '/catering strips redundant cold data-k="n..."').toBe(false);
    expect(homeBoot.src.includes('regionHashes='), '/ boot module embeds Merkle-chained chunk hashes').toBe(true);
    expect(cateringBoot.src.includes('regionHashes='), '/catering boot module embeds Merkle-chained chunk hashes').toBe(true);

    // `/order` (reactive Each + tabs) stays eager 0-RTT inline with fast
    // cold-boot scopeRetire, flat each loop, and zero-JSON.parse nested keys.
    expect(extractBootModule(orderHtml, dir), '/order keeps multi-entry importmap (eager 0-RTT inline)').toBeNull();
    expect(orderJs.includes('function addAll(s)'), '/order specializes scopeRetire cold-boot fast path').toBe(true);
    expect(orderJs.includes('JSON.parse(parentKey'), '/order eliminates JSON.parse in nested each keys').toBe(false);

    for (const [label, html, js] of [
      ['/', homeHtml, homeBoot.src],
      ['/order', orderHtml, orderJs],
      ['/catering', cateringHtml, cateringBoot.src],
    ]) {
      const headEnd = html.indexOf('</head>');
      const mapPos = html.indexOf('<script type="importmap">');
      expect(mapPos, `${label} importmap present`).toBeGreaterThan(0);
      expect(mapPos, `${label} importmap inside <head>`).toBeLessThan(headEnd);
      // Wave 1: dead resource & queue/parallel helpers pruned.
      expect(js.includes('function gates('), `${label} omits dead gates()`).toBe(false);
      expect(js.includes('function conclude('), `${label} omits dead conclude()`).toBe(false);
      expect(js.includes('function basis('), `${label} omits dead basis()`).toBe(false);
      // Wave 2A: keyed keep-markers emitted.
      expect(js.includes('keep:1'), `${label} emits keyed keep-markers`).toBe(true);
      // Wave 2B: full router & URL prelude deferred to regions/nav-<hash>.js.
      expect(js.includes('function routeMove('), `${label} defers routeMove`).toBe(false);
      expect(js.includes('function urlDecode('), `${label} defers urlDecode prelude`).toBe(false);
      expect(js.includes('regionNavPath='), `${label} wires deferred nav chunk`).toBe(true);
    }

    // Wave 1 + Wave 2A: `/` omits full catalog AND static featured copy!
    expect(homeHtml.includes('CATALOG_MARKER_5'), '/ HTML omits full catalog d1').toBe(false);
    expect(homeBoot.src.includes('CATALOG_MARKER_5'), '/ boot omits full catalog d1').toBe(false);
    expect(homeBoot.src.includes('CATALOG_MARKER_0'), '/ boot elides static featured cards into keep:1').toBe(false);
    expect(cateringHtml.includes('CATALOG_MARKER_5'), '/catering omits full catalog d1').toBe(false);
    expect(cateringBoot.src.includes('CATALOG_MARKER_5'), '/catering boot omits full catalog d1').toBe(false);
    expect(orderHtml.includes('CATALOG_MARKER_5'), '/order retains full catalog d1').toBe(true);

    // Wave 2C: sibling mutation endpoints hoisted out of cold documents!
    expect(homeBoot.src.includes('/api/vip'), '/ keeps own vip mutation').toBe(true);
    expect(homeBoot.src.includes('/api/order'), '/ hoists sibling order mutation').toBe(false);
    expect(homeBoot.src.includes('/api/catering'), '/ hoists sibling catering mutation').toBe(false);
    expect(orderJs.includes('/api/order'), '/order keeps own order mutation').toBe(true);
    expect(orderJs.includes('/api/vip'), '/order hoists sibling vip mutation').toBe(false);
    // Wave 3: `/order` excludes cold-absent modal `modifierNotes` and admits ordered early input!
    expect(orderHtml.includes('data-submit'), '/order admits ordered early input via cold-absent modal exclusion').toBe(true);
    expect(orderJs.includes('drain(') || orderJs.includes('controlActivate('), '/order links ordered early-input activation').toBe(true);

    let offline = false;
    let tamperBoot = false;
    let regionRequests = [];
    server = Bun.serve({
      hostname: '127.0.0.1',
      port: 0,
      async fetch(req) {
        const pathname = new URL(req.url).pathname;
        if (offline) {
          regionRequests.push({pathname, t: performance.now(), blocked: true});
          return new Response('offline', {status: 503});
        }
        if (pathname.startsWith('/regions/')) {
          regionRequests.push({pathname, t: performance.now(), blocked: false});
          // Simulate 40 ms network delay so parallel vs serial fetch timestamps are clearly distinct!
          await new Promise((r) => setTimeout(r, 40));
          if (tamperBoot && pathname === '/' + homeBoot.path) {
            return new Response('window.__TAMPERED=true;export default function(){};', {
              headers: {'content-type': 'application/javascript; charset=utf-8'},
            });
          }
        }
        let fp = join(dir, pathname === '/' ? 'index.html' : pathname.slice(1));
        if (existsSync(fp) && statSync(fp).isDirectory()) fp = join(fp, 'index.html');
        if (!existsSync(fp)) return new Response('not found', {status: 404});
        const ext = extname(fp);
        if (ext === '.html') {
          return new Response(instrumentColdActivation(readFileSync(fp, 'utf8')), {
            headers: {'content-type': 'text/html; charset=utf-8'},
          });
        }
        return new Response(readFileSync(fp), {
          headers: {'content-type': ext === '.js' ? 'application/javascript; charset=utf-8' : 'application/octet-stream'},
        });
      },
    });
    browser = await cdpBrowser();

    async function openPage(route) {
      const {targetId, sessionId} = await browser.page();
      const call = (m, p) => browser.cdp.send(m, p, sessionId);
      const evaluate = async (expression) => {
        const r = await call('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true});
        if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
        return r.result.value;
      };
      await call('Page.enable');
      await call('Page.navigate', {url: server.url.origin + route});
      await new Promise((res) => setTimeout(res, 150));
      return {targetId, evaluate};
    }

    // 2A. In-memory lazy 0-RTT cold activation check on `/order`:
    // zero work on cold load, then synchronous 0-fetch single-pass coldPatch with 0 data-k writes on first gesture.
    {
      regionRequests = [];
      const {targetId, evaluate} = await openPage('/order');
      try {
        const cold = await evaluate(`(() => {
          const tx = window.__TX;
          const postButtons = Array.from(document.querySelectorAll('button'));
          const postArticles = Array.from(document.querySelectorAll('article'));
          return {
            adoptCalls: tx.adoptCalls,
            adoptBails: tx.adoptBails,
            coldHits: tx.coldHits,
            viewCalls: tx.viewCalls,
            patchFresh: tx.patchFresh,
            attrLoops: tx.attrLoops,
            buttonsSame: tx.preButtons.length === postButtons.length && tx.preButtons.every((b, i) => b === postButtons[i]),
            articlesSame: tx.preArticles.length === postArticles.length && tx.preArticles.every((a, i) => a === postArticles[i]),
          };
        })()`);
        console.info('lazy cold /order:', cold);
        expect(regionRequests.length, 'cold /order fetches 0 region chunks').toBe(0);
        expect(cold.adoptCalls).toBe(0);
        expect(cold.adoptBails).toBe(0);
        expect(cold.viewCalls, 'lazy /order defers view() until first gesture').toBe(0);
        expect(cold.coldHits).toBe(0);
        expect(cold.patchFresh).toBe(0);
        expect(cold.attrLoops).toBe(0);
        expect(cold.buttonsSame).toBe(true);
        expect(cold.articlesSame).toBe(true);

        const woke = await evaluate(`(() => {
          const tx = window.__TX;
          let dataKMuts = 0;
          const mo = new MutationObserver(() => {});
          mo.observe(document.body, {attributes: true, attributeFilter: ['data-k'], subtree: true});
          document.querySelector('button').dispatchEvent(new Event('pointerdown', {bubbles: true}));
          dataKMuts = mo.takeRecords().length;
          mo.disconnect();
          const postButtons = Array.from(document.querySelectorAll('button'));
          const postArticles = Array.from(document.querySelectorAll('article'));
          return {
            coldHits: tx.coldHits,
            viewCalls: tx.viewCalls,
            patchFresh: tx.patchFresh,
            attrLoops: tx.attrLoops,
            dataKMuts,
            buttonsSame: tx.preButtons.length === postButtons.length && tx.preButtons.every((b, i) => b === postButtons[i]),
            articlesSame: tx.preArticles.length === postArticles.length && tx.preArticles.every((a, i) => a === postArticles[i]),
          };
        })()`);
        console.info('synchronous pointerdown wake /order:', woke);
        expect(regionRequests.length, 'in-memory wake /order fetches 0 region chunks').toBe(0);
        expect(woke.viewCalls).toBe(1);
        expect(woke.coldHits).toBeGreaterThan(0);
        expect(woke.patchFresh).toBe(0);
        expect(woke.attrLoops).toBe(0);
        expect(woke.dataKMuts, 'coldPatch uses in-memory _k with 0 data-k DOM writes').toBe(0);
        expect(woke.buttonsSame).toBe(true);
        expect(woke.articlesSame).toBe(true);
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 2B. Cold-Dormant Wake-Up on `/` & `/catering`: 0 fetches on cold load, wakes cleanly on
    // typing + submit / button click while preserving SSR DOM identity and typed drafts!
    {
      regionRequests = [];
      const {targetId, evaluate} = await openPage('/');
      try {
        expect(regionRequests.length, 'cold / fetches 0 region chunks while dormant').toBe(0);
        const wakeRes = await evaluate(`(async () => {
          const preBtns = Array.from(document.querySelectorAll('button'));
          const preArts = Array.from(document.querySelectorAll('article'));
          let posted = null;
          const origFetch = window.fetch;
          window.fetch = async (url, opts) => {
            if (String(url).includes('/api/vip')) {
              posted = {url: String(url), method: opts?.method, body: opts?.body};
              return new Response(JSON.stringify({ok: true, message: 'VIP joined'}), {
                status: 200,
                headers: {'content-type': 'application/json'},
              });
            }
            return origFetch(url, opts);
          };
          const inp = document.querySelector('[data-testid="vip-input"]');
          inp.value = 'guest@storefront.example';
          inp.dispatchEvent(new Event('input', {bubbles: true}));
          document.querySelector('[data-testid="vip-submit"]').click();
          await new Promise((r) => setTimeout(r, 220));
          window.fetch = origFetch;
          const postBtns = Array.from(document.querySelectorAll('button'));
          const postArts = Array.from(document.querySelectorAll('article'));
          return {
            posted,
            status: document.querySelector('[data-testid="vip-status"]')?.textContent,
            buttonsSame: preBtns.length === postBtns.length && preBtns.every((b, i) => b === postBtns[i]),
            articlesSame: preArts.length === postArts.length && preArts.every((a, i) => a === postArts[i]),
          };
        })()`);
        console.info('wake / VIP form:', wakeRes, 'fetches:', regionRequests.map((r) => r.pathname));
        expect(regionRequests.length, 'waking / fetches only its boot module').toBe(1);
        expect(regionRequests[0].pathname).toBe('/' + homeBoot.path);
        expect(wakeRes.buttonsSame, 'waking / adopts SSR buttons in place').toBe(true);
        expect(wakeRes.articlesSame, 'waking / adopts SSR articles in place').toBe(true);
        expect(wakeRes.posted?.url).toBe('https://storefront.example/api/vip');
        expect(wakeRes.status).toBe('VIP joined');
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 2C. Seeded W1 SRI tamper refusal on Cold-Dormant boot module: tampered regions/<boot>.js
    // MUST NOT execute, and clicking `<a href="/order">` falls back to location.assign('/order').
    {
      tamperBoot = true;
      regionRequests = [];
      const {targetId, evaluate} = await openPage('/');
      try {
        await evaluate(`document.querySelector('[data-testid="nav-order"]').click()`);
        await new Promise((res) => setTimeout(res, 350));
        const res = await evaluate(`({tampered: !!window.__TAMPERED, path: location.pathname, cards: document.querySelectorAll('[data-testid="menu-card"]').length})`);
        console.info('tampered boot fallback:', res);
        expect(res.tampered, 'tampered boot module must never execute').toBe(false);
        expect(res.path, 'tampered boot falls back safely to full navigation').toBe('/order');
        expect(res.cards).toBe(16);
      } finally {
        tamperBoot = false;
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 3. Cold-Dormant Wake-Up SPA navigation `/` -> `/order` + parallel route/nav fetch + hoisted mutation + modal!
    {
      regionRequests = [];
      const {targetId, evaluate} = await openPage('/');
      try {
        expect(regionRequests.length, 'cold / starts with 0 fetches').toBe(0);
        await evaluate(`window.__SAME_DOC='live';document.querySelector('[data-testid="nav-order"]').click()`);
        await new Promise((res) => setTimeout(res, 350));
        expect(regionRequests.length, 'boot + parallel (nav + order + home) fetched once').toBe(4);
        const navPhase = regionRequests.slice(1);
        const spreadMs = Math.max(...navPhase.map((r) => r.t)) - Math.min(...navPhase.map((r) => r.t));
        console.info('wake + parallel nav spread (ms):', spreadMs.toFixed(2), regionRequests.map((r) => r.pathname));
        expect(spreadMs, 'nav + dest + cold must fetch in parallel (< 25 ms under 40 ms server delay)').toBeLessThan(25);
        const navRes = await evaluate(`(() => {
          const cards = document.querySelectorAll('[data-testid="menu-card"]').length;
          document.querySelector('[data-testid="customize-btn"]')?.click();
          const modalTitle = document.querySelector('[data-testid="modal-title"]')?.textContent;
          document.querySelector('[data-testid="modal-add"]')?.click();
          const cartCount = document.querySelector('[data-testid="cart-count"]')?.textContent;
          return {sameDoc: window.__SAME_DOC, path: location.pathname, cards, modalTitle, cartCount};
        })()`);
        expect(navRes.sameDoc).toBe('live');
        expect(navRes.path).toBe('/order');
        expect(navRes.cards).toBe(16);
        expect(navRes.modalTitle).toBe('Whipped Ricotta');
        expect(navRes.cartCount).toBe('Items: 1');

        // Verify hoisted sibling mutation `postOrder` fires, decodes, and runs `afterOrder` after SPA nav!
        const mutRes = await evaluate(`(async () => {
          let posted = null;
          const origFetch = window.fetch;
          window.fetch = async (url, opts) => {
            if (String(url).includes('/api/order')) {
              posted = {url: String(url), method: opts?.method, body: opts?.body};
              return new Response(JSON.stringify({ok: true, message: 'Order confirmed'}), {
                status: 200,
                headers: {'content-type': 'application/json'},
              });
            }
            return origFetch(url, opts);
          };
          const nameInput = document.querySelector('[data-testid="checkout-name"]');
          nameInput.value = 'Pat';
          nameInput.dispatchEvent(new Event('input', {bubbles: true}));
          document.querySelector('[data-testid="checkout-submit"]')?.click();
          await new Promise((r) => setTimeout(r, 80));
          window.fetch = origFetch;
          return {
            posted,
            orderStatus: document.querySelector('[data-testid="order-status"]')?.textContent,
            cartCount: document.querySelector('[data-testid="cart-count"]')?.textContent,
          };
        })()`);
        expect(mutRes.posted?.url).toBe('https://storefront.example/api/order');
        expect(mutRes.posted?.method).toBe('POST');
        expect(mutRes.orderStatus).toBe('Order confirmed');
        expect(mutRes.cartCount).toBe('Items: 0');
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 4. Offline Back traversal (LLP 1177.022 I2): /order -> / -> OFFLINE -> history.back() -> /order!
    {
      regionRequests = [];
      const {targetId, evaluate} = await openPage('/order');
      try {
        await evaluate(`window.__SAME_DOC='live';document.querySelector('[data-testid="nav-home"]').click()`);
        await new Promise((res) => setTimeout(res, 300));
        expect(await evaluate('location.pathname')).toBe('/');
        expect(await evaluate('document.querySelectorAll("[data-testid=featured-card]").length')).toBe(3);

        // Sever network completely before pressing Back!
        offline = true;
        regionRequests = [];
        await evaluate('history.back()');
        await new Promise((res) => setTimeout(res, 200));
        const backRes = await evaluate(`(() => {
          const header = !!document.querySelector('[data-testid="site-header"]');
          const banner = !!document.querySelector('[data-testid="order-banner"]');
          const footer = !!document.querySelector('[data-testid="site-footer"]');
          const cards = document.querySelectorAll('[data-testid="menu-card"]').length;
          document.querySelector('[data-testid="customize-btn"]')?.click();
          const modalTitle = document.querySelector('[data-testid="modal-title"]')?.textContent;
          return {sameDoc: window.__SAME_DOC, path: location.pathname, header, banner, footer, cards, modalTitle};
        })()`);
        console.info('Offline Back / -> /order:', backRes, 'fetches during Back:', regionRequests.length);
        expect(regionRequests.length, 'Offline Back must perform 0 network fetches (LLP 1177.022 I2)').toBe(0);
        expect(backRes.sameDoc).toBe('live');
        expect(backRes.path).toBe('/order');
        expect(backRes.header && backRes.banner && backRes.footer).toBe(true);
        expect(backRes.cards).toBe(16);
        expect(backRes.modalTitle).toBe('Whipped Ricotta');
      } finally {
        offline = false;
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(dir, {recursive: true, force: true});
  }
}, 120000);

test('Request/resource tx_split (control-free Home -> PDP + live resource + mutation + Back), fresh-mount patch (SVG + disabled + dataset.k), and intrinsic <img> CSS geometry preservation', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-tx-browser-'));
  let browser, server;
  try {
    const child = Bun.spawn(
      ['cargo', 'test', '-q', '-p', 'exact-static-web', '--test', 'tx_split_adoption', 'build_tx_split_browser_fixtures', '--', '--nocapture'],
      {cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0', EXACT_TX_BROWSER_OUT: dir}, stdout: 'pipe', stderr: 'inherit'},
    );
    const out = await new Response(child.stdout).text();
    expect(await child.exited, out).toBe(0);

    const shopDir = join(dir, 'shop');
    const boardDir = join(dir, 'board');
    const imgsDir = join(dir, 'imgs');
    const shopRoutes = JSON.parse(readFileSync(join(shopDir, 'routes.json'), 'utf8'));

    let currentRoot = shopDir;
    server = Bun.serve({
      hostname: '127.0.0.1',
      port: 0,
      fetch(req) {
        const pathname = new URL(req.url).pathname;
        let fp = join(currentRoot, pathname === '/' ? 'index.html' : pathname.slice(1));
        if (existsSync(fp) && statSync(fp).isDirectory()) fp = join(fp, 'index.html');
        if (!existsSync(fp) && currentRoot === shopDir) {
          const headEntry = shopRoutes.find((r) => r.url === pathname && r.document);
          if (headEntry) fp = join(shopDir, headEntry.document);
          else if (pathname.startsWith('/products/')) {
            const pat = shopRoutes.find((r) => r.pattern === '/products/:handle');
            if (pat) fp = join(shopDir, pat.document);
          }
        }
        if (!existsSync(fp)) return new Response('not found', {status: 404});
        const ext = extname(fp);
        const type =
          ext === '.html' ? 'text/html; charset=utf-8'
          : ext === '.js' ? 'application/javascript; charset=utf-8'
          : ext === '.png' ? 'image/png'
          : 'application/octet-stream';
        return new Response(readFileSync(fp), {headers: {'content-type': type}});
      },
    });
    browser = await cdpBrowser();

    async function openPage(route, mockShopApi = false) {
      const {targetId, sessionId} = await browser.page();
      const call = (m, p) => browser.cdp.send(m, p, sessionId);
      const evaluate = async (expression) => {
        const r = await call('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true});
        if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
        return r.result.value;
      };
      await call('Page.enable');
      if (mockShopApi) {
        await call('Page.addScriptToEvaluateOnNewDocument', {
          source: `(() => {
            window.__API = {get: 0, posts: []};
            const orig = window.fetch.bind(window);
            window.fetch = async (url, opts) => {
              const s = String(url);
              if (s === 'https://shop.example/api/cart/add' && opts?.method === 'POST') {
                const body = JSON.parse(opts.body || '{}');
                window.__API.posts.push(body);
                return new Response(JSON.stringify({qty: 2 + window.__API.posts.length, lastNote: body.note || ''}), {
                  status: 200,
                  headers: {'content-type': 'application/json'},
                });
              }
              if (s === 'https://shop.example/api/cart') {
                window.__API.get++;
                return new Response(JSON.stringify({qty: 2, lastNote: ''}), {
                  status: 200,
                  headers: {'content-type': 'application/json'},
                });
              }
              return orig(url, opts);
            };
          })();`,
        });
      }
      await call('Page.navigate', {url: server.url.origin + route});
      await new Promise((res) => setTimeout(res, 200));
      return {targetId, evaluate};
    }

    // 1. Control-free cold Home -> SPA nav to /products/item-1 (live resource + controlled input + POST) -> /products/item-2 -> Back!
    currentRoot = shopDir;
    {
      const {targetId, evaluate} = await openPage('/', true);
      try {
        const home = await evaluate(`({heading: document.querySelector('[data-testid="home-heading"]')?.textContent, badge: document.querySelector('[data-testid="cart-badge"]')?.textContent})`);
        expect(home.heading).toBe('Storefront Home');
        expect(home.badge).toBe('Bag (2)');

        await evaluate(`window.__SAME='ok';document.querySelector('[data-testid="go-item-1"]').click()`);
        await new Promise((res) => setTimeout(res, 250));
        const pdp1 = await evaluate(`(() => {
          const inp = document.querySelector('[data-testid="pdp-note"]');
          inp.value = 'Wrap nicely';
          inp.dispatchEvent(new Event('input', {bubbles: true}));
          document.querySelector('[data-testid="add-btn"]').click();
          return {
            same: window.__SAME,
            path: location.pathname,
            title: document.querySelector('[data-testid="pdp-title"]')?.textContent,
            inputVal: inp.value,
          };
        })()`);
        await new Promise((res) => setTimeout(res, 150));
        const afterAdd = await evaluate(`({
          badge: document.querySelector('[data-testid="cart-badge"]')?.textContent,
          lastNote: document.querySelector('[data-testid="last-note"]')?.textContent,
          api: window.__API,
        })`);
        console.info('Home -> PDP:', pdp1, afterAdd);
        expect(pdp1.same).toBe('ok');
        expect(pdp1.path).toBe('/products/item-1');
        expect(pdp1.title).toBe('Jacket 1');
        expect(pdp1.inputVal).toBe('Wrap nicely');
        expect(afterAdd.api.get).toBeGreaterThanOrEqual(1);
        expect(afterAdd.api.posts).toEqual([{handle: 'item-1', note: 'Wrap nicely'}]);
        expect(afterAdd.badge).toBe('Bag (3)');
        expect(afterAdd.lastNote).toBe('Wrap nicely');

        // Navigate PDP -> PDP (/products/item-2) -> history.back() -> /products/item-1
        await evaluate(`document.querySelector('[data-testid="go-item-2"]').click()`);
        await new Promise((res) => setTimeout(res, 150));
        expect(await evaluate(`document.querySelector('[data-testid="pdp-title"]')?.textContent`)).toBe('Jacket 2');
        await evaluate(`history.back()`);
        await new Promise((res) => setTimeout(res, 150));
        expect(await evaluate(`({path: location.pathname, title: document.querySelector('[data-testid="pdp-title"]')?.textContent})`)).toEqual({
          path: '/products/item-1',
          title: 'Jacket 1',
        });
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 1B. Direct cold load on head/*.html (/products/item-1) -> live resource + SPA nav to Home!
    {
      const {targetId, evaluate} = await openPage('/products/item-1', true);
      try {
        await new Promise((res) => setTimeout(res, 150));
        const coldPdp = await evaluate(`({
          title: document.querySelector('[data-testid="pdp-title"]')?.textContent,
          badge: document.querySelector('[data-testid="cart-badge"]')?.textContent,
        })`);
        expect(coldPdp.title).toBe('Jacket 1');
        expect(coldPdp.badge).toBe('Bag (2)');
        await evaluate(`window.__COLD='ok';document.querySelector('[data-testid="nav-home"]').click()`);
        await new Promise((res) => setTimeout(res, 200));
        expect(await evaluate(`({same: window.__COLD, path: location.pathname, heading: document.querySelector('[data-testid="home-heading"]')?.textContent})`)).toEqual({
          same: 'ok',
          path: '/',
          heading: 'Storefront Home',
        });
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 2. Single-loop fresh-mount patch (0 -> 100 -> filter -> 0 -> 100), SVG namespace, disabled=false, dataset.k!
    currentRoot = boardDir;
    {
      const {targetId, evaluate} = await openPage('/');
      try {
        const res = await evaluate(`(() => {
          document.querySelector('[data-testid="expand-100"]').click();
          const list = document.querySelector('[data-testid="row-list"]');
          const rows = Array.from(list.children);
          const svgNs = rows[0].querySelector('circle')?.namespaceURI;
          const b0 = document.querySelector('[data-testid="btn-t0"]');
          const b1 = document.querySelector('[data-testid="btn-t1"]');
          const allHaveK = rows.every((el) => typeof el.dataset.k === 'string' && el.dataset.k.length > 0);
          document.querySelector('[data-testid="clear-rows"]').click();
          const afterClear = list.children.length;
          document.querySelector('[data-testid="expand-100"]').click();
          const afterReexpand = list.children.length;
          return {
            count: rows.length,
            svgNs,
            b0HasDisabled: b0.hasAttribute('disabled'),
            b1Disabled: b1.disabled,
            allHaveK,
            afterClear,
            afterReexpand,
          };
        })()`);
        console.info('fresh-mount patch:', res);
        expect(res.count).toBe(100);
        expect(res.svgNs).toBe('http://www.w3.org/2000/svg');
        expect(res.b0HasDisabled, 'disabled=false must never set disabled="null"').toBe(false);
        expect(res.b1Disabled).toBe(true);
        expect(res.allHaveK, 'fresh mount must preserve node.dataset.k').toBe(true);
        expect(res.afterClear).toBe(0);
        expect(res.afterReexpand).toBe(100);
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }

    // 3. Intrinsic <img> width/height + single-axis auto CSS preserves exact rendered geometry!
    currentRoot = imgsDir;
    {
      const {targetId, evaluate} = await openPage('/');
      try {
        const geo = await evaluate(`(() => {
          const box = (id) => {
            const el = document.querySelector('[data-testid="' + id + '"]');
            const r = el.getBoundingClientRect();
            return {
              w: Math.round(r.width),
              h: Math.round(r.height),
              attrW: el.getAttribute('width'),
              attrH: el.getAttribute('height'),
            };
          };
          return {
            sq: box('img-sq'),
            fluid: box('img-fluid'),
            fixedW: box('img-w'),
            fixedH: box('img-h'),
            both: box('img-both'),
          };
        })()`);
        console.info('<img> geometry:', geo);
        for (const key of ['sq', 'fluid', 'fixedW', 'fixedH', 'both']) {
          expect(geo[key].attrW).toBe('120');
          expect(geo[key].attrH).toBe('80');
        }
        expect(geo.sq.w).toBe(300);
        expect(geo.sq.h).toBe(300);
        expect(geo.fluid.w).toBe(300);
        expect(geo.fluid.h).toBe(200);
        expect(geo.fixedW.w).toBe(96);
        expect(geo.fixedW.h).toBe(64);
        expect(geo.fixedH.w).toBe(72);
        expect(geo.fixedH.h).toBe(48);
        expect(geo.both.w).toBe(200);
        expect(geo.both.h).toBe(100);
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
      }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(dir, {recursive: true, force: true});
  }
}, 120000);
