import {beforeAll,afterAll,describe,test,expect} from 'bun:test';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady} from './support/browser.mjs';
describe('turn correctness',()=>{
let browser,server,temp,html;
const published=process.env.EXACT_TURN_CASES;
function once(s,a,b){if(s.split(a).length!==2)throw Error('seed needs one anchor: '+a);return s.replace(a,b)}
beforeAll(async()=>{
 temp=published??mkdtempSync(resolve(tmpdir(),'exact-turn-cases-'));
 if(!published){
  const child=Bun.spawn(['cargo','test','-q','-p','exact-static-web','--test','turn-correctness'],{env:{...process.env,CARGO_INCREMENTAL:'0',EXACT_TURN_CASES:temp},stdout:'inherit',stderr:'inherit'});
  expect(await child.exited).toBe(0);
 }
 server=Bun.serve({hostname:'127.0.0.1',port:0,fetch:()=>new Response(html,{headers:{'content-type':'text/html'}})});
 browser=await cdpBrowser();
},120000);
afterAll(async()=>{await browser?.close();server?.stop(true);if(temp&&!published)rmSync(temp,{recursive:true,force:true})});
async function page(name,check,mutate=s=>s,ready=`!!document.body?.sessionHost`){
 html=mutate(readFileSync(resolve(temp,name+'.html'),'utf8'));
 const {targetId,sessionId}=await browser.page(),send=(m,p={})=>browser.cdp.send(m,p,sessionId);
 const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 try{await send('Page.enable');await send('Page.addScriptToEvaluateOnNewDocument',{source:"globalThis.pageErrors=[];addEventListener('error',e=>pageErrors.push(e.message));"});await send('Page.navigate',{url:server.url.href});await fixtureReady({evaluate},name,ready);await evaluate(`globalThis.get=id=>document.querySelector('[data-testid="'+id+'"]');globalThis.click=id=>get(id).click();`);return await check(evaluate,send);}finally{await browser.cdp.send('Target.closeTarget',{targetId})}
}

async function controls(evaluate){
 return evaluate(`(()=>{const outcomes=[];for(const id of ['single','multi']){const n=get(id);n.value=' ';n.dispatchEvent(new InputEvent('input',{bubbles:true,data:' '}));outcomes.push([id,n.value,get('accepted').textContent]);n.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));n.value=' x ';n.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true,data:' x '}));outcomes.push([id,n.value,get('accepted').textContent]);n.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:' x '}));outcomes.push([id,n.value,get('accepted').textContent]);n.dispatchEvent(new InputEvent('input',{bubbles:true,data:' x '}));n.value='';n.dispatchEvent(new InputEvent('input',{bubbles:true,data:''}));}return outcomes;})()`);
}
// Composition defers rewrites while the input reader receives the marked text.
const wantedControls=[['single','',''],['single',' x ','x'],['single','x','x'],['multi','',''],['multi',' x ','x'],['multi','x','x']];
test('every controlled event path repairs the accepted value and respects composition',async()=>{
 expect(await page('controls',controls)).toEqual(wantedControls);
});
test('omitting the multiple-listener repair is refused by the control outcome check',async()=>{
 const seen=await page('controls',controls,s=>once(s,'if(r.contains(n))controlRepair(n);',
   "if(r.contains(n)&&n.dataset.testid!=='multi')controlRepair(n);"));
 const seed=structuredClone(wantedControls);
 seed[3]=['multi',' ',''];
 expect(seen).toEqual(seed);
});

function cacheProbe(s){return once(s,'function kept(',`r.cacheCounts=()=>({bindings:bindingCache.size,regions:regionCache.size,derives:typeof deriveCache==='undefined'?0:deriveCache.size});function kept(`)}
async function churn(evaluate,n){
 return evaluate(`(()=>{const start=performance.now();for(let i=0;i<${n};i++){click('next');document.body.routeCheck.move('push','/detail');document.body.routeCheck.move('back','');}const counts=document.body.cacheCounts();return {n:${n},mounted:document.querySelectorAll('[data-testid=row]').length,text:get('row').textContent,ms:performance.now()-start,...counts};})()`);
}
function lifetimeFailures(rows){return rows.filter(r=>r.mounted!==1||r.text!=='Row '+r.n||r.bindings+r.regions+r.derives>16+8*r.mounted)}
test('stateless cache entries are bounded by mounted rows after eightfold distinct lifetimes',async()=>{
 const rows=[];for(const n of [8,64])rows.push(await page('lifetime',e=>churn(e,n),cacheProbe));
 console.info('TURN_LIFETIMES='+JSON.stringify(rows));expect(lifetimeFailures(rows)).toEqual([]);
});

test('unreleased cache entries fail the same mounted-row bound',async()=>{
 const rows=[];for(const n of [8,64])rows.push(await page('lifetime',e=>churn(e,n),s=>cacheProbe(once(s,'cache.delete(key.slice(2));','void 0;'))));
 expect(lifetimeFailures(rows).length).toBe(2);console.info('TURN_SEED_REFUSED=unreleased stateless cache entries');
});

async function enclosed(evaluate,send){
 const read=()=>evaluate(`['first','second'].map(name=>{const n=get('press-'+name);return n?[!!n.closest('[inert]'),getComputedStyle(n).visibility,n.textContent]:null;})`);
 const states=[await read()];
 for(const name of ['second','first']){
  await evaluate(`document.body.routeCheck.move('select','${name}')`);states.push(await read());
  const point=await evaluate(`(()=>{const b=get('press-${name}')?.getBoundingClientRect();return b?{x:b.x+b.width/2,y:b.y+b.height/2}:null;})()`);
  if(point)for(const type of ['mousePressed','mouseReleased'])await send('Input.dispatchMouseEvent',{type,...point,button:'left',clickCount:1});
 }
 return {states,last:await read()};
}
const wantedEnclosed={states:[[[false,'visible','0'],null],[[true,'hidden','0'],[false,'visible','0']],[[false,'visible','1'],[true,'hidden','1']]],last:[[false,'visible','2'],[true,'hidden','1']]};
test('navigation dependencies cross enclosing tab containers in both directions',async()=>{
 expect(await page('enclosed',enclosed)).toEqual(wantedEnclosed);
});

test('omitting the enclosing container navigation input fails the same tab check',async()=>{
 const from="kept('n6',k,[s0,nav,items]";
 expect(await page('enclosed',enclosed,s=>once(s,from,"kept('n6',k,[s0,items]"))).not.toEqual(wantedEnclosed);
});

async function refusal(evaluate){return evaluate(`(()=>{const states=[[get('count').textContent,document.body.exact.verdict]];click('refuse');states.push([get('count').textContent,document.body.exact.verdict]);click('accept');states.push([get('count').textContent,document.body.exact.verdict]);return states;})()`)}
const wantedRefusal=[['0','Accepted'],['0','CommitRefused'],['2','Accepted']];
test('a refused local preparation cannot supply a later accepted version',async()=>{
 expect(await page('refusal',refusal)).toEqual(wantedRefusal);
});
test('keeping speculative entries is refused by the same retry outcome check',async()=>{
 expect(await page('refusal',refusal,s=>once(s,'function putBack(saved){cacheRefuse();',"function putBack(saved){if(typeof cacheUndo!=='undefined')cacheUndo=null;"))).not.toEqual(wantedRefusal);
});

async function covered(evaluate){return evaluate(`(()=>{for(const id of [0,1]){const n=get('draft-'+id);n.value='edited'+id;n.dispatchEvent(new InputEvent('input',{bubbles:true,data:n.value}));}click('other');click('remove');click('restore');click('home');return [0,1].map(id=>get('draft-'+id).value);})()`)}
async function coveredModes(name, mutate=s=>s){
 return [
  await page(name,covered,mutate),
  await page(name+'-release',covered,mutate,`!!document.querySelector('[data-testid=other]')?.onclick`),
 ];
}
const retiredDrafts=[['','edited1'],['','edited1']];
test('covered removal retires only the removed owner before equal reinsertion',async()=>{
 expect(await coveredModes('covered')).toEqual(retiredDrafts);
});
test('ignoring covered membership is refused by the same retirement check',async()=>{
 expect(await coveredModes('covered',s=>once(s,'function scopeCovered(identity,old,version,members,site,key){','function scopeCovered(identity,old,version,members,site,key){return old;'))).toEqual([['edited0','edited1'],['edited0','edited1']]);
});

test('covered conditional removal retires local state without removing its row key',async()=>{
 expect(await coveredModes('covered-arm')).toEqual(retiredDrafts);
});

async function releaseLiteral(evaluate){return evaluate(`(()=>{const n=get('draft');n.value='12';n.dispatchEvent(new InputEvent('input',{bubbles:true,data:'12'}));return [n.value,get('number').textContent,pageErrors];})()`)}
test('authored development marker text cannot instrument a release number helper',async()=>{
 expect(await page('release-literal',releaseLiteral,s=>s,`document.readyState==='complete'`)).toEqual(['12','12',[]]);
});
test('instrumenting a release helper is refused by the same authored-marker page',async()=>{
 const result=await page('release-literal',releaseLiteral,s=>once(s,'$num=s=>{','$num=s=>{$work.parses++;'),`document.readyState==='complete'`);
 expect(result).not.toEqual(['12','12',[]]);expect(result[2].join()).toContain('$work is not defined');
});

async function numericStyle(evaluate){return evaluate(`(()=>{const widths=[getComputedStyle(get('choice')).width];click('next');widths.push(getComputedStyle(get('choice')).width);click('next');widths.push(getComputedStyle(get('choice')).width);return widths;})()`)}
test('numeric derives retain finite style alternatives through publication',async()=>{
 expect(await page('numeric-style',numericStyle,s=>s,`document.readyState==='complete'`)).toEqual(['20px','40px','40px']);
});
test('a wrong numeric style alternative fails the same presented-width check',async()=>{
 expect(await page('numeric-style',numericStyle,s=>once(s,'width:40px;','width:41px;'),`document.readyState==='complete'`)).not.toEqual(['20px','40px','40px']);
});

async function nestedFocus(evaluate,n=8){return evaluate(`(async()=>{click('load-${n}');get('focus').focus();const before=navigation.entries().length;document.body.turnWork.turns=0;document.body.routeCheck.move('push','/detail');await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));return {turns:document.body.turnWork.turns,entries:navigation.entries().length-before,path:location.pathname,saves:get('saves').textContent,focused:document.activeElement.textContent==='detail'&&document.activeElement.tabIndex===-1,errors:pageErrors,retained:document.querySelectorAll('[data-testid=retained]').length};})()`)}
const wantedFocus={turns:2,entries:1,path:'/detail',saves:'1',focused:true,errors:[],retained:8};
test('native blur during history publication stays inside the nested commit depth',async()=>{
 for(const n of [8,64]){const actual=await page('focus',e=>nestedFocus(e,n));console.info('TURN_NESTED_FOCUS='+JSON.stringify(actual));expect(actual).toEqual({...wantedFocus,retained:n});}
});
test('non-reentrant publication is refused by the same native blur check',async()=>{
 const mutate=s=>{
  s=once(once(once(s,',publishing=0',',publishing=false'),'publishing++;try{if(publishing>1)return;','publishing=true;try{'),'published=nav;}finally{publishing--;}','published=nav;}finally{publishing=false;}');
  s=once(s,`if(published&&published.stack.at(-1)!==routeTop()&&(traversing===true||nav.stack.length<published.stack.length&&nav.tab===published.tab||document.activeElement?._row?.event?.[0]==='blur'))routeFocus();`,'');
  const hold = 'if(target||pending&&!traversing&&!changed&&prev===top){';
  return once(s,hold,'if(changed)routeFocus();'+hold);
 };
 const actual=await page('focus',e=>nestedFocus(e,8),mutate);
 expect(actual.entries).toBe(2);
});

async function signedZero(evaluate){return evaluate(`(()=>{if(get('equal').textContent!=='true')throw Error('Contract zero equality changed');const signs=[get('sign').textContent];click('flip');signs.push(get('sign').textContent);click('flip');signs.push(get('sign').textContent);return signs;})()`)}
const wantedZero=['-Infinity|-Infinity|-Infinity','Infinity|Infinity|Infinity','-Infinity|-Infinity|-Infinity'];
test('scalar, list and record derive caches distinguish both signs of zero',async()=>{
 expect(await page('zero',signedZero)).toEqual(wantedZero);
});
async function signedSlot(evaluate){return evaluate(`(()=>{const signs=[get('sign').textContent];click('positive');signs.push(get('sign').textContent);click('negative');signs.push(get('sign').textContent);return signs;})()`)}
test('owned slot versions distinguish both signs of zero',async()=>{
 expect(await page('zero-slot',signedSlot)).toEqual(['-Infinity','Infinity','-Infinity']);
});
test('folding zero signs fails the same derive and slot outcome checks',async()=>{
 const mutate=s=>once(s,'Object.is(a,b)','(a===b)');
 expect(await page('zero',signedZero,mutate)).not.toEqual(wantedZero);
 expect(await page('zero-slot',signedSlot,mutate)).not.toEqual(['-Infinity','Infinity','-Infinity']);
});

test('covered retirement invalidates cached enclosing rows before equal reinsertion',async()=>{
 expect(await coveredModes('covered-nested')).toEqual(retiredDrafts);
});

test('retaining a cached ancestor fails the same covered reinsertion check',async()=>{
 expect(await coveredModes('covered-nested',s=>once(s,"next.entries.delete('b|'+id);",'void 0;'))).toEqual([['edited0','edited1'],['edited0','edited1']]);
});

});
