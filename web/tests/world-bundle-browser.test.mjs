import {expect, test} from 'bun:test';
import {mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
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
    writeFileSync(join(bundle,'bridge.json'),JSON.stringify({
      files:['bridge.json','embed.mjs'],
      messagesIn:{edit:{record:[['patch',{record:[['value','I32']]}],['file','Str']]},zoom:'F32'}
    }));
    writeFileSync(join(bundle,'embed.mjs'),`
      export function mount(canvas,options){
        const mounts=window.mounts??=[];
        let settle,fail;
        const ready=new Promise((ok,no)=>{settle=ok;fail=no;});
        const state={canvas,options,settle,fail,posts:[],closes:0};
        mounts.push(state);
        return {ready,close(){state.closes++;},post(value){state.posts.push(value);},
          send(topic,value){
            state.posts.push([topic,value]);
            if(topic==='zoom')return new Promise((_,reject)=>{state.reject=reject;});
          }};
      }
    `);
    writeFileSync(join(tmp,'app.json'),JSON.stringify({name:'World',app:{id:'dev.exact.world',name:'World'},web_worlds:{world:{dir:'preview'}}}));
    writeFileSync(join(tmp,'app.contract'),`type Hud = {
  count: number,
}
type Patch = {
  value: number,
}
type Edit = {
  file: string,
  patch: Patch,
}
component App:
  state revision = 3
  state visible = true
  state event = ""
  state errorText = ""
  resource hud = exactSurface("world") as shape Hud
  action toggle:
    visible = !visible
  action post:
    postMessage("add", "world")
    sendGameMessage("world", "edit", Edit(file="table", patch=Patch(value=revision)))
    sendGameMessage("world", "zoom", 0.5)
  action message(value: string):
    event = value
  action problem(value: string):
    errorText = value
  view:
    column:
      button "Toggle" testId="toggle" press=toggle
      if visible:
        canvas surface=world(seed=7) width=180 height=120 aria-label="Preview" message=message error=problem:
          button "Add" testId="post" press=post
      text hud.count.toString() testId="count"
      text event testId="event"
      text errorText testId="error"
`);
    const built=Bun.spawnSync([webPublisher(process.env.EXACT_WEB_PUBLISHER),'--static-web','build',tmp,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString()+built.stderr.toString()).toBe(0);
    const contract=join(tmp,'app.contract'), original=readFileSync(contract,'utf8');
    for(const [call,reason] of [
      ['sendGameMessage("world", "absent", 7)','no declared inbound topic absent'],
      ['sendGameMessage("world", "zoom", "large")','does not match game shape'],
      ['sendGameMessage("world", "edit", Patch(value=3))','different fields'],
      ['sendGameMessage("world", event, 7)','literal nonempty topic'],
    ]){
      writeFileSync(contract,original.replace('sendGameMessage("world", "zoom", 0.5)',call));
      const refused=Bun.spawnSync([webPublisher(process.env.EXACT_WEB_PUBLISHER),'--static-web','build',tmp,'--out',join(tmp,'refused'),'--json']);
      expect(refused.exitCode).not.toBe(0);
      expect(refused.stdout.toString()).toContain(reason);
    }
    writeFileSync(contract,original);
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
    await evaluate("mounts[1].options.onRecord({count:3},1);mounts[1].options.onRecord({count:2},1);mounts[1].settle(true)");
    await wait('ready HUD',"!mounts[1].canvas.parentElement.inert && id('count').textContent==='3'");
    await evaluate("id('post').click();mounts[1].options.onMessage('edit',{value:7})");
    expect(await evaluate("[mounts[1].posts,JSON.parse(id('event').textContent)]")).toEqual([
      ['add',['edit',{file:'table',patch:{value:3}}],['zoom',0.5]],{topic:'edit',payload:{value:7}}
    ]);
    await evaluate("mounts[1].options.onMessage('wide',{id:9007199254740991n})");
    expect(await evaluate("JSON.parse(id('event').textContent).payload.id")).toBe(Number.MAX_SAFE_INTEGER);
    await evaluate("mounts[1].options.onMessage('wide',{id:9007199254740993n});mounts[1].options.onMessage('next',7)");
    expect(await evaluate("[id('error').textContent.includes('safe integer'),JSON.parse(id('event').textContent).topic]")).toEqual([true,'next']);
    await evaluate("mounts[1].options.onMessage('invalid',[Infinity])");
    expect(await evaluate("id('error').textContent")).toContain('finite number');
    await evaluate("mounts[1].reject(Error('zoom refused'))");
    await wait('send refusal', "id('error').textContent.includes('zoom refused')");
    const liveError=await evaluate("id('error').textContent");
    await evaluate("id('post').click()");
    await evaluate("id('toggle').click();id('toggle').click()");
    await wait('third mount','mounts.length===3');
    await evaluate("mounts[1].reject(Error('old rejection'))");
    expect(await evaluate("id('error').textContent")).toBe(liveError);
    await evaluate("mounts[2].fail(Error('device unavailable'))");
    await wait('startup error',"id('error').textContent.includes('device unavailable')");
    expect(await evaluate('[mounts[1].closes,mounts[2].canvas.parentElement.inert]')).toEqual([1,false]);
  }finally{
    await browser?.close();
    server?.stop(true);
    rmSync(tmp,{recursive:true,force:true});
  }
},45000);
