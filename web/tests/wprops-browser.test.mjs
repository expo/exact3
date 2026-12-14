import {beforeAll,afterAll,test,expect} from 'bun:test';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady} from './support/browser.mjs';
let browser,session,server,temp,html,requests=[],rowRound=0,stateHTML,nestedHTML,symbolHTML,liveSymbolHTML,alertHTML,navHTML;
const send=(method,params={})=>browser.cdp.send(method,params,session);
async function evaluate(expression){const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value;}
beforeAll(async()=>{
  temp=mkdtempSync(resolve(tmpdir(),'exact-wprops-'));
  const path=resolve(temp,'page.html'),statePath=resolve(temp,'state.html'),nestedPath=resolve(temp,'nested.html'),symbolPath=resolve(temp,'symbol.html'),liveSymbolPath=resolve(temp,'live-symbol.html'),alertPath=resolve(temp,'alerts.html'),navPath=resolve(temp,'nav.html');
  const run=Bun.spawnSync(['cargo','test','-q','-p','exact-static-web','--test','wprops','--','--include-ignored'],{cwd:resolve(import.meta.dir,'../..'),env:{...process.env,EXACT_WPROPS_PAGE:path,EXACT_WPROPS_STATE_PAGE:statePath,EXACT_WPROPS_NESTED_PAGE:nestedPath,EXACT_WPROPS_SYMBOL_PAGE:symbolPath,EXACT_WPROPS_LIVE_SYMBOL_PAGE:liveSymbolPath,EXACT_WPROPS_ALERT_PAGE:alertPath,EXACT_WPROPS_NAV_PAGE:navPath},stdout:'inherit',stderr:'inherit'});
  if(run.exitCode)throw Error('property fixture did not publish');
  html=readFileSync(path,'utf8');stateHTML=readFileSync(statePath,'utf8');nestedHTML=readFileSync(nestedPath,'utf8');symbolHTML=readFileSync(symbolPath,'utf8');liveSymbolHTML=readFileSync(liveSymbolPath,'utf8');alertHTML=readFileSync(alertPath,'utf8');navHTML=readFileSync(navPath,'utf8');
  server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(request){const url=new URL(request.url);if(url.pathname==='/rows'){if(stale(request))return Response.json([]);rowRound++;return Response.json([1,2].map(id=>({id:String(id),image:`/product-${id}-${rowRound}.svg`})));}if(url.pathname==='/groups')return Response.json([1,2].map(id=>({id:`group ${id}`,products:[{id:'same item'}]})));if(url.pathname.endsWith('.svg')){if(!stale(request))requests.push(url.pathname);return new Response('<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>',{headers:{'content-type':'image/svg+xml','cache-control':'no-store'}});}let page=(url.pathname==='/state'?stateHTML:url.pathname==='/nested'?nestedHTML:url.pathname==='/symbol'?symbolHTML:url.pathname==='/live-symbol'?liveSymbolHTML:url.pathname==='/alerts'?alertHTML:url.pathname==='/nav'?navHTML:html).replaceAll('https://wprops.example',`http://127.0.0.1:${server.port}`);if(url.searchParams.has('eager'))page=page.replaceAll("loading:'lazy'","loading:'eager'").replaceAll('loading="lazy"','loading="eager"');return new Response(page,{headers:{'content-type':'text/html','cache-control':'no-store'}});}});
  browser=await cdpBrowser();({sessionId:session}=await browser.page('about:blank'));
  await send('Emulation.setDeviceMetricsOverride',{width:800,height:600,deviceScaleFactor:1,mobile:false});
},120000);
afterAll(async()=>{await browser?.close();server?.stop();if(temp)rmSync(temp,{recursive:true,force:true});});
// A page that an earlier navigation left loading can still ask for rows and images after the
// counts are reset; its referrer names its own visit, and the server leaves it out of both.
let visit='';
const stale=request=>{const from=request.headers.get('referer');if(!from)return false;const v=new URL(from).searchParams.get('v');return v!==null&&v!==visit;};
async function navigate(eager=false){requests=[];rowRound=0;visit=crypto.randomUUID();await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/?v=${visit}${eager?'&eager':''}`});await fixtureReady({evaluate},'property rows',`!!document.querySelector('[data-testid="image-2"]')`);await evaluate(`document.querySelector('[data-testid="alert"]').showModal();true`);}
async function ax(){const r=await send('Runtime.evaluate',{expression:`document.querySelector('[data-testid="alert"]')`});const {node}=await send('DOM.describeNode',{objectId:r.result.objectId});const {nodes}=await send('Accessibility.getPartialAXTree',{backendNodeId:node.backendNodeId,fetchRelatives:false});const n=nodes.find(n=>n.role?.value==='alertdialog');return [n?.name?.value,n?.description?.value];}
async function reading(){return evaluate(`(()=>{const q=id=>document.querySelector('[data-testid="'+id+'"]');return {image:q('state-image').getAttribute('src'),disabled:[q('disabled').disabled,getComputedStyle(q('disabled')).opacity],rows:[1,2].map(id=>{const c=q('control-'+id),t=q('target-'+id);return [document.getElementById(c.getAttribute('aria-controls'))===t,document.querySelectorAll('[id="'+CSS.escape(t.id)+'"]').length]}),viewport:[document.querySelectorAll('meta[name="viewport"]').length,document.querySelector('meta[name="viewport"]').content],symbols:document.querySelectorAll('svg symbol').length};})()`);}
const awaiting=JSON.parse(readFileSync(resolve(import.meta.dir,'wprops-awaited.json'),'utf8')).includes('viewportFit');
const reference={image:'/second.svg',disabled:[true,'0.6'],rows:[[true,1],[true,1]],viewport:[1,'width=device-width,initial-scale=1'+(awaiting?'':',viewport-fit=cover')],symbols:0};
async function compare(seed=''){
  await navigate();
  await evaluate(`document.querySelector('[data-testid="alert"]').close();document.querySelector('[data-testid="change"]').click();true`);
  await fixtureReady({evaluate},'image change',`document.querySelector('[data-testid="state-image"]').getAttribute('src')==='/second.svg'`);
  await evaluate(`document.querySelector('[data-testid="alert"]').showModal();true`);
  await evaluate(`(()=>{const q=id=>document.querySelector('[data-testid="'+id+'"]');switch(${JSON.stringify(seed)}){case 'frozen':q('state-image').src='/first.svg';break;case 'duplicate-id':q('target-2').id=q('target-1').id;break;case 'wrong-row':q('control-2').setAttribute('aria-controls',q('target-1').id);break;case 'alert-name':q('alert').removeAttribute('aria-labelledby');q('alert').setAttribute('aria-label','Wrong');break;case 'unused-symbol':document.body.insertAdjacentHTML('beforeend','<svg><symbol id="unused"></symbol></svg>');break;case 'viewport':document.head.append(document.querySelector('meta[name="viewport"]').cloneNode());break;}})()`);
  const read=await reading(),tree=await ax();return JSON.stringify(read)===JSON.stringify(reference)&&JSON.stringify(tree)===JSON.stringify(['Remove item?','This cannot be undone.']);
}
test('properties match literal document and accessible dialog parts',async()=>{
  expect(await compare()).toBe(true);
  const real=await ax();
  await evaluate(`document.body.innerHTML='<dialog open role="alertdialog" aria-labelledby="title" aria-describedby="message" data-testid="alert"><p id="title">Remove item?</p><p id="message">This cannot be undone.</p><button>Cancel</button></dialog>'`);
  expect(real).toEqual(await ax());
},120000);
test('retained property seeds are refused by the same comparison',async()=>{for(const seed of ['frozen','duplicate-id','wrong-row','alert-name','unused-symbol','viewport']){expect(await compare(seed),seed).toBe(false);}},120000);
async function lazy(eager){await navigate(eager);await fetch(`http://127.0.0.1:${server.port}/product-1-9.svg`,{headers:{referer:`http://127.0.0.1:${server.port}/?v=earlier`}});await evaluate(`document.querySelector('[data-testid="alert"]').close();true`);await fixtureReady({evaluate},'first image',`document.querySelector('[data-testid="image-1"]').complete`);await new Promise(r=>setTimeout(r,300));const before=requests.filter(p=>p.startsWith('/product-')).length;await evaluate(`document.querySelector('[data-testid="image-2"]').scrollIntoView();true`);await fixtureReady({evaluate},'second image',`document.querySelector('[data-testid="image-2"]').complete`);return [before,requests.filter(p=>p.startsWith('/product-')).length];}
test('native lazy loading delays distant rows and refuses the eager seed',async()=>{expect(await lazy(false)).toEqual([1,2]);expect(await lazy(true)).toEqual([2,2]);console.info('WPROPS_REQUESTS=1 before scroll, 2 after; eager seed=2 before');},120000);

test('resource image sources follow changed row data',async()=>{
  await navigate();await evaluate(`document.querySelector('[data-testid="alert"]').close();document.querySelector('[data-testid="refresh"]').click();true`);
  await fixtureReady({evaluate},'refreshed row image',`document.querySelector('[data-testid="image-1"]').getAttribute('src')==='/product-1-2.svg'`);
  expect(await evaluate(`document.querySelector('[data-testid="image-2"]').getAttribute('src')`)).toBe('/product-2-2.svg');
},120000);
test('a scalar image source changes without a resource runtime',async()=>{
  await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/state`});
  await fixtureReady({evaluate},'scalar image',`!!document.querySelector('[data-testid="state-image"]')`);
  expect(await evaluate(`(()=>{const e=document.querySelector('[data-testid="state-image"]');const first=e.getAttribute('src');document.querySelector('[data-testid="change"]').click();return [first,e.getAttribute('src'),e.alt,e.loading,e.decoding]})()`)).toEqual(['/first.svg','/second.svg','State image','lazy','async']);
},120000);
test('nested rows keep token-safe keys and refuse decoded-id mutation',async()=>{
  for(const seed of [false,true]){
    await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/nested`});
    await fixtureReady({evaluate},'nested references',`document.querySelectorAll('[data-testid^="nested-"]').length===2`);
    if(seed)await evaluate(`(()=>{for(const e of document.querySelectorAll('[id]'))e.id=decodeURIComponent(e.id);for(const e of document.querySelectorAll('[aria-controls]'))e.setAttribute('aria-controls',decodeURIComponent(e.getAttribute('aria-controls')));})()`);
    const actual=await evaluate(`(()=>{const rows=[...document.querySelectorAll('[data-testid^="nested-"]')];return rows.map(row=>{const targets=row.querySelector('button').ariaControlsElements;return [targets?.[0]===row.lastElementChild,targets?.[1]===row.parentElement.firstElementChild,new Set([...document.querySelectorAll('[id]')].map(e=>e.id)).size===document.querySelectorAll('[id]').length]})})()`);
    if(seed)expect(actual).not.toEqual([[true,true,true],[true,true,true]]);else expect(actual).toEqual([[true,true,true],[true,true,true]]);
  }
},120000);

