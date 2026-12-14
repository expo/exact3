import {beforeAll, afterAll, test, expect} from 'bun:test';
import {readFileSync, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady} from './support/browser.mjs';
let temp, browser, server, html, reference;
function once(source, anchor, replacement) {
  const count = source.split(anchor).length - 1;
  if (count !== 1) throw Error(`shadow hook needs one anchor: ${anchor}, found ${count}`);
  return source.replace(anchor, replacement);
}
beforeAll(async () => {
  temp = mkdtempSync(resolve(tmpdir(), 'exact-shadow-'));
  const child = Bun.spawn(['cargo', 'test', '-q', '-p', 'exact-static-web', '--test', 'shadow'], {
    env: {...process.env, CARGO_INCREMENTAL:'0', EXACT_SHADOW_OUTPUT:temp}, stdout:'inherit', stderr:'inherit',
  });
  expect(await child.exited).toBe(0);
  reference = JSON.parse(readFileSync(resolve(temp, 'runner.json'), 'utf8'));
  server = Bun.serve({hostname:'127.0.0.1',port:0, fetch:() => new Response(html, {headers:{'content-type':'text/html', 'cache-control':'no-store'}})});
  browser = await cdpBrowser({args:['--host-resolver-rules=MAP shadow.test 127.0.0.1', '--no-proxy-server']});
}, 120000);
afterAll(async () => { await browser?.close(); server?.stop(true); if (temp) rmSync(temp, {recursive:true, force:true}); });
async function page(name, mode, scheme, check, {seed=s=>s, cold=false, probe=false, insecure=false, path="/"}={}) {
  const publication = seed(readFileSync(resolve(temp, `${name}-${mode}.html`), 'utf8'));
  html = name.startsWith('fragment') ? `<!doctype html><div id="mount">${publication}</div>` : publication;
  const {targetId, sessionId} = await browser.page();
  const send = (method, params={}) => browser.cdp.send(method, params, sessionId);
  const e = async expression => {
    const r = await send('Runtime.evaluate', {expression, returnByValue:true, awaitPromise:true});
    if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
  try {
    await send('Page.enable');
    await send('Emulation.setEmulatedMedia', {features:[{name:'prefers-color-scheme', value:scheme}]});
    await send('Emulation.setScriptExecutionDisabled', {value:cold});
    await send('Page.addScriptToEvaluateOnNewDocument', {source:`globalThis.shadowErrors=[];addEventListener('error',e=>shadowErrors.push(e.message));${probe ? primitiveProbe : ''}`});
    const url = new URL(server.url);
    if (insecure) url.hostname = 'shadow.test';
    url.pathname = path;
    await send('Page.navigate', {url:url.href});
    await fixtureReady({evaluate:e}, name, `document.readyState==='complete'`);
    const result = await check(e, send);
    if (!cold) expect(await e('shadowErrors')).toEqual([]);
    return result;
  } finally { await browser.cdp.send('Target.closeTarget', {targetId}); }
}
for (const mode of ['release', 'development']) {
  test(`a live clip changes pointer hits and preserves keyboard access in ${mode}`, async () => {
    await page('live-clip', mode, 'light', async (evaluate, send) => {
      await evaluate(`globalThis.entry = document.querySelector('[data-testid=entry]');
        globalThis.toggle = document.querySelector('[data-testid=toggle]');
        globalThis.hitsEntry = () => {
          const r = entry.getBoundingClientRect();
          return entry.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
        };
        toggle.focus()`);
      const key = async (key, windowsVirtualKeyCode, text = '') => {
        const params = {key, code: key, windowsVirtualKeyCode};
        await send('Input.dispatchKeyEvent', {type: 'keyDown', ...params, text});
        await send('Input.dispatchKeyEvent', {type: 'keyUp', ...params});
      };
      expect(await evaluate('hitsEntry()')).toBe(false);
      const {nodes} = await send('Accessibility.getFullAXTree');
      expect(nodes.some(n => !n.ignored && n.role?.value === 'button' && n.name?.value === 'Diary entry')).toBe(true);
      for (const visible of [true, false]) {
        await key('Enter', 13, '\r');
        await fixtureReady({evaluate}, 'live clip', `hitsEntry() === ${visible}`);
        expect(await evaluate('entry.isConnected && entry.offsetWidth === 100 && entry.offsetHeight === 60')).toBe(true);
      }
      await key('Tab', 9);
      expect(await evaluate('document.activeElement === entry')).toBe(true);
    });
  });
}
async function value(e) {
  const css = await e(`getComputedStyle(document.querySelector('[data-testid=shadow]')).boxShadow`);
  if (css === 'none') return {none:true};
  const color = css.match(/rgba?\(([^)]+)\)/);
  if (!color) throw Error('box-shadow colour is missing: '+css);
  const rgba = color[1].split(/[, /]+/).map(Number); if (rgba.length === 3) rgba.push(1);
  const lengths = css.replace(color[0], '').match(/-?\d+(?:\.\d+)?px/g)?.map(parseFloat);
  if (lengths?.length !== 4) throw Error('box-shadow needs four numeric lengths: '+css);
  return {offset:lengths.slice(0,2), blur:lengths[2], spread:lengths[3], color:rgba, inset:css.includes('inset')};
}
function expected(index, scheme) {
  const {colors, ...v} = reference[index], color=colors[scheme==='dark'?1:0];
  return {...v, color:[...color.slice(0,3), color[3]/255]};
}
function compare(actual, expected) {
  for (const field of ['offset','blur','spread','color','inset']) {
    if (JSON.stringify(actual[field]) !== JSON.stringify(expected[field]))
      throw Error(`box-shadow ${field}: expected ${JSON.stringify(expected[field])}, got ${JSON.stringify(actual[field])}`);
  }
}
const click = e => e(`document.querySelector('[data-testid=shadow]').click()`);
function wrongBlur(source) {
  // Mutate the initial button, independently of which other styles the release keeps.
  const button = source.match(/<button\b[^>]*>/)?.[0];
  if (!button) throw Error('shadow hook needs a button');
  const initial = 'box-shadow:0px 2px 4px 0px light-dark(#555555ff, #aaaaaaff);';
  return once(source, button, once(button, initial, initial.replace('4px', '9px')));
}
for (const mode of ['release','development']) for (const scheme of ['light','dark']) {
  test(`${mode} ${scheme}: typed shadow, cold, live and rebuilt`, async () => {
    const cold = await page('live', mode, scheme, value, {cold:true});
    compare(cold, expected(0, scheme));
    const live = await page('live', mode, scheme, async e => {
      const initial = await value(e); compare(initial, expected(0,scheme)); expect(initial).toEqual(cold);
      await click(e); const changed=await value(e); compare(changed,expected(1,scheme)); return changed;
    });
    const rebuilt = await page('rebuilt', mode, scheme, value, {cold:true});
    expect(live).toEqual(rebuilt);
    console.info(`SHADOW_VALUE ${mode} ${scheme}: ${JSON.stringify({cold,live,rebuilt})}`);
  });
  test(`${mode} ${scheme}: an authored subtree scheme wins`, async () => {
    for (const forced of ['light','dark']) await page('forced-'+forced,mode,scheme,async e=>compare(await value(e),expected(0,forced)));
  });
  test(`${mode} ${scheme}: constant shadow has native computed values`, async () => {
    await page('constant', mode, scheme, async e => {
      compare(await value(e), expected(0,scheme));
      if (mode==='release') expect(await e('document.scripts.length')).toBe(0);
    });
  });
  test(`${mode} ${scheme}: a refused turn keeps every accepted shadow field`, async () => {
    await page('refused-turn', mode, scheme, async e => {
      const before=await value(e); compare(before,expected(0,scheme));
      await e(`document.querySelector('[data-testid=refuse]').click()`);
      expect(await value(e)).toEqual(before);
      expect(await e(`document.querySelector('[data-testid=amount]').textContent`)).toBe('1');
      await click(e); compare(await value(e),expected(1,scheme));
    });
  });
  test(`${mode} ${scheme}: wrong blur fails for its own reason`, async () => {
    await expect(page('live', mode, scheme, async e => compare(await value(e), expected(0,scheme)), {seed:wrongBlur,cold:true})).rejects.toThrow('box-shadow blur: expected 4, got 9');
  });
  if (scheme==='dark') test(`${mode} ${scheme}: missing scheme selection fails the dark value`, async () => {
    await expect(page('constant', mode, scheme, async e=>compare(await value(e),expected(0,scheme)), {seed:s=>once(s,'html{color-scheme:light dark}','')})).rejects.toThrow('box-shadow color: expected [170,170,170,1], got [85,85,85,1]');
  });
}

