import {beforeAll, afterAll, expect, test} from 'bun:test';
import {mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {tool} from '../../../tools/browser/paths.mjs';
import {observedBrowser as suiteBrowser} from './observed-browser.mjs';
import {regionScripts} from './sites.mjs';

const root = resolve(import.meta.dir, '../../..');
const shop = readFileSync(join(root,'apps/web-fixture/turn-shop/app.contract'),'utf8');
const withoutRefresh = shop.replace('      button press=refresh testId="refresh":\n        text "Refresh"\n','');
const outside = shop.replace('  state quantity','  state visible = false\n  action show:\n    visible = true\n  state quantity')
  .replace('      column testId="rows"', '      button press=show testId="show":\n        text "Show"\n      if visible:\n        input value=quantity input=edit testId="outside" aria-label="Outside quantity"\n      column testId="rows"');
const sources = {
  requested:shop.replace(/^(  tab [^:\n]+|    (?:collection|product|other) "[^"]+"|  notfound)(:?)$/gm,'$1 render=request$2')
    .replace('      button press=refresh','      button press=edit("7") testId="seven":\n        text "Seven"\n      button press=refresh'),
  refresh:shop, change:shop.replace('input value=quantity input=edit','input value=quantity change=edit'), dead:withoutRefresh, absent:withoutRefresh.replace('  action refresh:\n    refresh products\n',''),
  mutation:withoutRefresh.replace('as shape Product then added','as shape Product refreshes products'),
  outside, mixed:shop.replace('      column testId="rows"', '      input type="checkbox" checked=(quantity == "1") testId="check" aria-label="Quantity equals one"\n      column testId="rows"'),
};
let temp;
const publications = new Map();
beforeAll(() => {
  temp = mkdtempSync(join(tmpdir(),'web-mount-'));
  const cmd = tool(root,'exact',['-p','exact-cli','--bin','exact']);
  for (const [name, contract] of Object.entries(sources)) {
    const dir = join(temp,name);
    mkdirSync(dir);
    writeFileSync(join(dir,'app.contract'),contract);
    writeFileSync(join(dir,'app.json'),readFileSync(join(root,'apps/web-fixture/turn-shop/app.json')));
    for (const mode of ['release','development']) {
      const out = join(dir,mode);
      const args = ['--static-web','build',dir,'--out',out];
      if (mode === 'development') args.push('--dev');
      const result = Bun.spawnSync([cmd,...args]);
      if (result.exitCode) throw Error(name+' '+result.stdout+result.stderr);
      const html = readFileSync(join(out,'index.html'),'utf8');
      const imports = [...html.matchAll(/import\("(regions\/[\w-]+\.js)"\)/g)].map(m=>'/'+m[1]);
      publications.set(name+mode,{out,html,imports});
    }
  }
},120000);
afterAll(() => { if (temp) rmSync(temp,{recursive:true}); });

function shopSite(name, mode, reply) {
  const {out,html,imports} = publications.get(name+mode);
  const requested = [];
  const server = Bun.serve({hostname:'127.0.0.1',port:0,fetch(req) {
    const path = new URL(req.url).pathname;
    if (path === '/') {
      return new Response(document,{headers:{'content-type':'text/html'}});
    }
    if (path.startsWith('/regions/')) {
      requested.push(path);
      if (imports.includes(path)) return new Response(chunk(path),{
        headers:{'content-type':'text/javascript','cache-control':'no-store'},
      });
    }
    return reply(path,req) ?? new Response(null,{status:404});
  }});
  const local = text => text.replaceAll('https://turn.example',server.url.origin);
  const {seal,chunk} = regionScripts(out,local);
  const document = seal(local(html));
  return {
    url:server.url, stop:()=>server.stop(true),
    // Back can reuse the document bytes but still create a new module graph.
    checkImports(activations=1) {
      const expected = Array.from({length:activations},()=>imports).flat();
      expect(requested.sort()).toEqual(expected.sort());
    },
  };
}

function observe() {
  window.mounts = [];
  const listen = EventTarget.prototype.addEventListener;
  EventTarget.prototype.addEventListener = function(type,...args) {
    if (this instanceof HTMLInputElement && ['keyup','blur'].includes(type))
      mounts.push([this,type]);
    return listen.call(this,type,...args);
  };
  const value = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');
  Object.defineProperty(HTMLInputElement.prototype,'value',{...value,set(text) {
    if (this.value===text) mounts.push([this,'equal write']);
    value.set.call(this,text);
  }});
}

test('a page with only fresh editors ships no cold input queue', () => {
  for (const shape of ['refresh','mutation','outside','mixed']) for (const mode of ['development','release']) {
    const {out,html,imports} = publications.get(shape+mode);
    for (const source of [html,...imports.map(path=>readFileSync(join(out,path),'utf8'))]) {
      expect(source.includes('const staged=new Map()')).toBe(false);
      expect(source.includes('function controlAdopt(')).toBe(false);
    }
  }
});

test('an unreachable refresh selects no release writer bytes', () => {
  expect(publications.get('deadrelease').html).toBe(publications.get('absentrelease').html);
});

for (const engine of ['chromium','firefox']) for (const mode of ['release','development']) {
  for (const shape of ['refresh','mutation','outside','mixed']) test([engine,mode,'mount',shape].join('/'), async () => {
    let rows = [], paths = [];
    const server = shopSite(shape,mode,path=>{
      if (path === '/products' || path === '/cart') {
        paths.push(path);
        return Response.json(path === '/products' ? rows : rows[0]);
      }
    });
    const browser = await suiteBrowser(engine), page = await browser.newPage();
    try {
      await page.addInitScript(observe);
      await page.goto(server.url.href);
      await page.waitForFunction(() => document.querySelector('[data-testid=loading]')?.textContent==='false');
      rows = [{id:0,price:'0.50'}];
      await page.getByTestId(shape === 'mutation' ? 'save' : 'refresh').click();
      const row = page.getByTestId('quantity');
      await row.waitFor();
      const operations = n => mounts.filter(([target])=>target===n).map(([,op])=>op);
      expect(await row.inputValue()).toBe('1');
      const quantity = await row.evaluate(operations);
      await row.fill('9');
      expect(await page.getByTestId('accepted').textContent()).toBe('9');
      if (shape === 'outside') {
        await page.getByTestId('show').click();
        const field = page.getByTestId('outside');
        expect(await field.inputValue()).toBe('9');
        expect(await field.evaluate(operations)).toEqual([]);
      }
      expect(paths).toEqual(shape==='mutation'?['/products','/cart','/products']:['/products','/products']);
      // A field mounted after activation listens for no key-up or blur: those release the hold
      // of a draft typed before activation (LLP 1172.011.000 D11), which it cannot have.
      expect(quantity).toEqual([]);
      server.checkImports();
    } finally { await page.context().close(); await browser.close(); server.stop(); }
  });
}

// A focused field removed and mounted again, in one reply (regrouped) or across replies (emptied
// and restored), is a known limit (LLP 1172.011.000 D11, the remount): focus falls to the
// document body, and a draft the app reads only at `change` is dropped with the old node. Each
// case expects what a person needs, focus and the caret on the field of the same key or the
// unseen draft kept, and stays a todo until the control session carries it across the remount;
// across replies the unseen draft is a removed control's pending edit, so its repair changes C9.
const remounts = {
  regrouped: [[1,2,3,4,0].map(id => ({id,price:id?String(id):'0.50'}))],
  'emptied and restored': [[], [{id:0,price:'0.50'}]],
};
for (const engine of ['chromium','firefox']) for (const mode of ['release','development']) {
  for (const [remount, replies] of Object.entries(remounts)) for (const need of ['focus and selection','unseen draft']) {
    test.todo([engine,mode,'remount',remount,need].join('/'), async () => {
      let rows = [], held;
      const server = shopSite(need==='unseen draft'?'change':'refresh',mode,async path=>{
        if (path !== '/products') return new Response(null,{status:404});
        const reply = rows, gate = held;
        if (gate) { gate.arrived.resolve(); await gate.release.promise; }
        return Response.json(reply);
      });
      const browser = await suiteBrowser(engine), page = await browser.newPage();
      try {
        await page.goto(server.url.href);
        const idle = () => page.waitForFunction(() => document.querySelector('[data-testid=loading]')?.textContent==='false');
        const refresh = () => page.evaluate(() => document.querySelector('[data-testid=refresh]').click());
        await idle();
        rows = [{id:0,price:'0.50'}];
        await page.getByTestId('refresh').click();
        const field = page.getByTestId('quantity');
        await field.click();
        await page.keyboard.press('End');
        await page.keyboard.type('2');
        // Each reply is asked for without moving focus; a key lands while the first is held.
        for (const [at, reply] of replies.entries()) {
          rows = reply;
          held = at ? undefined : {arrived:Promise.withResolvers(), release:Promise.withResolvers()};
          const gate = held;
          await refresh();
          if (gate) {
            await gate.arrived.promise;
            await page.keyboard.type('3');
            held = undefined;
            gate.release.resolve();
          }
          await idle();
        }
        await field.waitFor();
        const frame = () => page.evaluate(() => {
          const n = document.querySelector('[data-testid=quantity]');
          return [n.value, document.querySelector('[data-testid=accepted]').textContent];
        });
        if (need === 'unseen draft') {
          expect(await field.inputValue()).toBe('123');
          await page.getByTestId('home').focus();
          expect(await frame()).toEqual(['123','123']);
        } else {
          expect(await field.evaluate(n => [n.value, document.activeElement === n, n.selectionStart, n.selectionEnd])).toEqual(['123',true,3,3]);
          await page.keyboard.type('4');
          expect(await frame()).toEqual(['1234','1234']);
        }
      } finally { held?.release.resolve(); await page.context().close(); await browser.close(); server.stop(); }
    }, 20000);
  }
}

for (const engine of ['chromium','firefox']) for (const mode of ['release','development']) {
  for (const history of ['none','recreated','cached']) {
    test([engine,mode,'resource reply',history].join('/'), async () => {
      const request = Promise.withResolvers(), release = Promise.withResolvers(), returned=Promise.withResolvers();
      let reads = 0;
      const server = shopSite('requested',mode,async (path,req)=>{
        if (path === '/products') {
          if (++reads === 2) { request.resolve(); await release.promise; }
          return Response.json([{id:0,price:'0.50'}]);
        }
        if (path === '/returned') { returned.resolve(await req.json()); return new Response(null,{status:204}); }
        if (path === '/outside') return new Response('Outside',{headers:{'content-type':'text/html'}});
        return new Response(null,{status:404});
      });
      const cached = history==='cached';
      const options = engine==='firefox' ? {firefoxUserPrefs:{'browser.sessionhistory.max_total_viewers':cached?8:0,'fission.bfcacheInParent':cached}} : cached?{needs:['bfcache'],ignoreDefaultArgs:['--disable-back-forward-cache']}:{};
      const browser = await suiteBrowser(engine,options);
      const page = await browser.newPage(), field=page.getByTestId('quantity');
      const frame = () => field.evaluate(n=>[n.value,n.model,document.querySelector('[data-testid=accepted]').textContent]);
      try {
        await page.addInitScript(()=>{
          window.shown=[];
          addEventListener('pageshow',e=>{
            shown.push(e.persisted);
            if (sessionStorage.returning && location.pathname === '/') setTimeout(()=>{
              const n=document.querySelector('[data-testid=quantity]'), value=document.querySelector('[data-testid=accepted]');
              navigator.sendBeacon('/returned',JSON.stringify({cached:e.persisted,frame:[n?.value,n?.model,value?.textContent]}));
            },0);
          });
        });
        await page.goto(server.url.href);
        await field.fill('9');
        expect(await frame()).toEqual(['9','9','9']);
        if (history==='none') {
          await page.getByTestId('refresh').click();
          await request.promise;
          await field.fill('8');
          release.resolve();
          await page.waitForFunction(()=>document.querySelector('[data-testid=loading]').textContent==='false');
          expect(await frame()).toEqual(['8','8','8']);
          await page.getByTestId('seven').click();
          expect(await frame()).toEqual(['7','7','7']);
        } else {
          release.resolve();
          if (cached) await page.evaluate(()=>sessionStorage.returning='1');
          await page.goto(new URL('/outside',server.url).href);
          if (cached) {
            await page.evaluate(()=>setTimeout(()=>history.back(),0));
            expect(await returned.promise).toEqual({cached:true,frame:['9','9','9']});
          } else {
            await page.goBack({waitUntil:'commit'});
            await field.waitFor();
            await page.waitForFunction(()=>shown.length>0);
            expect(await page.evaluate(()=>shown.at(-1))).toBe(false);
            expect(await frame()).toEqual(['1','1','1']);
          }
        }
        server.checkImports(history==='recreated'?2:1);
      } finally { release.resolve(); await page.context().close(); await browser.close(); server.stop(); }
    },12000);
  }
}
