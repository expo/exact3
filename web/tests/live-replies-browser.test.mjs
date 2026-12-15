import {expect, test} from 'bun:test';
import {mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {staticPublication} from '../serve/static-publication.mjs';
import {webPublisher} from './support/browser.mjs';

const fixture=join(import.meta.dir,'fixtures/live-replies');
const cli=webPublisher(process.env.EXACT_WEB_PUBLISHER);
const frame=(text,snapshot=false)=>'data: '+JSON.stringify({text,snapshot})+'\r\n\r\n';
const encode=value=>new TextEncoder().encode(value);
async function until(predicate,description){
  for(let i=0;i<400;i++){
    if(await predicate())return;
    await Bun.sleep(10);
  }
  throw Error('No '+description);
}

test('stream admission follows the selected target',()=>{
  for(const args of [[],['web']]){
    const checked=Bun.spawnSync([cli,'check',...args,'--json'],{cwd:fixture});
    expect(JSON.parse(checked.stdout).result.ok).toBe(true);
    expect(checked.exitCode).toBe(0);
  }
  for(const target of ['--strict','ios','android','macos']){
    const checked=Bun.spawnSync([cli,'check',target,'--json'],{cwd:fixture});
    expect(checked.exitCode).toBe(1);
    expect(checked.stdout.toString()).toContain('event-stream-target');
  }
},30000);

for(const dev of [false,true])test('ordered live replies and selected Markdown dev='+dev,async()=>{
  const root=mkdtempSync(join(tmpdir(),'exact-live-replies-'));
  const out=join(root,'site');
  let browser,server;
  const requests=[],errors=[],warnings=[];
  try{
    const built=Bun.spawnSync([cli,'--static-web','build',fixture,...dev?['--dev']:[],'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString().slice(0,1300)).toBe(0);
    writeFileSync(out+'.json',built.stdout);
    const serve=staticPublication(out);
    let strict=false;
    server=Bun.serve({hostname:'127.0.0.1',port:0,fetch:async req=>{
      if(new URL(req.url).pathname==='/changes'){
        let control;
        const body=new ReadableStream({start(c){control=c;c.enqueue(encode(': heartbeat\n\n'));}});
        const call={accept:req.headers.get('accept'),send:text=>control.enqueue(encode(text)),
          close:()=>control.close(),aborted:false};
        req.signal.addEventListener('abort',()=>call.aborted=true);
        requests.push(call);
        return new Response(body,{headers:{'Content-Type':'text/event-stream; charset=UTF-8'}});
      }
      const {found}=await serve('/');
      return new Response(found.body,{headers:{'Content-Type':'text/html; charset=utf-8',
        'Content-Security-Policy':strict?found.policy.replace(" 'wasm-unsafe-eval'",''):found.policy}});
    }});
    browser=await suiteBrowser();
    const page=await browser.newPage();
    await page.clock.install();
    page.on('pageerror',error=>errors.push(error.message));
    page.on('console',msg=>{if(msg.type()==='warning')warnings.push(msg.text());});
    page.setDefaultTimeout(4000);
    const click=name=>page.getByRole('button',{name,exact:true}).click();
    const show=(id,text)=>until(async()=>await page.getByTestId(id).textContent()===text,id+'='+text);
    const next=async n=>{await until(()=>requests.length>n,'request '+n);return requests[n];};
    try{
      await page.goto(server.url.href,{waitUntil:'domcontentloaded'});
      const first=await next(0);
      expect(first.accept).toBe('text/event-stream');
      await show('opens','1');
      await show('status','waiting');
      first.send(frame('first',true)+frame('**second**'));
      await show('history','first, **second**');
      await show('selected','second');
      await show('status','ready');
      first.send(frame('pause')+frame('late'));
      await show('history','first, **second**, pause');
      await until(()=>first.aborted,'cancelled reader');
      await click('Follow');
      const second=await next(1);
      await show('opens','2');
      await show('history','first, **second**, pause');
      second.send(frame('new',true)+'data: {}\n\n'+frame('late'));
      await show('status','failed');
      await show('history','new');
      await show('ends','1');
      await click('Reconnect');
      const third=await next(2);
      third.send(frame('[link](https://example.org)'));
      await show('selected','[link](https://example.org)');
      third.send(frame('**formatted again**'));
      await show('selected','formatted again');
      third.send(frame('![inert](image.png)')+'data: partial');
      third.close();
      await show('ends','2');
      await show('selected','![inert](image.png)');
      expect(await page.locator('a,img').count()).toBe(0);
      await click('Reconnect');
      const fourth=await next(3);
      fourth.send(':'+('x'.repeat(65536)));
      await show('status','failed');
      await show('ends','3');
      await click('Reconnect');
      await next(4);
      await show('status','failed');
      await show('ends','4');
      await click('Reconnect');
      const reopened=await next(5);
      await click('Reconnect');
      const last=await next(6);
      await until(()=>reopened.aborted,'retired request on refresh');
      const other=await browser.newPage();
      await other.goto(server.url.href,{waitUntil:'domcontentloaded'});
      const peer=await next(7);
      await other.close();
      await until(()=>peer.aborted,'retired observer');
      last.send(frame('still here',true));
      await show('selected','still here');
      await show('ends','4');
      // A background tab can delay the next task after bytes have arrived.
      await page.clock.pauseAt(new Date(await page.evaluate(()=>Date.now())+100));
      await page.evaluate(()=>{
        const schedule=window.setTimeout.bind(window);
        window.setTimeout=(fn,ms,...args)=>schedule(fn,ms===0?4000:ms,...args);
      });
      last.send(Array.from({length:40},(_,i)=>frame(String(i))).join(''));
      await until(async()=>/^\d+$/.test(await page.getByTestId('selected').textContent()),'batch delivery');
      await page.clock.runFor(4001);
      await show('history','32, 33, 34, 35, 36, 37, 38, 39');
      await show('status','ready');
      await page.clock.resume();
      strict=true;
      await page.reload({waitUntil:'domcontentloaded'});
      await until(()=>last.aborted,'retired page');
      (await next(8)).send(frame('**literal**'));
      await show('selected','**literal**');
      await until(()=>warnings.some(w=>w.includes('literal text')),'policy fallback');
      expect(errors).toEqual([]);
    }catch(error){
      console.error({errors,warnings,requests:requests.length,text:(await page.locator('body').innerText()).slice(0,200)});
      throw error;
    }
  }finally{
    await browser?.close();
    server?.stop(true);
    rmSync(root,{recursive:true,force:true});
  }
},45000);

// One byte per read forces the decoder through every split regardless of TCP buffering.
test('a split event upgrades only the current text after the reader loads',async()=>{
  const root=mkdtempSync(join(tmpdir(),'exact-live-split-'));
  const out=join(root,'site');
  let browser;
  try{
    const built=Bun.spawnSync([cli,'--static-web','build',fixture,'--out',out,'--json']);
    expect(built.exitCode).toBe(0);
    browser=await suiteBrowser();
    const page=await browser.newPage();
    await page.clock.install({time:new Date(0)});
    await page.clock.pauseAt(new Date(1000));
    await page.route('https://replies.example/',route=>route.fulfill({path:join(out,'index.html')}));
    await page.addInitScript(()=>{
      const original=WebAssembly.instantiate.bind(WebAssembly);
      const ready=new Promise(resolve=>globalThis.loadReader=resolve);
      WebAssembly.instantiate=async(...args)=>{await ready;return original(...args);};
      const bytes=new TextEncoder();
      globalThis.fetch=async()=>{
        await new Promise(resolve=>setTimeout(resolve,2000));
        return new Response(new ReadableStream({start(c){
          const bytewise=s=>{for(const n of bytes.encode(s))c.enqueue(Uint8Array.of(n));};
          globalThis.firstEvents=()=>{
            bytewise('\uFEFF: beat\revent: change\r\ndata: {"snapshot":true,\ndata: "text":"old"}\r\r');
            bytewise('data:{"snapshot":false,"text":"**café ☕**"}\r\n\r\n');
          };
          globalThis.sendText=value=>c.enqueue(bytes.encode('data: '+JSON.stringify({text:value,snapshot:true})+'\n\n'));
          globalThis.badUTF8=()=>c.enqueue(Uint8Array.of(100,97,116,97,58,255,10,10));
        }}),{headers:{'Content-Type':'text/event-stream'}});
      };
    });
    await page.goto('https://replies.example/');
    const shows=(id,text)=>until(async()=>await page.getByTestId(id).textContent()===text,id+' current text');
    await page.clock.runFor(2000);
    await shows('opens','1');
    await page.clock.runFor(2000);
    await page.evaluate(()=>firstEvents());
    await page.clock.resume();
    await shows('history','old, **café ☕**');
    await shows('selected','**café ☕**');
    await page.evaluate(()=>loadReader());
    await shows('selected','café ☕');
    for(const value of ['**'+('é'.repeat(8200))+'**','**x** '.repeat(514),'**literal** [x](https://example.org)','<i>inert</i>']){
      await page.evaluate(text=>sendText(text),value);
      await shows('selected',value);
    }
    expect(await page.locator('i,a,img').count()).toBe(0);
    await page.evaluate(()=>badUTF8());
    await shows('status','failed');
    await shows('selected','<i>inert</i>');
  }finally{
    await browser?.close();
    rmSync(root,{recursive:true,force:true});
  }
},30000);

test('a stream callback can read a page status derive that the view never reads',async()=>{
  const app=mkdtempSync(join(tmpdir(),'exact-stream-pages-'));
  const out=join(app,'site');
  let browser;
  try{
    writeFileSync(join(app,'app.json'),JSON.stringify({
      name:'History',app:{id:'dev.exact.history',name:'History'},
      event_streams:{event:{on_event:'record'}},
    }));
    // The page projection bypasses the derive cache. Only the callback needs it.
    writeFileSync(join(app,'app.contract'),`type Batch = { items: string[2], token: string? }
source changes() -> string:
  origin serving
  url "/changes"
source history(after: string) -> Batch:
  origin serving
  url "/history/{after}"
component App:
  state seen = ""
  resource event = changes()
  resource feed = history(cursor ?? "first")
    pages cursor: string
    next page => page.token
    limit 2
  derive displayed = feed.map(page => page.items).flat()
  derive moreAvailable = hasMore(feed)
  action record:
    seen = moreAvailable ? event : "done"
  action advance:
    more feed
  view:
    column:
      text displayed.length testId="count"
      text (failed(event) ? "failed" : seen) testId="seen"
      button "More" press=advance
`);
    const built=Bun.spawnSync([cli,'--static-web','build',app,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString().slice(0,700)).toBe(0);
    browser=await suiteBrowser();
    const page=await browser.newPage();
    await page.route('https://history.example/',route=>route.fulfill({path:join(out,'index.html')}));
    await page.addInitScript(()=>{
      globalThis.fetch=async url=>{
        const path=new URL(url,location.href).pathname;
        if(path==='/history/first')return Response.json({items:['one'],token:'one'});
        if(path==='/history/one')return Response.json({items:['two'],token:'two'});
        if(path!=='/changes')throw Error('Unexpected request '+path);
        return new Response(new ReadableStream({start(controller){
          globalThis.sendEdit=()=>controller.enqueue(new TextEncoder().encode('data: "edit"\n\n'));
        }}),{headers:{'Content-Type':'text/event-stream'}});
      };
    });
    await page.goto('https://history.example/');
    const count=page.getByTestId('count'),seen=page.getByTestId('seen');
    await until(async()=>await count.textContent()==='1','first page');
    await page.evaluate(()=>sendEdit());
    await until(async()=>await seen.textContent()!=='','first event');
    expect(await seen.textContent()).toBe('edit');
    await page.getByRole('button',{name:'More'}).click();
    await until(async()=>await count.textContent()==='2','last page');
    await page.evaluate(()=>sendEdit());
    await until(async()=>await seen.textContent()!=='edit','second event');
    expect(await seen.textContent()).toBe('done');
  }finally{
    await browser?.close();
    rmSync(app,{recursive:true,force:true});
  }
},30000);

test('publication checks callbacks and ships no unused reader',()=>{
  const app=mkdtempSync(join(tmpdir(),'exact-stream-declaration-'));
  const options=JSON.parse(readFileSync(join(fixture,'app.json')));
  let n=0;
  const build=()=>{
    writeFileSync(join(app,'app.json'),JSON.stringify(options));
    const out=join(app,'build-'+(++n));
    const result=Bun.spawnSync([cli,'--static-web','build',app,'--out',out,'--json']);
    return {out,result,json:JSON.parse(result.stdout)};
  };
  try{
    writeFileSync(join(app,'app.contract'),readFileSync(join(fixture,'app.contract')));
    options.event_streams.event.on_end='reconnect';
    expect(build().result.stdout.toString()).toContain('never refresh');
    options.event_streams.event.on_end='absent';
    const missing=build();
    const checked=Bun.spawnSync([cli,'check','web','--json'],{cwd:app});
    expect(checked.exitCode).toBe(1);
    expect(missing.json.findings[0].message).toContain('Missing stream action');
    const errors=JSON.parse(checked.stdout).findings.filter(f=>f.severity==='error');
    expect(errors.map(f=>f.message)).toEqual([missing.json.findings[0].message]);
    // Only the editor buffer moves the callback into a child component.
    const source=readFileSync(join(app,'app.contract'),'utf8');
    const editor=source.replace('  action closed:\n    ends = ends + 1\n','')
      .replace('component StreamCount(value: number):',
        'component StreamCount(value: number):\n  state ends = 0\n  action closed:\n    ends = ends + 1');
    for(const callback of ['closed','StreamCount::closed']){
      options.event_streams.event.on_end=callback;
      writeFileSync(join(app,'app.json'),JSON.stringify(options));
      const unsaved=Bun.spawnSync([cli,'check','web','--stdin','--stdin-as','app.contract','--json'],
        {cwd:app,stdin:Buffer.from(editor)});
      expect(unsaved.exitCode).toBe(1);
      const errors=JSON.parse(unsaved.stdout).findings.filter(f=>f.severity==='error');
      expect(errors.map(f=>f.message)).toEqual(['Missing stream action '+callback+' on the root component']);
    }
    delete options.event_streams;
    writeFileSync(join(app,'app.contract'),'component App:\n  view:\n    text "**ready**" markup="markdown"\n');
    const unused=build();
    expect(unused.result.exitCode).toBe(0);
    expect(unused.json.result.reader_policies).toBeUndefined();
    delete options.web_live_markdown;
    const original=build();
    expect(readFileSync(join(unused.out,'index.html'))).toEqual(readFileSync(join(original.out,'index.html')));
  }finally{rmSync(app,{recursive:true,force:true});}
},30000);

test('a standalone state edit updates the selected preview without a stream',async()=>{
  const app=mkdtempSync(join(tmpdir(),'exact-selected-preview-'));
  const out=join(app,'site');
  let browser;
  try{
    writeFileSync(join(app,'app.json'),JSON.stringify({app:{id:'dev.exact.selected',name:'Preview'},name:'Preview',web_live_markdown:true}));
    writeFileSync(join(app,'app.contract'),`component Preview:
  state body = "**first**"
  action changeText:
    body = "*another*"
  view:
    column:
      text body markup="markdown" testId="doc"
      button "Replace" press=changeText
`);
    const built=Bun.spawnSync([cli,'--static-web','build',app,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString().slice(0,700)).toBe(0);
    const html=readFileSync(join(out,'index.html'),'utf8');
    expect(html).not.toContain('text/event-stream');
    browser=await suiteBrowser();
    const page=await browser.newPage();
    await page.route('https://preview.example/',route=>route.fulfill({body:html,contentType:'text/html'}));
    await page.goto('https://preview.example/');
    const doc=page.getByTestId('doc');
    await until(async()=>await doc.textContent()==='first','strong text');
    expect(Number(await doc.locator('span').evaluate(el=>getComputedStyle(el).fontWeight))).toBeGreaterThan(500);
    await page.getByRole('button',{name:'Replace'}).click();
    await until(async()=>await doc.textContent()==='another','new text');
    expect(await doc.locator('span').evaluate(el=>getComputedStyle(el).fontStyle)).toBe('italic');
  }finally{
    await browser?.close();
    rmSync(app,{recursive:true,force:true});
  }
},30000);

for(const mode of ['direct','forwarded','siblings','guarded'])test('live Markdown follows keyed resource rows, '+mode,async()=>{
  const forwarded=mode==='forwarded';
  const guarded=mode==='guarded';
  const siblings=mode==='siblings';
  const row=guarded?`column gap=4 padding=2:
          text e.id
          if e.assistant:
            text e.text markup="markdown" testId=e.id
          else:
            text e.text`:siblings?`text e.id
        text e.text markup="markdown" testId="reply"
        text "**plain**"`:'text e.text markup="markdown" testId="reply"';
  const app=mkdtempSync(join(tmpdir(),'exact-live-transcript-'));
  const out=join(app,'site');
  let browser;
  try{
    const config={app:{id:'dev.exact.transcript',name:'Transcript'},name:'Transcript',host:{web:{}}};
    const source=`type Entry = { id: string, text: string, assistant: bool }
type Reply = { entries: Entry[] }

component App:
  state query = "Hello"
  ${guarded?`state ready = false
  action start:
    ready = true
  action hide:
    query = "hide"
  `:''}resource reply = chat(query)${guarded?' when ready':''} as shape Reply else empty()
  action change:
    query = "World"
  action reorder:
    query = "swap"
  action remove:
    query = "remove"
  action unformatted:
    query = "literal"
  view:
    column:
      ${guarded?`button "Start" press=start
      button "Hide" press=hide
      `:''}button "Change" press=change
      button "Swap" press=reorder
      button "Remove" press=remove
      button "Literal" press=unformatted
      ${forwarded?`Transcript(entries=reply.entries)

component Transcript:
  props:
    entries: Entry[]
  view:
    column:
      `:''}for e in ${forwarded?'entries':'reply.entries'} key=e.id:
        ${row}
`;
    writeFileSync(join(app,'app.ts'),`export function chat(query: string) {
  const one = {id:"one",assistant:query!=="hide",text:query === "literal" ? "[inert](https://example.org)" :
    query === "Hello" ? "**Hello**" : "**World**"};
  const two = {id:"two",assistant:true,text:"*café*"};
  return {entries:query === "swap" ? [two,one] :
    query === "remove" || query === "literal" ? [one] : [one,two]};
}`);
    writeFileSync(join(app,'app.contract'),source);
    const check=()=>Bun.spawnSync([cli,'check','web','app.contract','--json'],{cwd:app});
    writeFileSync(join(app,'app.json'),JSON.stringify(config));
    const rejected=check();
    expect(rejected.exitCode).toBe(1);
    expect(rejected.stdout.toString()).toContain(forwarded?'component property':guarded||siblings?'second node':'not baked');
    writeFileSync(join(app,'app.json'),JSON.stringify({...config,web_live_markdown:true}));
    if(siblings){
      for(const extra of ['text e.text markup="markdown"','button "Change" press=change']){
        writeFileSync(join(app,'app.contract'),source.replace('text "**plain**"',extra));
        const invalid=check();
        expect(invalid.exitCode).toBe(1);
        expect(invalid.stdout.toString()).toContain('row has a second node');
      }
    }
    const computed=source.replace('reply.entries','reply.entries.filter(e => e.id != "")');
    writeFileSync(join(app,'app.contract'),computed);
    expect(check().stdout.toString()).toContain('Row Markdown list');
    writeFileSync(join(app,'app.contract'),source);
    const checked=check();
    expect(checked.exitCode,checked.stdout.toString().slice(0,900)).toBe(0);
    const built=Bun.spawnSync([cli,'--static-web','build',app,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString().slice(0,900)).toBe(0);
    writeFileSync(out+'.json',built.stdout);
    const serve=staticPublication(out);
    browser=await suiteBrowser();
    const page=await browser.newPage();
    page.setDefaultTimeout(4000);
    const errors=[];
    page.on('pageerror',error=>errors.push(error.message));
    await page.route('https://transcript.example/**',async route=>{
      const {found}=await serve(new URL(route.request().url()).pathname);
      if(!found)return route.abort();
      const headers={'Content-Type':found.policy?'text/html; charset=utf-8':'text/javascript'};
      if(found.policy)headers['Content-Security-Policy']=found.policy;
      await route.fulfill({body:found.body,headers});
    });
    await page.addInitScript(()=>{
      const original=WebAssembly.instantiate.bind(WebAssembly);
      const ready=new Promise(resolve=>globalThis.loadReader=resolve);
      globalThis.parses=0;
      WebAssembly.instantiate=async(...args)=>{
        await ready;
        const {instance}=await original(...args);
        const reader=instance.exports;
        return {instance:{exports:{...reader,parse(){parses++;return reader.parse();}}}};
      };
    });
    const rows=page.getByTestId(guarded?/^(one|two)$/: 'reply');
    const show=async(texts,n)=>{
      await until(async()=>JSON.stringify(await rows.allTextContents())===JSON.stringify(texts),
        'replies '+texts);
      expect(await page.evaluate(()=>parses)).toBe(n);
      if(siblings)expect(await page.getByText('**plain**',{exact:true}).count()).toBe(texts.length);
    };
    const click=name=>page.getByRole('button',{name,exact:true}).click();
    await page.goto('https://transcript.example/');
    if(guarded){
      await show([],0);
      await click('Start');
    }
    await show(['**Hello**','*café*'],0);
    await page.evaluate(()=>loadReader());
    await show(['Hello','café'],2);
    const first=await rows.first().elementHandle();
    expect(await first.evaluate(el=>Number(getComputedStyle(el.firstElementChild).fontWeight))).toBeGreaterThan(500);
    await click('Change');
    await show(['World','café'],3);
    await click('Swap');
    await show(['café','World'],3);
    expect(await rows.last().evaluate((el,prior)=>el===prior,first)).toBe(true);
    await click('Remove');
    await show(['World'],3);
    await click('Literal');
    await show(['[inert](https://example.org)'],4);
    expect(await rows.locator('span,a,img').count()).toBe(0);
    await click('Change');
    await show(['World','café'],6);
    if(guarded){
      await click('Hide');
      await show(['café'],6);
      expect(await page.getByText('**World**',{exact:true}).count()).toBe(1);
      expect(await page.getByTestId('one').count()).toBe(0);
      await click('Change');
      await show(['World','café'],7);
      expect(await page.getByText('**World**',{exact:true}).count()).toBe(0);
    }
    expect(errors).toEqual([]);
  }finally{
    await browser?.close();
    rmSync(app,{recursive:true,force:true});
  }
},30000);

test('a stream callback alone can send ordered world messages',async()=>{
  const app=mkdtempSync(join(tmpdir(),'exact-stream-world-'));
  const out=join(app,'site');
  let browser;
  try{
    writeFileSync(join(app,'app.json'),JSON.stringify({
      app:{id:'dev.exact.stream',name:'Stream'},name:'Stream',
      event_streams:{row:{on_event:'sendEdit'}},web_worlds:{world:{dir:'world'}},
    }));
    writeFileSync(join(app,'app.contract'),`type Row = { text: string }
type Game = { live: bool }
source edits() -> Row:
  origin serving
  url "/edits"
component App:
  resource game = exactSurface("world") as shape Game
  resource row = edits() when game.live as shape Row else empty()
  action sendEdit:
    sendGameMessage("world", "edit", row.text)
  view:
    canvas surface=world() width=100 height=100 aria-label="Preview"
`);
    mkdirSync(join(app,'world'));
    writeFileSync(join(app,'world/bridge.json'),JSON.stringify({files:['embed.mjs'],messagesIn:{edit:'Str'}}));
    writeFileSync(join(app,'world/embed.mjs'),`export function mount(canvas,{onRecord}){
      window.log=[];
      return {
        ready:Promise.resolve().then(()=>{onRecord({live:true},1);return true}),
        send(topic,value){log.push([topic,value])},
        close(){}
      }
    }`);
    const built=Bun.spawnSync([cli,'--static-web','build',app,'--out',out,'--json']);
    expect(built.exitCode,built.stdout.toString().slice(0,1000)).toBe(0);
    writeFileSync(out+'.json',built.stdout);
    const serve=staticPublication(out);
    browser=await suiteBrowser();
    const page=await browser.newPage();
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    await page.route('**/*',async route=>{
      const path=new URL(route.request().url()).pathname;
      if(path==='/edits')return route.fulfill({contentType:'text/event-stream',body:frame('first')+frame('second')});
      const {found}=await serve(path);
      if(!found)return route.abort();
      return route.fulfill({contentType:path==='/'?'text/html':'text/javascript',body:found.body});
    });
    await page.goto('https://stream.example/');
    await until(async()=>errors.length || await page.evaluate(()=>window.log?.length>=2),'both messages');
    expect(errors).toEqual([]);
    expect(await page.evaluate(()=>window.log)).toEqual([['edit','first'],['edit','second']]);
  }finally{
    await browser?.close();
    rmSync(app,{recursive:true,force:true});
  }
},30000);
