import {expect, test} from 'bun:test';
import {mkdtempSync, mkdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady, webPublisher} from './support/browser.mjs';

test('a Contract canvas owns the startup, messages and retirement of its bundled game', async()=>{
  const tmp=mkdtempSync(join(tmpdir(),'exact-world-'));
  let browser, server;
  try {
    const bundle=join(tmp,'preview'), out=join(tmp,'site');
    mkdirSync(bundle);
    writeFileSync(join(bundle,'bridge.json'),JSON.stringify({files:['bridge.json','embed.mjs']}));
    writeFileSync(join(bundle,'embed.mjs'),`
      export function mount(canvas,options){
        const mounts=window.mounts??=[];
        let settle,fail;
        const ready=new Promise((ok,no)=>{settle=ok;fail=no;});
        const state={canvas,options,settle,fail,posts:[],scales:[],closes:0};
        canvas.width=options.renderScale*320;canvas.height=options.renderScale*180;
        mounts.push(state);
        return {ready,async renderScale({renderScale}){state.scales.push(renderScale);canvas.width=renderScale*320;canvas.height=renderScale*180;},close(){state.closes++;},post(value){state.posts.push(value);}};
      }
    `);
    writeFileSync(join(tmp,'app.json'),JSON.stringify({name:'World',app:{id:'dev.exact.world',name:'World'},web_worlds:{world:{dir:'preview'}}}));
    writeFileSync(join(tmp,'app.contract'),`type Hud = {
  count: number,
}
type Size = {
  pixelWidth: number?,
  pixelHeight: number?,
}
component App:
  resource pixels = exactCanvasPerformance("world") as shape Size
  state scale = 1
  state visible = true
  state event = ""
  state errorText = ""
  resource hud = exactSurface("world") as shape Hud
  action shrink:
    scale = scale / 2
  action toggle:
    visible = !visible
  action post:
    postMessage("add", "world")
  action message(value: string):
    event = value
  action problem(value: string):
    errorText = value
  view:
    column:
      button "Shrink" testId="shrink" press=shrink
      button "Toggle" testId="toggle" press=toggle
      if visible:
        canvas surface=world(seed=7, renderScale=scale) width=180 height=120 aria-label="Preview" message=message error=problem:
          button "Add" testId="post" press=post
      text hud.count.toString() testId="count"
      text (match pixels.pixelWidth { case some(w) => w, case none => 0 }).toString() testId="pixels"
      text event testId="event"
      text errorText testId="error"
`);
    const built=Bun.spawnSync([webPublisher(process.env.EXACT_WEB_PUBLISHER),'--static-web','build',tmp,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString()+built.stderr.toString()).toBe(0);
    server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(req){
      const path=new URL(req.url).pathname;
      return new Response(Bun.file(join(out,path==='/'?'index.html':path)),{headers:{'Content-Type':path.endsWith('.mjs')?'text/javascript':'text/html'}});
    }});
    browser=await cdpBrowser();
    const {sessionId}=await browser.page('about:blank');
    const evaluate=async expression=>{
      const {result,exceptionDetails}=await browser.cdp.send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true},sessionId);
      if(exceptionDetails)throw Error(exceptionDetails.exception?.description??exceptionDetails.text);
      return result.value;
    };
    const wait=(name,signal)=>fixtureReady({evaluate},name,signal);
    await browser.cdp.send('Page.navigate',{url:server.url.href},sessionId);
    await wait('first mount','window.mounts?.length===1');
    expect(await evaluate("const id=n=>document.querySelector('[data-testid='+n+']'); mounts[0].options.seed")).toBe(7);
    expect(await evaluate("mounts[0].canvas.parentElement.inert")).toBe(true);
    await evaluate("id('toggle').click();id('toggle').click()");
    await wait('replacement mount','mounts.length===2');
    expect(await evaluate('mounts[0].closes')).toBe(1);
    await evaluate("mounts[0].options.onRecord({count:99},8);mounts[0].options.onMessage('retired',99);mounts[0].settle(true)");
    expect(await evaluate("[id('count').textContent,id('event').textContent,mounts[1].canvas.parentElement.inert]")).toEqual(['0','',true]);
    expect(await evaluate("[mounts[1].options.renderScale,id('pixels').textContent]")).toEqual([1,'0']);
    await evaluate("id('shrink').click()");
    expect(await evaluate('mounts[1].scales')).toEqual([]);
    await evaluate("mounts[1].options.onRecord({count:3},1);mounts[1].options.onRecord({count:2},1);mounts[1].settle(true)");
    await wait('ready HUD',"!mounts[1].canvas.parentElement.inert && id('count').textContent==='3'");
    await wait('scale changed during startup','mounts[1].scales.length===1');
    await evaluate("id('shrink').click()");
    await wait('scale changed on the running worker','mounts[1].scales.length===2');
    await wait('Contract reads the backing width',"id('pixels').textContent==='80'");
    expect(await evaluate('[mounts.length,mounts[1].scales,mounts[1].closes]')).toEqual([2,[0.5,0.25],0]);
    await evaluate("id('post').click();mounts[1].options.onMessage('edit',{value:7})");
    expect(await evaluate("[mounts[1].posts,JSON.parse(id('event').textContent)]")).toEqual([['add'],{topic:'edit',payload:{value:7}}]);
    await evaluate("id('toggle').click();id('toggle').click()");
    await wait('third mount','mounts.length===3');
    expect(await evaluate('mounts[2].options.renderScale')).toBe(0.25);
    await evaluate("mounts[2].fail(Error('device unavailable'))");
    await wait('startup error',"id('error').textContent.includes('device unavailable')");
    expect(await evaluate('[mounts[1].closes,mounts[2].canvas.parentElement.inert]')).toEqual([1,false]);
  }finally{
    await browser?.close();
    server?.stop(true);
    rmSync(tmp,{recursive:true,force:true});
  }
},45000);