test('a live symbol changes its SVG paths on the same row', async () => {
  await send('Page.navigate', {url: `http://127.0.0.1:${server.port}/live-symbol`});
  await fixtureReady({evaluate}, 'live symbol', `!!document.querySelector('[data-testid="symbol-1"] path')`);
  const reading = await evaluate(`(() => {
    const icon = () => document.querySelector('[data-testid="symbol-1"]');
    const before = icon();
    const paths = before.innerHTML;
    document.querySelector('[data-testid="change-symbol"]').click();
    return [icon() === before, icon().localName, icon().querySelectorAll('path').length > 0, icon().innerHTML !== paths];
  })()`);
  expect(reading).toEqual([true, 'svg', true, true]);
});

test('only named portable glyphs ship and their tinted paths match literal SVG',async()=>{
  for(const path of ['/symbol','/live-symbol']){
    await send('Page.navigate',{url:`http://127.0.0.1:${server.port}${path}`});
    await fixtureReady({evaluate},'symbol glyph',`!!document.querySelector('svg path')`);
    const clips=await evaluate(`(()=>{const glyph=document.querySelector('svg'),ref=document.createElement('div');ref.innerHTML='<svg viewBox="0 0 24 24" role="img" aria-label="Add" style="width:24px;height:24px;color:red;overflow:hidden"><path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"></path></svg>';document.body.append(ref);return [glyph,ref.firstChild].map(e=>{const b=e.getBoundingClientRect();return {x:b.x+scrollX,y:b.y+scrollY,width:b.width,height:b.height,scale:1}})})()`);
    const pictures=[];for(const clip of clips)pictures.push((await send('Page.captureScreenshot',{clip,captureBeyondViewport:true,fromSurface:true})).data);
    expect(pictures[0]).toBe(pictures[1]);
    expect(await evaluate(`document.querySelector('svg path').getAttribute('d')`)).toBe('M12 5v14M5 12h14');
  }
},120000);

