import {test,expect} from 'bun:test';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {seeds,seed} from './source-state-seeds.mjs';
const root=resolve(import.meta.dir,'../..'),sleep=ms=>new Promise(r=>setTimeout(r,ms));
const canonical=v=>JSON.stringify(v,(_,x)=>x&&typeof x==='object'&&!Array.isArray(x)?Object.fromEntries(Object.entries(x).sort(([a],[b])=>a.localeCompare(b))):x);
async function poll(read,want){for(let i=0;i<100;i++){if(canonical(await read())===canonical(want))return;await sleep(10)}expect(await read()).toEqual(want)}
test('keyed rows reconcile without rescanning or retaining old orders',()=>{
  const source=readFileSync(resolve(root,'web/src/sources-keyed.js'),'utf8');
  const ids=[],resources=[{members:[],each:true,entries:()=>ids.map(id=>[id,id]),initial:()=>'',gate:()=>false,args:id=>[id]}];
  const run=Function('resources','forced',source+';return gates')(resources,new Set());
  for(let i=0;i<64;i++){ids.push(i);run();}
  let reads=0;
  for(const row of resources.slice(1)){
    const key=row.key;
    Object.defineProperty(row,'key',{get(){reads++;return key}});
  }
  ids.reverse();
  run();
  expect(resources[0].members.map(i=>resources[i].key)).toEqual(ids.map(String));
  expect(reads).toBeLessThanOrEqual(2*ids.length);
  expect(resources.slice(1).some(row=>row.members)).toBe(false);
});

