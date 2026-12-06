/*region.data*/
const regionNode=()=>({l:new Map,p:null,r:-1}),regionRoot=regionNode();let regionMissing;for(let i=0;i<regionRows.length;i++){const [name,pattern,missing]=regionRows[i];if(missing){regionMissing??=name;continue;}let n=regionRoot;for(const s of pattern.split('/'))n=s.startsWith(':')?n.p??=regionNode():n.l.get(s)??n.l.set(s,regionNode()).get(s);if(n.r<0)n.r=i;}
const regionTarget=path=>{const p=path.split('/');let best=-1;const walk=(n,i)=>{if(i===p.length){if(n.r>=0&&(best<0||n.r<best))best=n.r;return;}if(n.p)walk(n.p,i+1);const c=n.l.size&&n.l.get(decodeURIComponent(p[i]));if(c)walk(c,i+1);};try{walk(regionRoot,0);}catch{return regionRows.find(([,pattern,missing])=>!missing&&pattern.split('/').length===p.length&&pattern.split('/').every((s,i)=>s.startsWith(':')||s===decodeURIComponent(p[i])))?.[0]||regionMissing;}return regionRows[best]?.[0]||regionMissing;};
const regionDoor=event=>{
  if(regionState.native||document.readyState=='loading'||!r.isConnected||!event.canIntercept||event.hashChange||event.downloadRequest!==null||!['push','replace'].includes(event.navigationType))return;
  const a=event.sourceElement?.closest('a'),url=new URL(event.destination.url);
  if(url.origin!==location.origin||a&&(a.hasAttribute('target')||a.hasAttribute('download')))return;
  const name=regionTarget(url.pathname);if(!name)return;
  const dp=[];for(let n=document.activeElement;n&&n!==r;n=n.parentElement){if(!n.dataset?.k){dp.length=0;break;}dp.unshift(n.dataset.k);}
  regionState.entry=location.pathname+location.search;
  regionState.depart={key:navigation.currentEntry?.key,state:navigation.currentEntry?.getState(),focus:dp,window:[scrollX,scrollY]};
  event.intercept({focusReset:'manual',async handler(){
    let loaded=false;
    try{
    /*redirect{*/const source=regionTarget(regionState.entry.split('?')[0]);
    const clickPath=regionPaths[name],sourcePath=regionPaths[source];
    const get=/*integrity{*/loadRegion/*}else{*/path=>import(path)/*}integrity*/;
    const clicked=get(clickPath),current=sourcePath===clickPath?clicked:get(sourcePath);
    const continuation=get(/*region.kernel*/);
    /*}else{*/const get=/*integrity{*/loadRegion/*}else{*/path=>import(path)/*}integrity*/;
    /*}redirect*/
    /*redirect{*//*region.redirects*//*}else{*//*}redirect*/
    const [kernel,...initial]=await Promise.all(/*redirect{*/[continuation,clicked,current]/*}else{*/[get(/*region.kernel*/),/*literal{*/get(regionPaths.get(name)),get(regionPaths.get(regionTarget(regionState.entry.split('?')[0])))/*}else{*/get(regionPaths[name]),get(regionPaths[regionTarget(regionState.entry.split('?')[0])])/*}literal*/]/*}redirect*/);
    loaded=true;
    event.signal.throwIfAborted();
    /*redirect{*/const prepare=kernel.default;
    const requests=new Map(),fetchCode=path=>{
      if(!requests.has(path))requests.set(path,get(path));
      return requests.get(path);
    };let activate;
    for(;;){
      const slots=regionState.slots.slice();
      activate=await prepare({r,regionState,destination:url.pathname+url.search,regionInitial:initial,regionFallback/*region.hints*/})(event.signal,fetchCode);
      if(slots.every((value,i)=>Object.is(value,regionState.slots[i])))break;
    }
    navigation.removeEventListener('navigate',regionDoor);
    activate();
    /*}else{*/const activate=kernel.default({r,regionState,destination:url.pathname+url.search,regionInitial:initial,signal:event.signal,regionFallback});
    navigation.removeEventListener('navigate',regionDoor);
    activate();/*}redirect*/
    }catch(error){if(loaded)regionFallback(event,error);if(!event.signal.aborted&&regionState.entry){const entry=regionState.entry,st=regionState.depart?.state??null,dk=regionState.depart?.key,pushed=event.navigationType==='push';navigation.addEventListener('navigateerror',()=>{if(location.pathname+location.search!==entry){regionState.native=true;try{if(pushed&&dk&&navigation.entries().some(e=>e.key===dk))navigation.traverseTo(dk).finished?.catch?.(()=>{});else history.replaceState(st,'',entry);}finally{regionState.native=false;}}},{once:true});}throw error;}
  }});};
if(typeof navigation!=='undefined')navigation.addEventListener('navigate',regionDoor);