for (const mode of ['release','development']) {
  test(`${mode}: paired backgrounds follow the scheme with fixed or absent shadows`, async () => {
    for (const kind of ['fixed','none']) await page(kind,mode,'dark',async e => {
      expect(await e('getComputedStyle(document.documentElement).colorScheme')).toBe('light dark');
      expect(await e("getComputedStyle(document.querySelector('[data-testid=shadow]')).backgroundColor")).toBe('rgb(34, 34, 34)');
    });
  });
  test(`${mode}: the shadow-free home route has no scheme declaration`, async () => {
    await page('routes-home',mode,'dark',async e => {
      expect(await e('document.body.textContent.includes("Plain")')).toBe(true);
      expect(await e('getComputedStyle(document.documentElement).colorScheme')).toBe('normal');
    }, {cold:true});
  });
  test(`${mode}: fragment scheme selects dark within its mount`, async () => {
    await page('fragment',mode,'dark',async e => {
      expect(await e('getComputedStyle(document.documentElement).colorScheme')).toBe('normal');
      compare(await value(e),expected(0,'dark'));
    });
  });
  test(`${mode}: removing the fragment scheme fails the dark colour`, async () => {
    await expect(page('fragment',mode,'dark',async e=>compare(await value(e),expected(0,'dark')),
      {seed:s=>once(s,';color-scheme:light dark','')})).rejects.toThrow('box-shadow color: expected [170,170,170,1], got [85,85,85,1]');
  });
  test(`${mode}: manifest pins the scheme against the browser preference`, async () => {
    for (const pin of ['light','dark']) await page('manifest-'+pin,mode,pin==='light'?'dark':'light',async e => {
      expect(await e('getComputedStyle(document.documentElement).colorScheme')).toBe(pin);
      compare(await value(e),expected(0,pin));
    });
    await page('fragment-dark',mode,'light',async e => {
      expect(await e('getComputedStyle(document.documentElement).colorScheme')).toBe('normal');
      compare(await value(e),expected(0,'dark'));
    });
  });
  test(`${mode}: a mounted shadow can change from fixed to paired`, async () => {
    await page('mixed',mode,'dark',async e => {
      compare(await value(e),expected(0,'light'));
      await click(e);
      compare(await value(e),expected(1,'dark'));
    });
  });
}

