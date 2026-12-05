/*region.data*/
const regionTarget=path=>{const p=path.split('/');return regionRows.find(([,pattern,missing])=>!missing&&pattern.split('/').length===p.length&&pattern.split('/').every((s,i)=>s.startsWith(':')||s===decodeURIComponent(p[i])))?.[0]||regionRows.find(r=>r[2])?.[0];};
const regionDoor=event=>{
  if(regionState.native||document.readyState=='loading'||!r.isConnected||!event.canIntercept||event.hashChange||event.downloadRequest!==null||!['push','replace'].includes(event.navigationType))return;
  const a=event.sourceElement?.closest('a'),url=new URL(event.destination.url);
  if(url.origin!==location.origin||a&&(a.hasAttribute('target')||a.hasAttribute('download')))return;
  const name=regionTarget(url.pathname);if(!name)return;
  const dp=[];for(let n=document.activeElement;n&&n!==r;n=n.parentElement){if(!n.dataset?.k){dp.length=0;break;}dp.unshift(n.dataset.k);}
  regionState.entry=location.pathname+location.search;
  regionState.depart={key:navigation.currentEntry?.key,state:navigation.currentEntry?.getState(),focus:dp,window:[scrollX,scrollY]};
  event.intercept({focusReset:'manual',async handler(){
    try{
    /*redirect{*/const source=regionTarget(regionState.entry.split('?')[0]);
    const clickPath=regionPaths[name],sourcePath=regionPaths[source];
    const get=path=>import(path);
    const clicked=get(clickPath),current=sourcePath===clickPath?clicked:get(sourcePath);
    const continuation=get(/*region.kernel*/);
    /*}else{*/const get=path=>import(path);
    /*}redirect*/
    /*redirect{*//*region.redirects*//*}else{*//*}redirect*/
    const [kernel,...initial]=await Promise.all(/*redirect{*/[continuation,clicked,current]/*}else{*/[get(/*region.kernel*/),/*literal{*/get(regionPaths.get(name)),get(regionPaths.get(regionTarget(regionState.entry.split('?')[0])))/*}else{*/get(regionPaths[name]),get(regionPaths[regionTarget(regionState.entry.split('?')[0])])/*}literal*/]/*}redirect*/);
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
    }catch(error){regionFallback(event,error);}
  }});};
navigation.addEventListener('navigate',regionDoor);