test('item requests match the runner over native fetch, including retired replies',async()=>{
  const dir=mkdtempSync(resolve(tmpdir(),'exact-items-'));let browser,html,requests=[],pending=[];
  const server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(req){if(new URL(req.url).pathname.startsWith('/read/')){requests.push(req.url);return new Promise(done=>pending.push(done));}return new Response(html,{headers:{'content-type':'text/html'}})}});
  try{
    const proc=Bun.spawn(['cargo','test','-q','-p','exact-static-web','--test','source_state','item_resources_match_runner','--','--include-ignored','--nocapture'],{cwd:root,env:{...process.env,EXACT_ITEM_RESOURCES_JOURNEY:resolve(dir,'journey.json')},stdout:'inherit',stderr:'inherit'});
    expect(await proc.exited).toBe(0);
    const {input,want}=JSON.parse(readFileSync(resolve(dir,'journey.json')));
    browser=await cdpBrowser();
    async function compare(document){
      html=document.replaceAll('https://items.example',server.url.origin);requests=[];pending=[];
      const {targetId,sessionId}=await browser.page(),call=(m,p)=>browser.cdp.send(m,p,sessionId),errors=[],cancelled=[];
      const listener=m=>{if(m.sessionId!==sessionId)return;if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);if(m.method==='Network.loadingFailed'&&m.params.canceled)cancelled.push(m.params.requestId)};
      browser.cdp.listeners.push(listener);
      async function evaluate(expression){const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value}
      const capture=()=>evaluate(`Object.fromEntries(${JSON.stringify(input.ids)}.map(id=>[id,document.querySelector('[data-testid="'+id+'"]')?.textContent??'missing']))`);
      try{
        await call('Runtime.enable');await call('Page.enable');await call('Network.enable');await call('Page.navigate',{url:server.url.href});
        await poll(capture,want.frames[0]);
        for(const [i,step]of input.steps.entries()){
          if(step.press){const point=await evaluate(`(()=>{const r=document.querySelector('[data-testid=${step.press}]').getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,...point});await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,...point});}
          else {await poll(()=>!!pending[step.reply],true);pending[step.reply](Response.json(step.body,{status:step.status??200}));pending[step.reply]=null;}
          await poll(capture,want.frames[i+1]);
        }
        await poll(()=>requests,want.requests.map(url=>url.replace('https://items.example',server.url.origin)));
        await poll(()=>cancelled.length,want.cancellations);expect(errors).toEqual([]);
      }finally{browser.cdp.listeners.splice(browser.cdp.listeners.indexOf(listener),1);await browser.cdp.send('Target.closeTarget',{targetId});for(const done of pending)done?.(new Response('{}'));}
    }
    await compare(input.html);
    // Native abort suppresses the late callback before the delivery door. The
    // hostless leg separately mutates that door; these seeds exercise native requests.
    for(const [name,from,to]of seeds.slice(1)){await expect(compare(seed(input.html,from,to)),name).rejects.toThrow();console.info('item resources native seed refused: '+name)}
    for(const [,from,to]of seeds)expect(()=>seed(input.html.replaceAll(from,''),from,to)).toThrow('exactly once');
    console.info('item resources Chrome: 4 requests (a=3, b=1), 9 frames, 1 native cancellation, 2 behavioral seeds; native fetch');
  }finally{server.stop(true);await browser?.close();rmSync(dir,{recursive:true,force:true})}
},90000);

test('constructed state is independent in two mounts in one browser realm',async()=>{
  const dir=mkdtempSync(resolve(tmpdir(),'exact-constructors-'));let browser,html;
  const server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(){return new Response(html,{headers:{'content-type':'text/html'}})}});
  try{
    const proc=Bun.spawn(['cargo','test','-q','-p','exact-static-web','--test','source_state','constructor_state_matches','--','--include-ignored','--nocapture'],{cwd:root,env:{...process.env,EXACT_CONSTRUCTOR_STATE_JOURNEY:resolve(dir,'journey.json')},stdout:'inherit',stderr:'inherit'});
    expect(await proc.exited).toBe(0);const {input,want}=JSON.parse(readFileSync(resolve(dir,'journey.json')));
    browser=await cdpBrowser();
    async function compare(document){
      const body=document.split('<body>')[1].split('</body>')[0];
      html=`<!doctype html><body><section data-copy="0">${body}</section><section data-copy="1">${body}</section></body>`;
      const {targetId,sessionId}=await browser.page(),call=(m,p)=>browser.cdp.send(m,p,sessionId),errors=[];
      const listener=m=>{if(m.sessionId===sessionId&&m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails)};browser.cdp.listeners.push(listener);
      async function evaluate(expression){const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value}
      const capture=()=>evaluate(`Array.from(document.querySelectorAll('[data-copy]'),root=>Object.fromEntries(${JSON.stringify(input.ids)}.map(id=>[id,root.querySelector('[data-testid="'+id+'"]')?.textContent??'missing'])))`);
      try{
        await call('Runtime.enable');await call('Page.enable');await call('Page.navigate',{url:server.url.href});await poll(capture,want.frames[0]);
        const aliased=await evaluate(`(()=>{const objects=v=>{const s=new Set();function visit(v){if(v&&typeof v==='object'){s.add(v);Object.values(v).forEach(visit)}}visit(v);return s};const a=objects(states[0]),b=objects(states[1]);return [...a].some(v=>b.has(v))})()`);
        expect(aliased).toBe(false);
        for(const [i,step]of input.steps.entries()){
          const point=await evaluate(`(()=>{const r=document.querySelector('[data-copy="${step.copy}"] [data-testid=change]').getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);
          await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,...point});await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,...point});await poll(capture,want.frames[i+1]);
        }
        expect(errors).toEqual([]);
      }finally{browser.cdp.listeners.splice(browser.cdp.listeners.indexOf(listener),1);await browser.cdp.send('Target.closeTarget',{targetId})}
    }
    await compare(input.html);
    for(let slot=0;slot<2;slot++){
      const anchor=`let s${slot}=`,value=input.html.split(anchor)[1].split(';')[0];
      await expect(compare(seed(input.html,anchor+value+';',`${anchor}(globalThis.sharedInitializer${slot}??=(${value}));`))).rejects.toThrow();
    }
    console.info('constructor state Chrome: 2 mounts, 3 paired frames, 12 text observations, shared record and payload-option seeds refused');
  }finally{server.stop(true);await browser?.close();rmSync(dir,{recursive:true,force:true})}
},90000);