test('dynamic image values refuse unsafe schemes through the actual scalar handler',async()=>{
  await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/state`});
  await fixtureReady({evaluate},'source input',`!!document.querySelector('[data-testid="source-input"]')`);
  for(const source of ['javascript:alert(1)','data:image/svg+xml,x','file:///image.svg','symbol:sf/flag.checkered','x\u0085y.svg']){
    const result=await evaluate(`(()=>{const input=document.querySelector('[data-testid="source-input"]');input.value=${JSON.stringify(source)};try{input.oninput({target:input,isComposing:false,stopPropagation(){}});return 'accepted'}catch(e){return e.message}})()`);
    expect(result).toContain('imageSource needs http, https or a relative browser URL');
  }
},120000);

test('repeated alerts have unique title and message ids without authored ids',async()=>{
  await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/alerts`});
  await fixtureReady({evaluate},'repeated alert labels',`document.querySelectorAll('dialog').length===2`);
  expect(await evaluate(`(()=>{const dialogs=[...document.querySelectorAll('dialog')];return dialogs.map(e=>[document.getElementById(e.getAttribute('aria-labelledby'))===e.firstElementChild,document.getElementById(e.getAttribute('aria-describedby'))===e.children[1],new Set([...document.querySelectorAll('[id]')].map(e=>e.id)).size===document.querySelectorAll('[id]').length])})()`)).toEqual([[true,true,true],[true,true,true]]);
},120000);

