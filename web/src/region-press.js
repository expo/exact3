/*region.data*/
const targetNode=()=>({l:new Map,p:null,r:-1}),targetRoot=targetNode();for(let i=0;i<rows.length;i++){const parts=rows[i][0];if(!parts)continue;let n=targetRoot;for(const s of parts)n=s===null?n.p??=targetNode():n.l.get(s)??n.l.set(s,targetNode()).get(s);if(n.r<0)n.r=i;}
const targetFind=p=>{let best=-1;const walk=(n,i)=>{if(i===p.length){if(n.r>=0&&(best<0||n.r<best))best=n.r;return;}if(n.p)walk(n.p,i+1);const c=n.l.size&&n.l.get(decodeURIComponent(p[i]));if(c)walk(c,i+1);};try{walk(targetRoot,0);}catch{return rows.find(([parts])=>parts?.length===p.length&&parts.every((s,i)=>s===null||s===decodeURIComponent(p[i])));}return rows[best];};
const target=/*aliases{*/path=>{const p=path.split('/');const m=/*}else{*//*fallback{*/path=>{const p=path.split('/');return /*}else{*/(path,p=path.split('/'))=>/*}fallback*//*}aliases*/targetFind(p)/*fallback{*/||rows.at(-1)/*}else{*//*}fallback*//*aliases{*/;return rows[m?.[1]]||m}/*}else{*//*fallback{*/}/*}else{*//*}fallback*//*}aliases*/;
const held=new Set,read=(path,warmed,s)=>warmed?warmed.catch(()=>(s.throwIfAborted(),/*integrity{*/loadRegion(path)/*}else{*/import(path)/*}integrity*/)):/*integrity{*/loadRegion(path)/*}else{*/import(path)/*}integrity*/;
const door=e=>{
  if(regionState.native||!r.isConnected||!e.canIntercept||e.hashChange||e.downloadRequest!==null||!['push','replace'].includes(e.navigationType))return;
  const a=e.sourceElement?.closest('a'),url=new URL(e.destination.url);
  if(a?.matches('[target],[download]'))return;
  const name=target(url.pathname),need=name&&/*redirect{*/[name[1],rows[/*region.source*/][1],/*region.kernel*/]/*}else{*/[[,/*region.kernel*/],name/*single{*//*}else{*/,rows[/*region.source*/]/*}single*/]/*}redirect*/;
  if(!name||need.some(/*redirect{*/p=>held.has(p)/*}else{*/([,p])=>held.has(p)/*}redirect*/))return;
  const dp=[];for(let n=document.activeElement;n&&n!==r;n=n.parentElement){if(!n.dataset?.k){dp.length=0;break;}dp.unshift(n.dataset.k);}
  regionState.entry=location.pathname+location.search;
  regionState.depart={key:navigation.currentEntry?.key,state:navigation.currentEntry?.getState(),focus:dp,window:[scrollX,scrollY]};
  e.intercept({focusReset:'manual',async handler(){
    let loaded=false;
    try{
    const hold=(path,load)=>(held.add(path),load.finally(()=>held.delete(path)));
    /*redirect{*/const get=path=>hold(path,read(path,rows[path],e.signal)),[clickPath,sourcePath]=need;
    const clicked=get(clickPath),current=sourcePath===clickPath?clicked:get(sourcePath);
    const continuation=get(need[2]);
    /*}else{*/const get=([,path,warmed])=>hold(path,read(path,warmed,e.signal));
    /*}redirect*/
    /*redirect{*//*region.redirects*//*}else{*//*}redirect*/
    const /*single{*/[kernel,text]/*}else{*/[kernel,...initial]/*}single*/=await Promise.all(/*redirect{*/[continuation,clicked,current]/*}else{*/need.map(get)/*}redirect*/);
    /*single{*/const initial=[text,text];/*}else{*//*}single*/
    loaded=true;
    e.signal.throwIfAborted();
    /*redirect{*/const prepare=kernel.default;
    const requests=new Map(),fetchCode=path=>{
      if(!requests.has(path))requests.set(path,get(path));
      return requests.get(path);
    };let activate;
    for(;;){
      const slots=regionState.slots.slice();
      activate=await prepare({r,regionState,destination:url.pathname+url.search,regionInitial:initial,regionFallback/*region.hints*/})(e.signal,fetchCode);
      if(slots.every((value,i)=>Object.is(value,regionState.slots[i])))break;
    }
    press('removeEventListener');rows=[];
    activate();
    /*}else{*/const activate=kernel.default({r,regionState,destination:url.pathname+url.search,regionInitial:initial,signal:e.signal,regionFallback});
    press('removeEventListener');rows.length=0;
    activate();/*}redirect*/
    }catch(error){if(loaded)regionFallback(e,error);if(!e.signal.aborted&&regionState.entry){const entry=regionState.entry,st=regionState.depart?.state??null,dk=regionState.depart?.key,pushed=e.navigationType==='push';navigation.addEventListener('navigateerror',()=>{if(location.pathname+location.search!==entry){regionState.native=true;try{if(pushed&&dk&&navigation.entries().some(x=>x.key===dk))navigation.traverseTo(dk).finished?.catch?.(()=>{});else history.replaceState(st,'',entry);}finally{regionState.native=false;}}},{once:true});}throw error;}
  }});};
const warm=e=>{if(!e.isTrusted||e.key!='Enter'&&e.button!=0||navigator.connection?.saveData)return;try{const a=e.target.closest('a');if(a?.origin!==location.origin||a.closest('[hidden]')||!a.checkVisibility())return;const name=target(a.pathname);/*redirect{*/const path=name?.[1];if(!path)return;const w=rows[path]=read(path);w.catch(()=>rows[path]=0)/*}else{*/if(!name)return;const w=name[2]=read(name[1]);w.catch(()=>name[2]=0)/*}redirect*/}catch{}};
const press=m=>{if(typeof navigation!=='undefined')navigation[m]('navigate',door);r[m]('keydown',warm);r[m]('pointerdown',warm)};press('addEventListener');