for (const mode of ['release','development']) {
  test(`${mode}: both build routes activate the local shadow`, async () => {
    for (const [name,path] of [['build-routes','/'], ['build-routes-other','/other']]) {
      await page(name,mode,'dark',async e => {
        compare(await value(e),expected(0,'dark'));
        await click(e);
        compare(await value(e),expected(1,'dark'));
      }, {path});
    }
  });
}

for (const mode of ['release', 'development']) {
  test(`${mode}: ordered shadows switch to inset without moving the button`, async () => {
    await page('live-layers', mode, 'light', async e => {
      const measure = () => e(`(() => {
        const button = document.querySelector('[data-testid=shadow]');
        const {x,y,width,height} = button.getBoundingClientRect();
        return {shadow:getComputedStyle(button).boxShadow, box:[x,y,width,height]};
      })()`);
      const before = await measure();
      expect(before.shadow).toMatch(/^rgb\(255, 255, 255\) 0px 0px 0px 1px, rgba\(0, 0, 0, 0\.53[0-9]*\) 0px 4px 18px 0px$/);
      await click(e);
      const after = await measure();
      expect(after.box).toEqual(before.box);
      expect(after.shadow).toBe('rgb(255, 255, 255) 0px 0px 0px 1px inset');
    });
  });
}

test('release: a one-event local shadow changes on plain HTTP', async () => {
  await page('live','release','dark',async e => {
    expect(await e("location.protocol==='http:' && !isSecureContext && typeof crypto.randomUUID==='undefined'")).toBe(true);
    await click(e);
    compare(await value(e),expected(1,'dark'));
  }, {insecure:true});
});

