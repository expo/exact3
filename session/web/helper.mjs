import {Cdp,chromium,quitBrowser} from '../../tools/browser/launch.mjs';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {readFileSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
import {randomBytes} from 'node:crypto';

const [dir,holder,initialRevision,initialSite="publication"]=process.argv.slice(2);
const profile='profile-'+process.pid;
let browser,cdp,exited,server,context,page,documentId,closing=false,booted=false,replacement;
let at={applied:0,presented:0},generation=1;
let awaitingEdit,selectedFrame,launchRevision=initialRevision;
let parkedDecisions=new Map(),restoring=Promise.resolve(),recoveryDocument;
const session=randomBytes(6).readUIntBE(0,6),emit=value=>process.stdout.write(JSON.stringify(value)+'\n');
const call=(method,params={})=>cdp.send(method,params,page);
async function evaluate(expression,contextId){
  const result=await call('Runtime.evaluate',{expression,contextId,awaitPromise:true,returnByValue:true});
  if(result.exceptionDetails)throw Error(result.exceptionDetails.text+': '+JSON.stringify(result.exceptionDetails.exception));
  return result.result.value;
}
const surface='document.body.sessionHost';
async function settle(){
  await evaluate('new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))');
  return evaluate(surface+'.frame()');
}
async function fresh(){
  if(context)await cdp.send('Target.disposeBrowserContext',{browserContextId:context});
  ({browserContextId:context}=await cdp.send('Target.createBrowserContext'));
  const {targetId}=await cdp.send('Target.createTarget',{url:'about:blank',browserContextId:context});
  ({sessionId:page}=await cdp.send('Target.attachToTarget',{targetId,flatten:true}));
  await call('Page.enable');
  await call('Runtime.enable');
  await call('Runtime.addBinding',{name:'exactSessionRestore'});
  await call('Page.addScriptToEvaluateOnNewDocument',{source:(process.env.EXACT_SESSION_HOLD_PRESENTATION?'self.exactSessionHeld=true;':'')+"self.exactSessionDocument=crypto.randomUUID();self.exactSessionCold=true;self.fetch=(url,options)=>new Promise((resolve,reject)=>{options.signal.addEventListener('abort',()=>reject(new DOMException('Cancelled','AbortError')));});"});
  booted=false;documentId=undefined;at={applied:0,presented:0};
  awaitingEdit=undefined;selectedFrame=undefined;parkedDecisions=new Map();recoveryDocument=undefined;
}
async function stop(){
  if(closing)return;
  try{
    if(browser)await quitBrowser(browser,cdp,exited,{kill:()=>browser.kill('SIGKILL')});
  }finally{
    try{
      await stopServing(server);
    }finally{
      if(replacement)await stopServing(replacement.server);
    }
  }
  closing=true;
}
class InputRefusal extends Error {
  constructor(verb,id,reason,missing){
    super(verb+' `'+id+'`: '+reason);
    this.missing=missing;
  }
}
function browserInput(host,verb,id,motion){
  const node=host.node(id);
  if(!node)return {missing:true,reason:'use a mounted test id'};
  const style=getComputedStyle(node);
  const scrolls=value=>/^(auto|scroll)$/.test(value);
  const horizontal=!scrolls(style.overflowY)&&scrolls(style.overflowX);
  const eligible=verb==='scroll'?scrolls(horizontal?style.overflowX:style.overflowY):
    verb==='type'?node.matches('input:read-write,textarea:read-write')||node.isContentEditable:
    node.matches('button,input,select,textarea,a[href],summary,[role="button"]')||
      node.onclick||node._eventRun||Object.keys(node._events||{}).some(key=>key.startsWith('click:'));
  if(!eligible)return {reason:'use a control that accepts this input'};
  if(node.closest('[inert],[aria-disabled="true"]')||node.matches(':disabled')||
     !node.checkVisibility({checkOpacity:true,checkVisibilityCSS:true})){
    return {reason:'enable and reveal the control'};
  }
  if(verb==='scroll'){
    const maximum=Math.max(0,horizontal?node.scrollWidth-node.clientWidth:node.scrollHeight-node.clientHeight);
    const old=horizontal?node.scrollLeft:node.scrollTop;
    const offset=Math.max(0,Math.min(maximum,motion==='Start'?0:motion==='End'?maximum:motion.By!==undefined?old+motion.By:motion.Offset));
    if(!Number.isFinite(offset))return {reason:'use a finite scroll offset'};
    node.scrollTo({left:horizontal?offset:node.scrollLeft,top:horizontal?node.scrollTop:offset,behavior:'instant'});
    return {offset:horizontal?node.scrollLeft:node.scrollTop,maximum};
  }
  node.scrollIntoView({block:'center'});
  const box=node.getBoundingClientRect();
  return {x:box.x+box.width/2,y:box.y+box.height/2};
}
async function input(verb,id,motion){
  const result=await evaluate(`(${browserInput})(${surface},${JSON.stringify(verb)},${JSON.stringify(id)},${JSON.stringify(motion)})`);
  if(result.reason)throw new InputRefusal(verb,id,result.reason,Boolean(result.missing));
  return result;
}
async function inputBox(verb,id){
  const box=await input(verb,id);
  for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,...box,button:'left',clickCount:1});
}
async function typeText(text){
  const capture=await call('Runtime.evaluate',{expression:`(()=>{
    let secure;
    const cleanup=()=>{
      document.removeEventListener('beforeinput',capture,true);
      document.removeEventListener('input',capture,true);
    };
    const capture=event=>{
      if(!event.isTrusted)return;
      cleanup();
      const node=event.target;
      secure=node instanceof HTMLInputElement&&node.type==='password';
    };
    document.addEventListener('beforeinput',capture,true);
    document.addEventListener('input',capture,true);
    return ()=>{
      cleanup();
      return secure;
    };
  })()`});
  const objectId=capture.result?.objectId;
  if(!objectId)throw Error('Could not observe the browser input target');
  let secure;
  try{
    if(text)await call('Input.insertText',{text});
    else for(const type of ['rawKeyDown','keyUp'])await call('Input.dispatchKeyEvent',{type,key:'Backspace',code:'Backspace',windowsVirtualKeyCode:8});
  }finally{
    try{
      const read=await call('Runtime.callFunctionOn',{objectId,functionDeclaration:'function(){return this()}',returnByValue:true});
      secure=read.result?.value;
    }finally{
      await call('Runtime.releaseObject',{objectId});
    }
  }
  return secure;
}
async function beginReplacement(name,edit,revision){
  if(replacement||awaitingEdit)throw Error('Settle the previous offer before reopening');
  if(name!=='reopen-a'&&name!=='reopen-b')throw Error('The replacement publication has no slot');
  const next=await serve(join(dir,name));
  replacement={server,context,page,documentId,booted,at,generation,launchRevision,parkedDecisions,recoveryDocument,edit};
  server=next;context=undefined;generation++;launchRevision=revision;
  try{await fresh();}
  catch(error){await decideReplacement(false);throw error;}
}
async function reopenEdit(name,revision,id){
  const url=await evaluate(surface+'.frame().url');
  await beginReplacement(name,true,revision);
  try{
    const opened=await act({open:url});
    if(opened.opened.Err)throw Error('Open the edited publication: '+JSON.stringify(opened.opened.Err));
    awaitingEdit={id,document:documentId};
    return {token_set:'reopen'};
  }catch(error){await decideReplacement(false);throw error;}
}
async function decideReplacement(accept){
  const before=replacement;
  if(accept){
    try{
      resources();
      await cdp.send('Target.disposeBrowserContext',{browserContextId:before.context});
    }catch(error){
      try{await decideReplacement(false);}
      catch(dispose){throw Error(error.message+'; '+dispose.message);}
      finally{resources();}
      throw error;
    }
    replacement=undefined;
    await stopServing(before.server);
  }else{
    const rejected={context,server};
    ({server,context,page,documentId,booted,at,generation,launchRevision,parkedDecisions,recoveryDocument}=before);
    replacement=undefined;
    awaitingEdit=undefined;
    selectedFrame=undefined;
    try{
      if(rejected.context)await cdp.send('Target.disposeBrowserContext',{browserContextId:rejected.context});
    }catch(error){
      throw Error('Dispose candidate context '+rejected.context+': '+error.message);
    }finally{
      await stopServing(rejected.server);
    }
  }
}
async function keepEdit(op,value){
  const {styles,sites,edit_css:css,dial_sites:dialSites}=value.publication;
  if(awaitingEdit)throw Error('Settle the current edit before making an offer');
  const selection=value.held_selection?selectedFrame:null;
  selectedFrame=undefined;
  awaitingEdit={id:value.offer,document:documentId};
  const applied=await evaluate(`(()=>{const host=document.body?.sessionHost;
    if(self.exactSessionDocument!==${JSON.stringify(documentId)}||!host)return false;
    const entry=navigation.currentEntry?.id;
    if(${!!value.held_selection}){
      const selected=${JSON.stringify(selection??null)},at=host.selectionRevision();
      if(!selected||selected.document!==self.exactSessionDocument||selected.entry!==entry
        ||selected.at.applied!==at.applied||selected.at.presented!==at.presented)return false;
    }
    host.setTokens(${JSON.stringify(styles)},${JSON.stringify(sites)},${awaitingEdit.id},${JSON.stringify(css)},${JSON.stringify(dialSites)});
    return {entry};})()`);
  if(!applied){
    awaitingEdit=undefined;
    if(value.held_selection){
      const error=Error('The selected presentation changed');
      error.staleSelection=true;
      throw error;
    }
    throw new InputRefusal(op.replace('_','-'),value.name??value.test_id,
      'The document changed before the edit; reopen the page before editing',false);
  }
  awaitingEdit.entry=applied.entry;
  if(op==='set_token'){return {token_set:'kept'};}
  return {style_set:'kept'};
}
function position(frame){
  const work=frame.requests.map(w=>({capability:{session,generation,owner:0,ticket:w.ticket,kind:'OneShot'},target:w.target,method:w.method,url:w.url,body:[...Buffer.from(w.body)],headers:w.headers,forced:w.forced}));
  return {at:frame.at,url:frame.url,work};
}
async function readPosition(selection){
  if(!booted)return {at,url:'/',work:[]};
  const expected=selection?selectedFrame:awaitingEdit;
  selectedFrame=undefined;
  const frame=await evaluate(`(()=>{
    const host=document.body?.sessionHost, expected=${JSON.stringify(expected??{document:documentId})};
    if(!host||self.exactSessionDocument!==expected.document)return null;
    const frame=host.frame();
    if(expected.entry!==undefined&&navigation.currentEntry?.id!==expected.entry)return null;
    if(expected.at&&(frame.at.applied!==expected.at.applied||frame.at.presented!==expected.at.presented))return null;
    return frame;})()`).catch(error=>{
      if(!documentMoved(error))throw error;
    });
  if(!frame)throw Error(selection?'The selected presentation changed; wait for it to present and try select again':
    'The document changed; reopen it before editing or selecting');
  return position(frame);
}
const documentMoved=error=>/Execution context was destroyed|Cannot find context|Inspected target navigated/.test(error.message);
async function editFrame(record){
  try{
    const frame=await evaluate(`(async()=>{const host=document.body?.sessionHost;
      if(self.exactSessionDocument!==${JSON.stringify(documentId)}||!host)return null;
      const revision=()=>host.selectionRevision?.()??host.frame().at;
      let at=revision();
      if(at.applied!==at.presented){
        await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
        at=revision();
      }
      return {at,url:location.pathname+location.search+location.hash,entry:navigation.currentEntry?.id};})()`);
    if(frame){
      awaitingEdit.entry??=frame.entry;
      awaitingEdit.at=frame.at;
      return frame;
    }
  }catch(error){
    if(!documentMoved(error))throw error;
  }
  const [op,value]=Object.entries(record)[0];
  throw new InputRefusal(op.replace('_','-'),value.name??value.test_id,
    'The document changed after the edit; reopen the session at its last checkpoint',false);
}
function matchesOffer(offer,checkEntry){
  const document=`self.exactSessionDocument===${JSON.stringify(offer.document)}`;
  return checkEntry?`${document}&&navigation.currentEntry?.id===${JSON.stringify(offer.entry)}`:document;
}
async function finishEdit(offer,accepted,contextId){
  try{
    return await evaluate(`${matchesOffer(offer,accepted)}
      ? document.body?.sessionHost?.finishEdit(${offer.id},${accepted}) : null`,contextId);
  }catch(error){if(!documentMoved(error))throw error;}
}
async function finishParked(id,parked,contextId){
  try{
    const result=await finishEdit(parked.offer,parked.accepted,contextId);
    if(result)parkedDecisions.delete(id);
    if(result==='reload')recoveryDocument=parked.offer.document;
  }catch{
    parkedDecisions.delete(id);
    recoveryDocument=parked.offer.document;
  }
}
function restoreEdit(message){
  if(message.sessionId!==page||message.method!=='Runtime.bindingCalled'||message.params.name!=='exactSessionRestore')return;
  const id=Number(message.params.payload),parked=parkedDecisions.get(id);
  if(parked)restoring=restoring.then(()=>finishParked(id,parked,message.params.executionContextId));
}
async function decideEdit(id,accepted){
  const offer=awaitingEdit;
  if(!offer)return accepted?{}:{editAbsent:true};
  if(offer.id!==id)throw Error('The decision does not name the current edit offer');
  awaitingEdit=undefined;
  if(replacement?.edit){
    if(accepted&&!await evaluate(matchesOffer(offer,true)))
      throw Error('The edited publication departed before acceptance');
    await decideReplacement(accepted);
    return accepted?{editAcknowledged:true}:{editAbsent:true};
  }
  parkedDecisions.set(id,{offer,accepted});
  const settled=await finishEdit(offer,accepted).catch(error=>{
    parkedDecisions.delete(id);
    throw error;
  });
  if(settled)parkedDecisions.delete(id);
  if(settled==='settled')return {editAcknowledged:true};
  if(!settled&&!accepted)return {editDeferred:true};
  if(settled==='reload')throw Error('The document could not restore the offered edit');
  throw Error('The document did not apply the edit decision');
}
async function settleTraversal(destination){
  for(let n=0;n<500;n++){
    try{
      if(await evaluate(`location.href===${JSON.stringify(destination)}&&!!document.body?.sessionHost`)){
        await restoring;
        const found=await evaluate('self.exactSessionDocument');
        for(const [id,{offer,accepted}] of parkedDecisions){
          if(offer.document===found)await finishParked(id,{offer,accepted});
        }
        return found;
      }
    }catch(error){if(!documentMoved(error))throw error;}
    await new Promise(resolve=>setTimeout(resolve,10));
  }
  throw Error('The destination has no development session surface; reopen the page');
}
async function selectNode(candidate){
  if(!booted)return {at,result:{Ok:{selection_read:{Err:'not_mounted'}}}};
  selectedFrame=undefined;
  const picked=await evaluate(`(async()=>{
    const host=document.body?.sessionHost;
    if(!host)return null;
    const before=host.selectionRevision();
    if(before.applied!==before.presented)
      await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
    if(document.body?.sessionHost!==host)return null;
    const at=host.selectionRevision();
    if(at.applied!==at.presented)return null;
    const candidate=${JSON.stringify(candidate)};
    const live=self.exactSessionDocument===${JSON.stringify(documentId)};
    const located=live?candidate.site?.here:candidate.site?.launched;
    if(located?.Err)return {at,result:{Ok:{selection_stale:located.Err}}};
    const site=located&&{place:located.Ok,keys:candidate.site.keys};
    const reading=host.selectionNode({target:candidate.target,site});
    if(reading.Ok)reading.Ok.source_revision=live?candidate.source_revision:${JSON.stringify(launchRevision)};
    const frame={document:self.exactSessionDocument,entry:navigation.currentEntry?.id,at};
    return {at,frame,result:{Ok:{selection_read:reading}}};
  })()`);
  if(!picked)throw Error('The selected presentation changed; wait for it to present and try select again');
  selectedFrame=picked.frame;
  return picked;
}
function readSelected(host,{expected,property},revision){
  const at=host.selectionRevision();
  if(at.applied!==expected.presented||at.presented!==expected.presented||revision!==expected.source_revision)
    throw Error('The presentation changed while reading the selection; read it again');
  return host.readSelected(expected,property);
}
async function act(record,receipt){
  const [op,value]=typeof record==='string'?[record,undefined]:Object.entries(record)[0];
  if(op==='close'){await stop();return 'closed';}
  if(op==='relaunch'){generation++;server.resetPublication();await fresh();return 'relaunched';}
  if(op==='open'){
    if(!booted){
      const destination=`http://127.0.0.1:${server.address().port}/`;
      await call('Page.navigate',{url:destination});
      documentId=await settleTraversal(destination);
      booted=true;
    }
    return {opened:await evaluate(`${surface}.open(${JSON.stringify(value)})`)};
  }
  if(!booted){
    if(op==='url')return {url:'/'};
    if(op==='texts')return {texts:[]};
    if(op==='style')return {style:null};
    if(op==='requests')return {requests:[]};
    if(op==='cancelled')return {cancelled:[]};
    if(op==='revisions')return 'revisions';
    throw Error('Open a URL before sending input or a completion');
  }
  if((op==='set_token'||op==='set_style')&&!(Number.isSafeInteger(value.offer)&&value.offer>0))
    throw Error('The session must name the edit offer');
  if(op==='set_token'&&value.publication.reopen)return reopenEdit(value.publication.reopen,value.publication.revision,value.offer);
  if(op==='set_token'||op==='set_style')return keepEdit(op,value);
  const kind=op==='type'?'input':'click',before=(await evaluate(surface+'.frame()')).input?.[kind]?.serial||0;
  let secureType;
  switch(op){
    case 'scroll': {
      const position=await input('scroll',value.test_id,value.motion);
      await settle();
      return {scrolled:{position,through:'platform'}};
    }
    case 'style_trace': return {style_trace:await evaluate(`${surface}.styleTrace(${JSON.stringify(value.test_id)},${JSON.stringify(value.property)})`)};
    case 'style': return {style:await evaluate(`${surface}.style(${JSON.stringify(value.test_id)},${JSON.stringify(value.property)})`)};
    case 'press': await inputBox('press',value);break;
    case 'type': {
      await inputBox('type',value.test_id);
      await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key:'a',code:'KeyA',windowsVirtualKeyCode:65,modifiers:process.platform==='darwin'?4:2,commands:['selectAll']});
      await call('Input.dispatchKeyEvent',{type:'keyUp',key:'a',code:'KeyA',windowsVirtualKeyCode:65});
      secureType=await typeText(value.text);
      break;
    }
    case 'back': {
      const history=await call('Page.getNavigationHistory');
      const previous=history.entries[history.currentIndex-1];
      if(!previous?.url.startsWith(`http://127.0.0.1:${server.address().port}/`))return {input:{verdict:'Accepted',through:{engine:'No previous app entry exists in browser history; no input was dispatched'}}};
      await call('Page.navigateToHistoryEntry',{entryId:previous.id});
      await settleTraversal(previous.url);
      break;
    }
    case 'selected': return evaluate(`(${readSelected})(${surface},${JSON.stringify(value)},
      self.exactSessionDocument===${JSON.stringify(documentId)}?
        ${JSON.stringify(value.source_revision)}:${JSON.stringify(launchRevision)})`);
    case 'inspect': return {inspected:await evaluate(`${surface}.inspect(${JSON.stringify(value)})`)};
    case 'published_site': return evaluate(`({
      published_site:{...${surface}.inspect(${JSON.stringify(value.id)}),
        source_revision:self.exactSessionDocument===${JSON.stringify(documentId)}?
          ${JSON.stringify(value.source_revision)}:${JSON.stringify(launchRevision)}}
    })`);
    case 'state': return {state:await evaluate(`${surface}.state(${JSON.stringify(value)})`)};
    case 'mounted_at': return evaluate(`(()=>{
      const {sites,source_revision,live_revision}=${JSON.stringify(value)};
      const revision=self.exactSessionDocument===${JSON.stringify(documentId)}?
        live_revision:${JSON.stringify(launchRevision)};
      if(revision!==source_revision)throw Error('The publication source changed; reopen the page before lookup');
      return {mounted:${surface}.mounted(sites)};
    })()`);
    case 'mounted': return {mounted:await evaluate(`${surface}.mounted(${JSON.stringify(value)})`)};
    case 'texts': return {texts:await evaluate(value?`${surface}.texts(${JSON.stringify(value)})`:`(()=>{const out=[];function walk(n){if(n.nodeType===Node.TEXT_NODE){if(n.textContent.trim())out.push(n.textContent);}else if(n.nodeType===Node.ELEMENT_NODE&&!['SCRIPT','STYLE','TEMPLATE'].includes(n.tagName)){if(n.inert||n.hidden||getComputedStyle(n).display==='none')return;if('value' in n)out.push(String(n.value));for(const child of n.childNodes)walk(child);}}walk(document.body);return out;})()`)};
    case 'url': return {url:(await evaluate(surface+'.frame()')).url};
    case 'requests': return {requests:position(await evaluate(surface+'.frame()')).work};
    case 'cancelled': return {cancelled:await evaluate(`${surface}.cancelled()`)};
    case 'reply': {
      const c=value.capability,frame=await settle();
      let verdict=c.session!==session?'WrongSession':c.generation!==generation?'StaleGeneration':undefined;
      if(c.owner!==0||c.kind!=='OneShot'||!frame.capabilities.some(k=>k.ticket===c.ticket&&k.kind==='OneShot'))verdict??='UnknownCapability';
      if(verdict)return {replied:verdict};
      const r=value.reply;
      // The interim data layer's HTTP refusal is checked against this host's settled frame.
      const cause=r.Response||r.Failed?undefined:r.Called
        ?"an app call's answer was delivered to HTTP work"
        :r.Durable?"a durable completion was delivered to HTTP work"
        :"a canvas draw's answer was delivered to HTTP work";
      const reply=r.Response?{status:r.Response.status,body:Buffer.from(r.Response.body).toString()}
        :r.Failed??{kind:'Unsupported',message:cause};
      const answered=await evaluate(`${surface}.reply(${c.ticket},${JSON.stringify(reply)})`);
      if(cause&&(answered==='Accepted'||answered==='CommitRefused'||answered?.reply_commit_refused))
        return {reply_refused:{cause}};
      return typeof answered==='string'?{replied:answered}:answered;
    }
    case 'revisions': return 'revisions';
    default: throw Error(`Unknown host record ${op}; use the host record interface`);
  }
  const frame=await evaluate(surface+'.frame()');
  if(op!=='back'&&(!frame.input?.[kind]?.trusted||frame.input[kind].serial<=before))throw Error('Input did not take the platform path; dispatch trusted browser input');
  if(op==='type')receipt.typeCapture={secure:secureType,accepted:frame.verdict==='Accepted'};
  return {input:{verdict:frame.verdict,through:'platform'}};
}
async function serve(initial){
  let site,routes;
  function setPublication(next){
    let rows;
    try{rows=JSON.parse(readFileSync(join(next,'routes.json')));}
    catch(error){if(error.code!=='ENOENT')throw error;rows=[{pattern:'/',document:'index.html'}];}
    routes=Array.isArray(rows)?rows:Object.entries(rows).map(([pattern,document])=>({pattern,document}));
    site=next;
  }
  setPublication(initial);
  const server=createServer((req,res)=>{
    try{
      const path=req.url.split(/[?#]/)[0].split('/').map(decodeURIComponent);
      const row=routes.find(r=>r.url===req.url)??routes.find(r=>r.head_path&&JSON.stringify(r.url.split('/').map(decodeURIComponent))===JSON.stringify(path))??routes.find(r=>!r.url&&!r.notfound&&r.pattern.split('/').length===path.length&&r.pattern.split('/').every((p,i)=>p.startsWith(':')?!!path[i]:p===path[i]))??routes.find(r=>r.notfound);
      res.setHeader('Content-Type','text/html');res.statusCode=row?.status??(row?200:404);
      if(row?.redirect){res.setHeader('Location',row.redirect);res.end();}
      else res.end(readFileSync(join(site,row?.document??'404.html')));
    }catch(error){res.statusCode=500;res.end(String(error));}
  });
  server.setPublication=setPublication;
  server.resetPublication=()=>setPublication(initial);
  server.keepPublication=()=>{initial=site;};
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve);});
  return server;
}
async function stopServing(served){
  if(!served?.listening)return;
  served.closeAllConnections();
  await new Promise(resolve=>served.close(resolve));
}
function resources(){
  const {port}=server.address();
  writeFileSync(join(dir,'resources.json'),JSON.stringify({holder,port,browser:browser.pid,helper:process.pid,context,profile}));
  return port;
}
async function reloadEdit(name,target,baseline,sourceRevision){
  if(!['accepted-a','accepted-b','reopen-a','reopen-b'].includes(name))throw Error('The accepted publication has no recovery slot');
  if(baseline&&typeof sourceRevision!=='string')throw Error('The baseline reload has no source revision');
  if(replacement?.edit)await decideReplacement(false);
  awaitingEdit=undefined;
  const origin=`http://127.0.0.1:${server.address().port}`;
  const current=await evaluate('({url:location.href,document:self.exactSessionDocument})');
  const destination=target===undefined&&current.url.startsWith(origin+'/')?current.url:
    new URL(target??'/',origin).href;
  if(!destination.startsWith(origin+'/'))throw Error('The recovery URL left the accepted publication');
  server.setPublication(join(dir,name));
  if(current.url===destination){
    await call('Page.reload');
  }else await call('Page.navigate',{url:destination});
  for(let n=0;n<500;n++){
    const frame=await evaluate(`(async()=>{
      const host=document.body?.sessionHost, found=self.exactSessionDocument;
      const ready=()=>found&&location.href===${JSON.stringify(destination)}&&
        found!==${JSON.stringify(current.document)}&&self.exactSessionDocument===found&&
        host&&document.body?.sessionHost===host;
      if(!ready())return null;
      await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
      return ready()?{document:found,at:host.frame().at}:null;
    })()`).catch(error=>{
      if(!documentMoved(error))throw error;
    });
    if(frame){
      documentId=frame.document;
      at=frame.at;
      booted=true;
      generation++;
      if(baseline){server.keepPublication();launchRevision=sourceRevision;}
      recoveryDocument=undefined;
      return at;
    }
    await new Promise(resolve=>setTimeout(resolve,10));
  }
  throw Error('The accepted publication did not reload');
}
async function recoverRefusal(lines){
  await restoring;
  if(!recoveryDocument)return;
  if(await evaluate('self.exactSessionDocument')!==recoveryDocument)return;
  emit({recoverEdit:true});
  const {value}=await lines.next();
  const {recover_edit:name,error}=JSON.parse(value);
  try{
    if(error)throw Error(error);
    await reloadEdit(name);
  }catch(failure){
    failure.recoveryPending=true;
    throw failure;
  }
}
try{
  server=await serve(join(dir,initialSite));
  const {executable,unavailable}=chromium();if(unavailable)throw Error(unavailable);
  browser=spawn(executable,['--headless=new','--remote-debugging-pipe',`--user-data-dir=${join(dir,profile)}`,'--no-sandbox','--no-first-run','--disable-background-networking','--disable-renderer-backgrounding','--disable-background-timer-throttling','about:blank'],{stdio:['ignore','ignore','ignore','pipe','pipe']});
  exited=new Promise((resolve,reject)=>{browser.once('exit',resolve);browser.once('error',reject);});
  cdp=new Cdp(browser.stdio[3],browser.stdio[4]);
  cdp.listeners.push(restoreEdit);
  await fresh();
  emit({port:resources()});
  const lines=createInterface({input:process.stdin,crlfDelay:Infinity})[Symbol.asyncIterator]();
  for await(const line of {[Symbol.asyncIterator]:()=>lines}){
    let receipt;
    try{
      const record=JSON.parse(line);
      if(record?.reload_edit){
        const {slot,url,baseline,source_revision}=record.reload_edit;
        const at=await reloadEdit(slot,url,baseline,source_revision);
        emit({editReloaded:at,port:server.address().port});
        continue;
      }
      if(record!=='close')await recoverRefusal(lines);
      if(record?.position===true||record?.position==='selection'){
        try{emit(await readPosition(record.position==='selection'));}catch(error){emit({error:String(error)});}
        continue;
      }
      if(typeof record?.begin_replay==='string'){
        await beginReplacement(record.begin_replay,false,record.source_revision);
        emit({replayReady:true,candidate_port:server.address().port});
        continue;
      }
      if(typeof record?.finish_replay==='boolean'){
        if(replacement?.edit||(!replacement&&record.finish_replay))
          throw Error('There is no checkpoint replay to settle');
        if(replacement)await decideReplacement(record.finish_replay);
        emit({replaySettled:true});
        continue;
      }
      if(record?.edit_decision){
        const {id,accept}=record.edit_decision;
        const decision=await decideEdit(id,accept);
        emit(decision);
        continue;
      }
      if(record.select_node){emit(await selectNode(record.select_node));continue;}
      if(record.type)receipt={};
      const result=await act(record,receipt);
      let offer_url;
      if(result.token_set||result.style_set)({at,url:offer_url}=await editFrame(record));
      else await recoverRefusal(lines);
      if(!result.token_set&&!result.style_set&&booted&&!closing){at=(await evaluate(surface+'.frame()')).at;if(at.applied!==at.presented||record==='back')at=(await settle()).at;}
      if(result.token_set==='reopen'){
        emit({at,result:{Ok:result},offer:awaitingEdit.id,offer_url,candidate_port:server.address().port});
        continue;
      }
      emit({at,result:{Ok:result},offer:awaitingEdit?.id,offer_url,...receipt});
      if(closing)break;
    }catch(error){
      if(error instanceof InputRefusal)emit({inputRefusal:error.message,missingInput:error.missing,at,...receipt});
      else emit({error:String(error),at,recoveryPending:error.recoveryPending||undefined,staleSelection:error.staleSelection||undefined,...receipt});
    }
  }
}catch(error){emit({error:String(error)});process.exitCode=1;}
finally{try{await stop();}finally{process.stdin.destroy();}}