test('a symbol with no authored dimensions follows its font size',async()=>{
  await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/symbol`});
  await fixtureReady({evaluate},'default symbol size',`!!document.querySelector('[data-testid="default-symbol"]')`);
  expect(await evaluate(`(()=>{const e=document.querySelector('[data-testid="default-symbol"]'),b=e.getBoundingClientRect();return [b.width,b.height]})()`)).toEqual([20,20]);
},120000);

test('an unchanged scalar image makes no DOM write and refuses an extra-write seed',async()=>{
  for(const seed of [false,true]){
    await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/state`});
    await fixtureReady({evaluate},'scalar image observer',`!!document.querySelector('[data-testid="state-image"]')`);
    const actual=await evaluate(`(async()=>{const e=document.querySelector('[data-testid="state-image"]'),button=document.querySelector('[data-testid="change"]');let count=0;const observer=new MutationObserver(records=>count+=records.length);observer.observe(e,{attributes:true,attributeFilter:['src']});button.click();await Promise.resolve();const first=count;count=0;if(${seed}){const run=button.onclick;button.onclick=event=>{run(event);e.setAttribute('src',e.getAttribute('src'));};}button.click();await Promise.resolve();observer.disconnect();return [first,count]})()`);
    if(seed)expect(actual).not.toEqual([1,0]);else expect(actual).toEqual([1,0]);
  }
},120000);

test('navigation metadata keeps the authored header and scroller as literal document structure',async()=>{
  await send('Page.navigate',{url:`http://127.0.0.1:${server.port}/nav`});
  await fixtureReady({evaluate},'navigation metadata',`!!document.querySelector('#content')`);
  const read=`(()=>{const header=document.querySelector('header'),scroll=document.getElementById('content');return [header.querySelector('h1').textContent,header.querySelector('button').textContent,getComputedStyle(scroll).overflowY,document.querySelectorAll('[navigationBar],[navigationScroll]').length,document.scripts.length]})()`;
  const actual=await evaluate(read);
  await evaluate(`document.body.innerHTML='<main><header><h1>Heading</h1><button>Action</button></header><div id="content" style="height:500px;overflow:auto">Content</div></main>'`);
  expect(actual).toEqual(await evaluate(read));
},120000);

async function imageAX(expression){
  const value=await send('Runtime.evaluate',{expression});const {node}=await send('DOM.describeNode',{objectId:value.result.objectId});
  const {nodes}=await send('Accessibility.getPartialAXTree',{backendNodeId:node.backendNodeId,fetchRelatives:false});
  const target=nodes.find(n=>n.backendDOMNodeId===node.backendNodeId);if(!target)throw Error('the image must have a native accessibility record');
  return [target.ignored,target.name?.value??''];
}
test('empty symbol alt is decorative in static and live output like a native image',async()=>{
  for(const [path,id]of [['/symbol','decorative-symbol'],['/live-symbol','symbol-1']]){
    await send('Page.navigate',{url:`http://127.0.0.1:${server.port}${path}`});
    await fixtureReady({evaluate},'decorative glyph',`!!document.querySelector('[data-testid="${id}"]')`);
    const actual=await imageAX(`document.querySelector('[data-testid="${id}"]')`);
    await evaluate(`(()=>{const e=document.createElement('img');e.alt='';e.src='/first.svg';e.id='native-empty-alt';document.body.append(e)})()`);
    expect(actual).toEqual(await imageAX(`document.getElementById('native-empty-alt')`));
  }
},120000);