// One changed shadow: T=1, B<=1, one native style write. The existing
// binder visits at most N retained direct siblings and patches at most N+3 rows.
const primitiveProbe = `globalThis.shadowWork={turns:0,bindings:0,patchRows:0,rowVisits:0,writes:0};for(const [proto,name]of [[Element.prototype,'setAttribute'],[Node.prototype,'insertBefore'],[Element.prototype,'remove']]){const original=proto[name];proto[name]=function(...args){if(this.isConnected&&document.body?.contains(this))shadowWork.writes++;return original.apply(this,args)}}`;
const keptHook = 'function kept(id,key,inputs,compute,site){';
function instrument(source, excess=false, missingBinding=false) {
  source=once(source,'function turn(body){','function turn(body){shadowWork.turns++;');
  source=once(source,keptHook,keptHook+'const original=compute;compute=(...args)=>{if(id.startsWith("binding:"))shadowWork.bindings+='+(missingBinding ? 0 : 1)+';return original(...args)};');
  source=once(source,'let cursor=parent.firstElementChild;for(const row of rows){','let cursor=parent.firstElementChild;for(const row of rows){shadowWork.patchRows++;');
  source=once(source,'rows.flatMap(v=>{','rows.flatMap(v=>{shadowWork.rowVisits++;');
  if(excess) {
    const [property, writer] = source.includes('function hostBindStyle(')
      ? ["'style'", "node.setAttribute('style',value);"] : ['name', 'node.setAttribute(name,value);'];
    source=once(source,writer,`(()=>{for(let i=0;i<8;i++)node.setAttribute(${property},value)})();`);
  }
  return source;
}
function bareInstrument(source) {
  source=once(source,'function turn(body){','function turn(body){shadowWork.turns++;');
  source=once(source,'let cursor=parent.firstElementChild;for(const row of rows){','let cursor=parent.firstElementChild;for(const row of rows){shadowWork.patchRows++;');
  return once(source,'(s0?"box-shadow:','((shadowWork.bindings++,s0)?"box-shadow:');
}
function workFindings(r,size) {
  return Object.entries({
    turns: r.turns===1,
    bindings: r.bindings===1,
    writes: r.writes===1,
    patchRows: r.patchRows>0 && r.patchRows<=size+3,
    rowVisits: r.rowVisits>=0 && r.rowVisits<=size,
  }).filter(([,within])=>!within).map(([field])=>field);
}
async function cost(mode,size,{excess=false,missingBinding=false,routed=false}={}) {
  const name = (routed ? 'build-routes-other-rows-' : 'rows-')+size;
  return page(name,mode,'dark',async e=>{
    expect(await e(`document.querySelectorAll('[data-testid=retained]').length`)).toBe(size);
    const results=[];
    for(let change=0;change<2;change++) {
      await e(`Object.keys(shadowWork).forEach(k=>shadowWork[k]=0)`);
      const start=performance.now(); await click(e);
      const result={...await e('({...shadowWork})'),ms:performance.now()-start};
      compare(await value(e),expected(change===0?1:0,'dark'));
      results.push(result);
    }
    return results;
  },{probe:true,path:routed?'/other':'/',seed:s=>instrument(s,excess,missingBinding)});
}
for (const mode of ['release','development']) {
  test(`${mode}: shadow update without binding or scope helpers`,async()=>{
    for (const [name,path] of [['live','/'], ['build-routes-other','/other']]) await page(name,mode,'dark',async e=>{
      await e(`Object.keys(shadowWork).forEach(k=>shadowWork[k]=0)`);
      const start=performance.now();await click(e);
      const counts={...await e('({...shadowWork})'),ms:performance.now()-start};
      compare(await value(e),expected(1,'dark'));expect(workFindings(counts,0),JSON.stringify(counts)).toEqual([]);
      console.info(`SHADOW_WORK ${mode} ${name} ${JSON.stringify(counts)}`);
    },{probe:true,path,seed:bareInstrument});
  });
  test(`${mode}: one shadow change bounds existing retained work`, async()=>{
    for (const routed of [false,true]) for (const size of [8,64]) {
      const rows=await cost(mode,size,{routed});
      for(const row of rows)expect(workFindings(row,size),JSON.stringify(row)).toEqual([]);
      console.info(`SHADOW_WORK ${mode} routes=${routed?2:1} N=${size} ${JSON.stringify(rows)}`);
    }
  });
  test(`${mode}: a missing binding count fails the work law`, async()=>{
    for (const row of await cost(mode,8,{missingBinding:true})) expect(workFindings(row,8)).toEqual(['bindings']);
  });
  test(`${mode}: excess writes fail the same work law`, async()=>{
    for(const routed of [false,true])for(const size of [8,64])for(const row of await cost(mode,size,{excess:true,routed}))expect(workFindings(row,size)).toEqual(['writes']);
  });
}
test('bare shadow instrumentation refuses missing and duplicate anchors',()=>{
  for(const mode of ['release','development']) {
    const original=readFileSync(resolve(temp,`live-${mode}.html`),'utf8');bareInstrument(original);
    for(const anchor of ['function turn(body){','let cursor=parent.firstElementChild;for(const row of rows){','(s0?"box-shadow:'])
      for(const replacement of ['',anchor+anchor])expect(()=>bareInstrument(once(original,anchor,replacement))).toThrow('shadow hook needs one anchor');
  }
});
test('shadow instrumentation refuses missing and duplicate anchors',()=>{
  for(const mode of ['release','development']) {
    const original=readFileSync(resolve(temp,`rows-8-${mode}.html`),'utf8');instrument(original);
    const writer = mode === 'development' ? "node.setAttribute('style',value);" : 'node.setAttribute(name,value);';
    for(const anchor of ['function turn(body){',keptHook,'let cursor=parent.firstElementChild;for(const row of rows){','rows.flatMap(v=>{',writer])
      for(const replacement of ['',anchor+anchor])expect(()=>instrument(once(original,anchor,replacement),true)).toThrow('shadow hook needs one anchor');
  }
});
