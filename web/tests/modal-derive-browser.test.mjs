import {test,expect} from 'bun:test';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady} from './support/browser.mjs';
const once=(s,a,b)=>{expect(s.split(a).length, a).toBe(2);return s.replace(a,b)};
test('root derive validation precedes command preparation and native release',async()=>{
 const temp=mkdtempSync(resolve(tmpdir(),'exact-modal-'));let browser,server,html;
 try{
  const run=Bun.spawn(['cargo','test','-q','-p','exact-static-web','--test','modal_derive','--','--include-ignored'],{env:{...process.env,EXACT_MODAL_OUTPUT:temp},stdout:'inherit',stderr:'inherit'});expect(await run.exited).toBe(0);
  const expected=JSON.parse(readFileSync(resolve(temp,'runner.json'),'utf8'));
  server=Bun.serve({hostname:'127.0.0.1',port:0,fetch:()=>new Response(html,{headers:{'content-type':'text/html'}})});browser=await cdpBrowser();
  const readings=[];
  for(const mode of ['release','dev'])for(const seed of [false,true]){
   html=readFileSync(resolve(temp,`${mode}.html`),'utf8');
   // Preserve the code under test and move only command validation ahead of derives.
   if(seed){
    const stage='if(dialogCommands.length){const _dp=prepared;_df=document.activeElement;dialogBusy=[];try{prepareDialogs(_d,_po);}finally{prepared=_dp;}}';
    html=once(html,stage+'commitView();','commitView();');
    html=once(html,"d0('');prepared=view();",stage+"d0('');prepared=view();");
   }
   const {targetId,sessionId}=await browser.page();const send=(m,p={})=>browser.cdp.send(m,p,sessionId);
   const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
   try{
    await send('Page.enable');await send('Runtime.enable');await send('Page.navigate',{url:server.url.href});
    await fixtureReady({evaluate},'modal derive',`!!document.querySelector('[data-testid=reveal]')?.onclick`);
    await evaluate(`globalThis.preparations=0;globalThis.effects=0;const dialog=document.querySelector('dialog'),native=dialog.showModal.bind(dialog);Object.defineProperty(dialog,'showModal',{get(){preparations++;return ()=>{effects++;native()}}});`);
    expect(await evaluate(`document.querySelector('[data-testid=value]').textContent`)).toBe('10');
    const frames=[];
    for(const id of ['refuse','reveal','refuse']){
     const row=await evaluate(`(()=>{preparations=0;effects=0;const w=document.body.turnWork;if(w){w.turns=0;w.derives={};w.bindings=0}const start=performance.now();document.querySelector('[data-testid=${id}]').click();return {value:document.querySelector('[data-testid=value]').textContent,commands:effects,preparations,open:document.querySelector('dialog').open,ms:performance.now()-start,work:w?structuredClone(w):null};})()`);
     frames.push(row);
     if(id==='reveal'){expect(row.open).toBe(true);await evaluate(`document.querySelector('[data-testid=close]').click()`);expect(await evaluate(`document.querySelector('dialog').open`)).toBe(false);}
    }
    const passes=frames.every((r,i)=>r.value===expected[i].value&&r.commands===expected[i].commands&&(expected[i].accepted||r.preparations===0));
    expect(passes).toBe(!seed);
    if(seed)expect(frames[0]).toMatchObject({value:'10',commands:1,open:false});
    if(!seed&&mode==='dev')for(const r of frames){expect(r.work.turns).toBe(1);expect(r.work.derives).toEqual({'0':1});}
    readings.push({mode,seed,frames});
   }finally{await browser.cdp.send('Target.closeTarget',{targetId})}
  }
  console.info('MODAL_DERIVE='+JSON.stringify(readings));
 }finally{await browser?.close();server?.stop(true);rmSync(temp,{recursive:true,force:true})}
},120000);
