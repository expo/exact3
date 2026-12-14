import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {documentFor,publication} from '../routes-publication.mjs';
import {siteFor} from '../routes-browser.mjs';
import {fixtureReady} from '../support/browser.mjs';
import {once} from '../support/differential.mjs';
const settle=p=>p.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');
const active=`[...document.querySelectorAll('[data-testid="'+id+'"]')].find(n=>!n.closest('[inert]'))`;
async function click(p,id){await p.evaluate(`(()=>{const id=${JSON.stringify(id)},n=${active};if(!n)throw Error('missing '+id);n.focus({preventScroll:true});n.click()})()`);await settle(p)}
async function traverse(p,n){await p.evaluate(`history.go(${n})`);await settle(p)}
async function read(p){return p.evaluate(`({url:location.pathname+location.search,tab:document.querySelector('[aria-selected=true]')?.dataset.testid?.slice(4),heading:[...document.querySelectorAll('[data-testid=heading],[data-testid$=-title]')].filter(n=>!n.closest('[inert]')).at(-1)?.textContent,entries:navigation.entries().length})`)}
// Every row is an input followed by URL, selected tab, visible heading, entry count.
export const table=JSON.parse(readFileSync(new URL('history-table.json',import.meta.url)));
export function historyTests({test,tab,afterAll}){
 let temp,sites;
 afterAll(()=>{if(temp)rmSync(temp,{recursive:true,force:true})});
 async function publish(){
  temp=mkdtempSync(join(tmpdir(),'exact-history-'));
  const child=Bun.spawn(['cargo','test','-q','-p','exact-web-routes-check','publish_history_fixture','--','--ignored'],{env:{...process.env,CARGO_INCREMENTAL:'0',EXACT_HISTORY_CASES:temp},stdout:'inherit',stderr:'inherit'});
  assert.equal(await child.exited,0);
  return Object.fromEntries(['dev','release','window','window-release','unframed-dev','unframed-release'].map(mode=>[mode,join(temp,mode)]));
 }
 async function run(check,mutate,mode='dev',cache=false){
  const directories=await (sites??=publish());
  const base=publication(directories[mode],documentFor,mutate);
  const posted=[];
  await siteFor((req,res)=>{
   if(req.url==='/__add'){posted.push(req.method);res.end('{"quantity":1}');return;}
   base.handler(req,res);
  },async origin=>{
   const p=await tab({cache});
   try{
    if(mode.startsWith('unframed-'))await p.call('Page.addScriptToEvaluateOnNewDocument',{source:`(()=>{
      const send=fetch;
      self.fetch=(url,options)=>send(url==='https://history.example/add'?'/__add':url,options);
    })()`});
    await p.navigate(origin+'/');
    if(mode==='unframed-release')await fixtureReady(p,'the split route is active','!!navigation.currentEntry.getState()?.router');
    await settle(p);
    await check(p,origin,posted);
   }finally{await p.close()}
  });
 }
 const awaited=JSON.parse(readFileSync(new URL('history-awaited.json',import.meta.url)));
 function acceptance(name,check,mode='dev'){
  test('routed history '+name,async()=>{
   if(awaited.includes(name)){
    await assert.rejects(()=>run(check,undefined,mode),e=>e.code==='ERR_ASSERTION');
    console.info('HISTORY_AWAITED='+name);
   }else await run(check,undefined,mode);
  },120000);
 }
 async function histories(p,origin){
  for(const reload of [false,true])for(const [name,steps]of table){
   await p.call('Emulation.setDeviceMetricsOverride',{width:reload?1280:375,height:800,deviceScaleFactor:1,mobile:false});
   await p.navigate(origin+'/');await settle(p);const base=(await read(p)).entries-1;
   for(const [input,url,tab,heading,entries]of steps){
    typeof input==='number'?await traverse(p,input):await click(p,input);
    if(reload){await p.reload();await settle(p)}
    const f=await read(p);f.entries-=base;if(JSON.stringify(f)!==JSON.stringify({url,tab,heading,entries}))console.info('HISTORY_ERRORS='+JSON.stringify(p.errors()));assert.deepEqual(f,{url,tab,heading,entries},name+' '+input+' reload='+reload);assert.deepEqual(p.errors(),[],'no browser exception');
   }
  }

 }
 acceptance('history',histories);
 const focused=p=>p.evaluate("document.activeElement.dataset.testid||document.activeElement.tagName");
 const dom=(p,code)=>p.evaluate(`(()=>{const node=id=>[...document.querySelectorAll('[data-testid='+id+']')].find(n=>!n.closest('[inert]')); ${code}})()`);
 async function navigate(p,id='push-product'){
  await dom(p,`node('${id}').click()`);await settle(p);
 }
 const cases={
  async 'typed destination excludes a persistent search'(p,origin){
   await dom(p,`const field=document.createElement('input');field.dataset.k='external-search';
    field.onfocus=()=>{document.querySelector('dialog').showModal()};
    navigation.addEventListener('currententrychange',()=>document.body.prepend(field),{once:true});`);
   await navigate(p);
   assert.equal(await focused(p),'product-title','the active route header takes focus');
   assert.equal(await p.evaluate("document.querySelector('dialog').open"),false,'the search suggestion stays closed');
   const live=await dom(p,"return node('product-title').textContent");
   await p.call('Emulation.setScriptExecutionDisabled',{value:true});
   await p.navigate(origin+'/products/a');
   await p.call('Emulation.setScriptExecutionDisabled',{value:false});
   assert.equal(await dom(p,"return node('product-title').textContent"),live,'cold paint shows the same destination');
   assert.equal(await focused(p),'BODY','cold paint leaves focus to the browser');
   await p.reload();await settle(p);
   assert.equal(await dom(p,"return node('product-title').textContent"),live,'cold activation keeps the destination');
   assert.equal(await focused(p),'BODY','cold activation leaves focus to the browser');
  },
  async 'destination autofocus wins'(p){
   await navigate(p,'push-collection');
   assert.equal(await focused(p),'autofocus','the browser focuses the inserted field');
   await p.call('Input.insertText',{text:'typed'});
   assert.equal(await p.evaluate('document.activeElement.value'),'typed');
  },
  async 'browser entry keeps the opener across reload'(p){
   await click(p,'push-product');
   const saved=await p.evaluate('navigation.entries().at(-2).getState().focus');
   assert.ok(saved?.length,'the outgoing browser entry stores the opener');
   await p.reload();await settle(p);
   assert.equal(await focused(p),'BODY','reload leaves focus to the browser');
   await traverse(p,-1);
   assert.equal(await focused(p),'push-product','Back after reload restores the opener');
  },
  async 'selected tab focus yields to Back'(p){
   await click(p,'push-product');
   await dom(p,"node('role-tab-home').focus()");
   await traverse(p,-1);
   assert.equal(await focused(p),'push-product','Back restores the opener instead of the selected tab');
   await click(p,'role-tab-search');
   assert.equal(await focused(p),'role-tab-search','tab activation keeps the tab focused');
  },
  async 'unattended navigation uses browser focus indication'(p){
   for(const type of ['keyDown','keyUp'])await p.call('Input.dispatchKeyEvent',
    {type,key:'Shift',code:'ShiftLeft',windowsVirtualKeyCode:16});
   await dom(p,"setTimeout(()=>node('push-product').click(),0)");
   await settle(p);
   assert.equal(await focused(p),'product-title','the unattended push lands on the title');
   assert.deepEqual(await p.evaluate('focusOptions'),[{preventScroll:true}],'the browser alone selects the focus ring');
  },
  async 'popped pane releases its DOM'(p){
   await navigate(p,'push-framed');
   assert.equal(await p.evaluate("location.pathname"),'/framed/a','the pane is published');
   await dom(p,"window.popped=new WeakRef(node('framed-pane'))");
   await traverse(p,-1);
   assert.equal(await dom(p,"return !!node('framed-pane')"),false,'the popped pane leaves the document');
   await p.call('HeapProfiler.collectGarbage');
   assert.equal(await p.evaluate('popped.deref()===undefined'),true,'the retired pane can be collected');
  },
  async 'a delivered action selects an existing tab without landing'(p,origin,posted){
   await navigate(p);
   const entry=await p.evaluate('navigation.currentEntry.key');
   const point=await dom(p,"const b=node('add').getBoundingClientRect();return {x:b.x+b.width/2,y:b.y+b.height/2}");
   for(const type of ['mousePressed','mouseReleased'])await p.call('Input.dispatchMouseEvent',{type,...point,button:'left',clickCount:1});
   await fixtureReady(p,'selected tab after delivery',"location.pathname==='/other'");await settle(p);
   assert.deepEqual(posted,['POST'],'one browser request reaches the server');
   assert.equal(await dom(p,"return node('quantity').textContent"),'Quantity 1','the response updates the destination');
   assert.equal(await p.evaluate('navigation.entries().at(-2).key'),entry,'tab selection retains the outgoing entry');
   assert.equal(await focused(p),'BODY','the delivered tab selection leaves focus with the browser');
  },
  async 'a surviving editor owns focus'(p){
   await dom(p,"node('editor').focus()");
   await p.call('Input.insertText',{text:'draft'});
   await dom(p,"node('editor').setSelectionRange(1,4)");
   await navigate(p);
   assert.deepEqual(await p.evaluate('[location.pathname,document.activeElement.dataset.testid,document.activeElement.value,document.activeElement.selectionStart,document.activeElement.selectionEnd]'),
    ['/products/a','editor','draft',1,4],'a surviving editor keeps focus and selection');
  },
  async 'destination effect and user focus win'(p){
   await dom(p,`navigation.addEventListener('currententrychange',()=>queueMicrotask(()=>node('editor').focus()),{once:true});`);
   await navigate(p);
   assert.equal(await focused(p),'editor','focus set after commit stays with the editor');
  },
  async 'open dialog and popover hold focus'(p){
   for(const [selector,open,close,field] of [
    ['dialog','showModal','close','dialog-field'],['[popover]','showPopover','hidePopover','menu-field']
   ]){
    await dom(p,`const overlay=document.querySelector('${selector}');overlay.${open}();overlay.querySelector('button').focus()`);
    await navigate(p,open==='showModal'?'push-product':'replace');
    assert.equal(await focused(p),field,'the open overlay owns focus');
    await dom(p,`document.querySelector('${selector}').${close}();document.activeElement.blur()`);
   }
   await dom(p,`document.querySelector('[popover]').showPopover();document.activeElement.blur();
    navigation.addEventListener('currententrychange',()=>{
     const closed=document.createElement('div');closed.setAttribute('role','menu');closed.hidden=true;
     document.body.prepend(closed);
     queueMicrotask(()=>{
      const menu=document.querySelector('[popover]');
      if(!menu.matches(':popover-open'))menu.showPopover();
      document.activeElement.blur();
     });
    },{once:true});`);
   await navigate(p,'push-product');
   assert.equal(await p.evaluate("document.querySelector('[popover]').matches(':popover-open')"),true,'the destination has an open popover');
   assert.equal(await focused(p),'BODY','a displayed popover can own the interaction without a focused control');
  },
  async 'new navigation supersedes a queued landing'(p){
   await dom(p,"node('push-product').click();node('replace').click()");
   await settle(p);
   assert.deepEqual(await p.evaluate('[location.pathname,document.activeElement.dataset.testid,focusTargets]'),
    ['/products/b','replacement-title',['replacement-title']],'only the winning visit lands');
  },
  async 'query and fragment keep the current focus'(p){
   await navigate(p);
   await p.evaluate('document.activeElement.blur()');
   await navigate(p,'query');
   assert.deepEqual(await p.evaluate('[location.search,document.activeElement.tagName]'),['?q=next','BODY'],'same-visit query does no landing');
   await dom(p,"node('editor').focus()");
   await p.evaluate("location.hash='tail'");await settle(p);
   assert.equal(await focused(p),'editor','same-visit fragment keeps focus');
  },
  async 'refusal and abort preserve the restored target'(p){
   await click(p,'push-product');
   const remember=()=>dom(p,"node('push-collection').focus()");
   const testRestore=async(label,blur=true)=>{
    if(blur)await p.evaluate('document.activeElement.blur()');
    await traverse(p,-1);assert.equal(await focused(p),'push-product',label+' preserves the Back opener');
    await traverse(p,1);assert.equal(await focused(p),'push-collection',label+' preserves Forward focus');
   };
   await remember();
   await testRestore('baseline',false);
   await navigate(p,'refuse');
   assert.equal(await p.evaluate('location.pathname'),'/products/a','the draft refuses');
   assert.equal(await focused(p),'push-collection','the draft leaves current focus alone');
   await p.evaluate('window.seenFocusRefusal=true');
   await testRestore('refusal');
   assert.equal(await p.evaluate(`(async()=>{
    navigation.addEventListener('navigate',event=>event.preventDefault(),{once:true});
    return (await Promise.allSettled(Object.values(navigation.back())))[1].reason?.name;
   })()`),'AbortError','the browser aborts traversal');
   assert.equal(await focused(p),'push-collection','the abort leaves current focus alone');
   await testRestore('abort');
  }
 };
 const counted=async(p,origin,check,posted)=>{
  await p.evaluate(`window.focusOptions=[];window.focusTargets=[];const native=HTMLElement.prototype.focus;
   HTMLElement.prototype.focus=function(options){
    focusTargets.push(this.dataset.testid??this.dataset.k??this.tagName);
    if(this.dataset.testid?.endsWith('-title'))focusOptions.push(options);
    return native.call(this,options);
   };`);
  await check(p,origin,posted);
  assert.deepEqual(p.errors(),[]);
 };
 const selection=(name,mode)=>/^(typed destination|popped pane|a delivered action)/.test(name)?'unframed-'+mode:mode;
 for(const mode of ['dev','release'])for(const [name,check] of Object.entries(cases))
  acceptance(name+' '+mode,(p,origin,posted)=>counted(p,origin,check,posted),selection(name,mode));
 const eligibility="active?.isConnected&&!active.matches('body,[inert],[inert] *')";
 const focusCall='node.focus({preventScroll:true});';
 const visitCheck='routeTop()!==visit||historyEntry()!==entry||';
 const seeds=[
  ['typed destination excludes a persistent search','active route header',
   s=>once(s,/const pane=((?:\$c\.)?r)\.querySelector\(`/,'const pane=$1.firstElementChild||$1.querySelector(`')],
  ['destination autofocus wins','browser focuses the inserted field',
   s=>once(s,'function routeArrive(visit){','function routeArrive(visit){const requestAnimationFrame=task=>queueMicrotask(task);')],
  ['browser entry keeps the opener across reload','outgoing browser entry stores the opener',
   s=>once(s,'let fields=focus.length?','let fields=false?')],
  ['selected tab focus yields to Back','Back restores the opener instead of the selected tab',
   s=>once(once(s,'document.activeElement?.blur();',"if(!document.activeElement?.matches('[role=tab]'))document.activeElement?.blur();"),
    'let node=routeNode(record.focus',"if(document.activeElement?.matches('[role=tab]'))return;let node=routeNode(record.focus")],
  ['unattended navigation uses browser focus indication','browser alone selects the focus ring',
   s=>once(s,focusCall,'node.focus({preventScroll:true,focusVisible:true});')],
  ['popped pane releases its DOM','retired pane can be collected',
   s=>once(s,'const heading=pane?.querySelector','document.body.heldPane=pane;const heading=pane?.querySelector')],
  ['a delivered action selects an existing tab without landing','delivered tab selection leaves focus with the browser',
   s=>once(s,'!tabChanged&&traversing!==true&&now.length>=old.length&&',
    'traversing!==true&&(tabChanged||now.length>=old.length)&&')],
  ['a surviving editor owns focus','surviving editor keeps focus and selection',
   s=>once(s,eligibility,'false')],
  ['destination effect and user focus win','focus set after commit stays with the editor',
   s=>once(s,eligibility,'false')],
  ['open dialog and popover hold focus','displayed popover can own the interaction',
   s=>once(s,"||Array.from(r.querySelectorAll('dialog[open],:popover-open,[role=menu]:not([popover])')).some(routeVisible)","")],
  ['new navigation supersedes a queued landing','only the winning visit lands',
   s=>once(once(s,visitCheck,''),eligibility,'false')],
  ['query and fragment keep the current focus','same-visit query does no landing',
   s=>once(s,"(prev[0]!==top[0]||prev[2].split('?')[0]!==url.split('?')[0])",'true')],
  ['refusal and abort preserve the restored target','refusal preserves Forward focus',
   s=>once(s,'let node=routeNode(record.focus',`
    if(window.seenFocusRefusal&&location.pathname==='/products/a')
      record.focus=['missing'];let node=routeNode(record.focus`)]
 ];
 for(const mode of ['dev','release'])test('routed history landing seeds '+mode,async()=>{
  for(const [name,message,mutate] of seeds){
   await assert.rejects(()=>run((p,origin,posted)=>counted(p,origin,cases[name],posted),mutate,selection(name,mode)),
    e=>e.code==='ERR_ASSERTION'&&e.message.includes(message),'seed refuses '+name);
   console.info('HISTORY_LANDING_SEED_REFUSED='+name);
  }
 },120000);
 const rowLoop='for(const row of rows){let node=old.get(row.key);';
 const arrivalFrame=/(function routeArrive\(visit\)\{[^]*?requestAnimationFrame\(\(\)=>\{)/;
 const rowProbe=(source,seed=false)=>once(once(source,arrivalFrame,
  '$1r.focusWork.frames++;'),rowLoop,rowLoop+`
  if(row.attrs['data-testid']?.startsWith('ordinary-')){
   r.focusWork.rows++;
   if(!Object.hasOwn(row.attrs,'data-route-frame'))Object.defineProperty(row.attrs,'data-route-frame',{
    configurable:true,get(){r.focusWork.focusRows++;}
   });
   ${seed?"void row.attrs['data-route-frame'];":""}
  }`);
 async function ordinaryWork(p,n){
  await p.evaluate('document.body.focusWork={rows:0,focusRows:0,frames:0}');
  await click(p,'load-'+n);
  assert.equal(await p.evaluate("document.querySelectorAll('[data-testid^=ordinary-]').length"),n);
  await p.evaluate('document.body.focusWork={rows:0,focusRows:0,frames:0}');
  const start=performance.now();
  await click(p,'update-list');
  const work=await p.evaluate('document.body.focusWork');
  assert.equal(await dom(p,"return node('focus-marker').textContent"),'/*arrival.pane*/','authored hook text remains data');
  console.info('HISTORY_FOCUS_WORK='+JSON.stringify({n,ms:performance.now()-start,...work}));
  assert.equal(await p.evaluate("document.querySelector('[data-testid=ordinary-0]').textContent"),'0:true','the keyed update writes the changed rows');
  assert.equal(work.rows,n,'the probe visits each ordinary row');
  assert.deepEqual([work.focusRows,work.frames],[0,0],'ordinary keyed updates do no focus work');
  await p.evaluate('document.activeElement.blur()');
  await navigate(p);
  assert.equal(await focused(p),'product-title','navigation still performs a landing');
  assert.equal(await p.evaluate('document.body.focusWork.frames'),1,'one accepted visit runs one landing frame');
  const tabStart=performance.now();
  await navigate(p,'tab-cart');
  const frames=await p.evaluate('document.body.focusWork.frames');
  console.info('HISTORY_TAB_FOCUS_WORK='+JSON.stringify({n,ms:performance.now()-tabStart,frames:frames-1}));
  assert.equal(frames,1,'selecting a retained tab schedules zero landing frames');
 }
 test('routed history ordinary keyed rows do no focus work',async()=>{
  for(const mode of ['dev','window'])for(const n of [8,64])await run(p=>ordinaryWork(p,n),rowProbe,mode);
  await assert.rejects(()=>run(p=>ordinaryWork(p,64),s=>rowProbe(s,true)),
   e=>e.code==='ERR_ASSERTION'&&e.message.includes('ordinary keyed updates do no focus work'));
  console.info('HISTORY_SEED_REFUSED=ordinary row focus work');
 },120000);
 test('routed history restores a real back-forward cache entry',async()=>{
  await run(async(p,origin)=>{
   await click(p,'tab-search');
   await p.evaluate(`self.historyDocument=crypto.randomUUID();self.restored=false;const native=window.scrollTo.bind(window);
    native({top:420,behavior:'instant'});window.cacheWindowWrites=0;window.scrollTo=(...args)=>{cacheWindowWrites++;native(...args)};
    addEventListener('pageshow',e=>{if(e.persisted)self.restored={taskWrites:cacheWindowWrites,offset:scrollY}});`);
   const token=await p.evaluate('historyDocument');
   await p.navigate(origin+'/__outside');
   await traverse(p,-1);
   assert.equal(await p.evaluate('self.historyDocument'),token,'back-forward cache retains document');
   assert.deepEqual(await p.evaluate('self.restored'),{taskWrites:0,offset:420},'real persisted pageshow keeps the live window in its task');
   assert.deepEqual(await read(p),{url:'/search',tab:'search',heading:'search',entries:3});
  },undefined,'dev',true);
 },120000);

 test('routed history rejects a mismatched selected tab',async()=>{
  await assert.rejects(()=>run(histories,s=>once(s,'if(tab)out.tab=tab[0];','if(tab)out.tab=out.tabs[0][0];')),e=>e.code==='ERR_ASSERTION'&&e.actual?.tab!==e.expected?.tab);
  console.info('HISTORY_SEED_REFUSED=selected tab');
 },120000);
 async function focus(p){
  await click(p,'tab-search');await click(p,'push-product');await p.evaluate(`const id='push-collection';(${active}).focus({preventScroll:true})`);await traverse(p,-1);
  assert.equal(await p.evaluate('document.activeElement.dataset.testid'),'push-product','restore opener by node key');
  await traverse(p,1);assert.equal(await p.evaluate('document.activeElement.dataset.testid'),'push-collection','Forward restores a surviving logical key in a recreated visit');await click(p,'remove');await traverse(p,-1);
  assert.deepEqual(await p.evaluate('({id:document.activeElement.dataset.testid,text:document.activeElement.textContent})'),{id:'heading',text:'search'},'missing opener falls back to route heading');
 }
 acceptance('focus',focus);
 async function globalFocus(p){
  await click(p,'push-product');
  const id=await p.evaluate(`(()=>{
    document.querySelector('[data-testid=global-3]').focus({preventScroll:true});
    const state=navigation.currentEntry.getState();
    state.router.stack[0]=null;
    navigation.updateCurrentEntry({state});
    return state.router.stack.at(-1)[0];
  })()`);
  await traverse(p,-1);await traverse(p,1);
  assert.notEqual(await p.evaluate('navigation.currentEntry.getState().router.stack.at(-1)[0]'),id,'unreadable ancestors use a new visit');
  assert.equal(await p.evaluate('document.activeElement.dataset.testid'),'global-3','a global row key is independent of a recreated route visit');
 }
 acceptance('global-focus',globalFocus);
 acceptance('global-focus release',globalFocus,'release');
 test('routed history rejects lost cold keys and a dormant restored entry',async()=>{
  const opener=cases['browser entry keeps the opener across reload'];
  for(const fault of [
   "if(row.key.includes('['))node.dataset.k=row.key;",
   "if(!aw&&(nv?nv.currentEntry?.getState()?.router:history.state?.router))wake();",
  ]){
   await assert.rejects(()=>run(opener,s=>once(s,fault,''),'release'),
    e=>e.code==='ERR_ASSERTION'&&e.message.startsWith('Back after reload restores the opener'));
  }
  async function frame(p){
   await click(p,'push-product');
   const owner=await p.evaluate('navigation.entries().at(-2).getState().focusFrame');
   assert.ok(Number.isInteger(owner),'the adopted opener carries its visit frame');
  }
  await run(frame,undefined,'release');
  await assert.rejects(()=>run(frame,s=>once(s,
   "if(row.attrs?.['data-route-frame']!==undefined)node.setAttribute('data-route-frame',row.attrs['data-route-frame']);",''),'release'),
   e=>e.code==='ERR_ASSERTION'&&e.message.startsWith('the adopted opener carries its visit frame'));
 },120000);
 test('routed history focus refuses missing restoration and hidden targets',async()=>{
  await assert.rejects(()=>run(focus,s=>once(s,'node?.focus({preventScroll:true});','void node;')),
   e=>e.code==='ERR_ASSERTION'&&e.message.includes('restore opener by node key'));
  for(const attribute of ['hidden','inert','aria-hidden'])await run(async p=>{
   await click(p,'tab-search');await click(p,'push-product');
   await p.evaluate(`(()=>{const n=[...document.querySelectorAll('[data-testid=heading],[data-testid$=-title]')].find(n=>n.textContent==='search').parentElement.querySelector('[data-testid=push-product]');n.setAttribute('${attribute}','true')})()`);
   await traverse(p,-1);assert.equal(await p.evaluate('document.activeElement.dataset.testid'),'heading','hidden opener gets heading');
  });
  await assert.rejects(()=>run(globalFocus,s=>once(once(s,'frame!==null&&visit!==undefined','visit!==undefined'),'p[0]===frame&&','')),
   e=>e.code==='ERR_ASSERTION'&&e.message.startsWith('a global row key is independent'));
  await run(focus,undefined,'release');console.info('HISTORY_SEED_REFUSED=focus restoration');
 },120000);
 async function offsets(p){return p.evaluate(`(()=>{const find=id=>[...document.querySelectorAll('[data-testid='+id+']')].find(n=>!n.closest('[inert]'));return {window:[scrollX,scrollY],own:[find('scroller').scrollLeft,find('scroller').scrollTop],list:find('list-scroller').scrollTop}})()`)}
 async function scroll(p){
  await p.evaluate(`scrollTo(90,420);document.querySelector('[data-testid=scroller]').scrollTop=230;document.querySelector('[data-testid=scroller]').scrollLeft=70;document.querySelector('[data-testid=list-scroller]').scrollTop=160`);
  assert.deepEqual(await offsets(p),{window:[90,420],own:[70,230],list:160},'scroll fixture accepts all offsets');
  await click(p,'push-product');assert.deepEqual(await offsets(p),{window:[0,0],own:[0,0],list:0},'new navigation begins at top');
  await p.evaluate(`const active=id=>[...document.querySelectorAll('[data-testid='+id+']')].find(n=>!n.closest('[inert]'));scrollTo(30,310);active('scroller').scrollTop=410;active('list-scroller').scrollTop=250;`);
  await traverse(p,-1);assert.deepEqual(await offsets(p),{window:[90,420],own:[70,230],list:160},'Back restores independent entry offsets after layout');
  await traverse(p,1);assert.deepEqual(await offsets(p),{window:[30,310],own:[0,410],list:250},'Forward restores a recreated visit by entry keys');
  await p.reload();await settle(p);assert.deepEqual(await offsets(p),{window:[30,310],own:[0,410],list:250},'reload restores entry offsets');
 }
 acceptance('scroll',scroll);
 async function retainedList(p){
  const list=p=>p.evaluate("[...document.querySelectorAll('[data-testid=list-scroller]')].find(n=>!n.closest('[inert]')).scrollTop");
  await p.evaluate(`window.retainedList=document.querySelector('[data-testid=list-scroller]');retainedList.scrollTop=550;
    window.listWrites=0;const d=Object.getOwnPropertyDescriptor(Element.prototype,'scrollTop');
    Object.defineProperty(retainedList,'scrollTop',{get(){return d.get.call(this)},set(y){listWrites++;d.set.call(this,y)}});`);
  await click(p,'tab-search');
  assert.deepEqual(await p.evaluate('[retainedList.isConnected,retainedList.scrollTop]'),[true,550],'the list stays mounted while covered');
  await click(p,'tab-home');
  assert.deepEqual([await list(p),await p.evaluate('listWrites')],[550,0],'selecting a mounted visit keeps its list at its offset with zero writes');
  await traverse(p,-1);
  assert.equal((await read(p)).tab,'search','Back selects the second tab');
  await traverse(p,1);
  assert.deepEqual([(await read(p)).tab,await list(p)],['home',550],'Forward restores the first tab entry and list');
 }
 acceptance('mounted-list-dev',retainedList);
 acceptance('mounted-list-release',retainedList,'release');
 async function retainedSupersession(p){
  await p.evaluate("document.querySelector('[data-testid=scroller]').scrollTop=230");
  await click(p,'tab-search');
  await p.evaluate(`window.searchList=document.querySelector('[data-testid=list-scroller]:not([inert] *)');searchList.scrollTop=550;`);
  await click(p,'shrink');
  await traverse(p,-1);
  assert.equal((await offsets(p)).own[1],0,'Back begins an element restore against short content');
  await p.evaluate(`window.searchWrites=0;const d=Object.getOwnPropertyDescriptor(Element.prototype,'scrollTop');
    Object.defineProperty(searchList,'scrollTop',{get(){return d.get.call(this)},set(y){searchWrites++;d.set.call(this,y)}});`);
  await click(p,'tab-search');
  await click(p,'expand');
  assert.deepEqual([(await read(p)).tab, (await offsets(p)).list, await p.evaluate('searchWrites')],
    ['search',550,0],'late content does not restart the previous entry restore after a retained selection');
 }
 acceptance('mounted-supersession-dev',retainedSupersession);
 acceptance('mounted-supersession-release',retainedSupersession,'release');
 async function windowScroll(p){
  await p.evaluate('scrollTo(90,420)');await click(p,'push-product');assert.deepEqual(await p.evaluate('[scrollX,scrollY]'),[0,0],'a new navigation starts the document at the top');
  await p.evaluate('scrollTo(40,310)');await traverse(p,-1);assert.deepEqual(await p.evaluate('[scrollX,scrollY]'),[90,420],'native window Back keeps its entry offset');await traverse(p,1);assert.deepEqual(await p.evaluate('[scrollX,scrollY]'),[40,310],'native window Forward keeps its entry offset');await p.reload();await settle(p);assert.deepEqual(await p.evaluate('[scrollX,scrollY]'),[40,310],'native window reload keeps its entry offset');
 }
 acceptance('window-scroll',windowScroll,'window');
 test('routed history refuses a missing document navigation reset',async()=>{
  await assert.rejects(()=>run(windowScroll,s=>once(s,"if(published&&changed&&!traversing&&!target)scrollTo({left:0,top:0,behavior:'instant'});",''),'window'),e=>e.code==='ERR_ASSERTION');
 },120000);
 async function lateScroll(p){
  await p.evaluate(`document.querySelector('[data-testid=scroller]').scrollTop=230`);await click(p,'push-product');await click(p,'shrink');await traverse(p,-1);
  assert.equal((await offsets(p)).own[1],0,'short pending content cannot reach saved offset');
  await click(p,'expand');await settle(p);assert.equal((await offsets(p)).own[1],230,'restore once later content has its extent');
 }
 acceptance('late-scroll',lateScroll);
 acceptance('late-scroll-release',lateScroll,'release');
 test('routed history scroll restoration rejects lost offsets and late stale restores',async()=>{
  await assert.rejects(()=>run(lateScroll,s=>once(s,'function routeScrollRestore(restore,task){','function routeScrollRestore(restore,task){return;')),
   e=>e.code==='ERR_ASSERTION'&&e.message.split('\n',1)[0]==='restore once later content has its extent');
  await run(scroll,undefined,'release');
  async function supersedingTab(p){
   await dom(p,"scrollTo(0,420);node('scroller').scrollTop=340;self.backEntry=navigation.currentEntry.key");
   await click(p,'push-product');
   assert.equal(await p.evaluate('navigation.entries().find(e=>e.key===backEntry).getState().scroll.nodes[0][2]'),340,
     'the traversed entry has a nonzero pane position');
   await p.evaluate(`const native=window.scrollTo;window.resetWrites=[];window.scrollTo=options=>{resetWrites.push([options.left,options.top]);native.call(window,options);};
     const after=e=>{if(e.navigationType==='traverse'){navigation.removeEventListener('currententrychange',after);document.querySelector('[data-testid=tab-cart]').click()}};
     navigation.addEventListener('currententrychange',after);history.back();`);
   await settle(p);
   const {url,tab,heading}=await read(p);
   assert.deepEqual([url,tab,heading],['/cart','cart','cart'],'Cart is shown after it supersedes the traversal');
   assert.equal(await p.evaluate('scrollY'),0,'the superseding tab settles at the top');
   assert.deepEqual(await p.evaluate('[location.pathname,resetWrites]'),['/cart',[[0,0],[0,0]]],
     'the tab writes in the task and corrects Chromium’s later restoration in the frame');
   assert.equal((await offsets(p)).own[1],0,'Cart’s visible pane settles at its own origin');
  }
  for(const mode of ['dev','release']){
   await run(supersedingTab,undefined,mode);
   await assert.rejects(()=>run(supersedingTab,s=>once(s,"if(!traversing&&place)routeScrollRestore(!published&&!foreign)","if(!traversing&&place&&!published)routeScrollRestore(!foreign)"),mode),
    e=>e.code==='ERR_ASSERTION'&&e.message.split('\n',1)[0]==='the superseding tab settles at the top');
  }
  console.info('HISTORY_SEED_REFUSED=scroll restoration and superseding tab');
 },120000);
 // R is retained rows on another tab. One traversal has one turn, at most 64 binding
 // visits, 64 DOM writes and 256 active-tree visits, independent of R (0 or 1,024).
 const failures=r=>r.turns!==1||r.bindings>64||r.writes>64||r.visits>256;
 async function traversalWork(p,n,scan=false){
  if(n){await click(p,'load');await click(p,'tab-cart')}
  await click(p,'tab-search');await click(p,'push-product');
  assert.equal(await p.evaluate(`document.querySelectorAll('[data-testid=retained]').length`),n,'retained rows are mounted');
  await p.evaluate(`(() => {
    const body = document.body;
    const query = Element.prototype.querySelectorAll;
    Element.prototype.querySelectorAll = function (selector) {
      const nodes = query.call(this, selector);
      if (new Error().stack.includes('routeScrollers')) {
        body.historyVisits += 1 + nodes.length;
        if (${scan}) {
          for (const row of query.call(body, '[data-testid=retained]')) {
            row.getAttribute('data-k');
            body.historyVisits++;
          }
        }
      }
      return nodes;
    };
    const inert = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'inert');
    Object.defineProperty(HTMLElement.prototype, 'inert', {...inert, get() {
      if (new Error().stack.includes('routeHeading')) body.historyVisits++;
      return inert.get.call(this);
    }});
  })()`);
  assert.equal(await p.evaluate(`document.body.historyVisits=0;document.querySelector('[data-testid=expand]').click();document.body.historyVisits`),0,'an unrelated action never captures route scrollers');
  await p.evaluate(`(()=>{globalThis.historyDOM=0;new MutationObserver(rows=>historyDOM+=rows.length).observe(document.body,{subtree:true,attributes:true,childList:true,characterData:true});for(const key of ['scrollTop','scrollLeft']){const d=Object.getOwnPropertyDescriptor(Element.prototype,key);Object.defineProperty(Element.prototype,key,{...d,set(v){historyDOM++;d.set.call(this,v)}})}const elementScroll=Element.prototype.scrollTo;Element.prototype.scrollTo=function(...args){historyDOM++;elementScroll.apply(this,args)};const scroll=scrollTo;globalThis.scrollTo=(...args)=>{historyDOM++;scroll(...args)};})()`);
  const start=performance.now();
  await p.evaluate(`document.body.turnWork.turns=0;document.body.turnWork.bindings=0;document.body.historyVisits=0;historyDOM=0;history.back()`);await settle(p);
  return {...await p.evaluate(`({turns:document.body.turnWork.turns,bindings:document.body.turnWork.bindings,writes:historyDOM,visits:document.body.historyVisits})`),rows:n,ms:performance.now()-start};
 }
 test('routed history traversal work is independent of rows on other tabs',async()=>{
  const results=[];for(const n of [0,1024])await run(async p=>results.push(await traversalWork(p,n)));
  console.info('HISTORY_WORK='+JSON.stringify(results));assert.deepEqual(results.filter(failures),[]);
  const excess=[];for(const n of [0,1024])await run(async p=>excess.push(await traversalWork(p,n,true)));
  assert.equal(excess.filter(failures).length,1,'the same law refuses visiting retained rows');
  const repeated=[];await run(async p=>repeated.push(await traversalWork(p,0)),s=>once(s,
   "traversing=true;try{turn(()=>{","traversing=true;try{turn(()=>{});turn(()=>{"));
  assert.equal(repeated.filter(failures).length,1,'the same law refuses a second turn');
  await assert.rejects(()=>run(async p=>traversalWork(p,1024),s=>once(s,'function turn(body){','function turn(body){routeCapture();')),e=>e.code==='ERR_ASSERTION','capturing on an unrelated action is refused');
  console.info('HISTORY_WORK_SEEDS='+JSON.stringify({excess,repeated}));
 },120000);

}
