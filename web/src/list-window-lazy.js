const windowKeyCache=new WeakMap();
function windowEach(src,keyFn,emitFn,site,nodeKey,regionId,itemOnly){
  /*control.page-window*/const parentKey=site[0]||'';
  let entry=itemOnly&&windowKeyCache.get(src);
  let raw,full;
  if(entry&&entry.parentKey===parentKey&&entry.keyFn===keyFn&&entry.regionId===regionId&&entry.nodeKey===nodeKey){
    raw=entry.raw;full=entry.full;
  }else{
    const n=src.length,counts=new Map();
    raw=new Array(n);full=new Array(n);
    /*control.lazy-prefix*/
    for(let i=0;i<n;i++){
      const id=JSON.stringify(keyFn(src[i],site)),ord=counts.get(id)||0;
      counts.set(id,ord+1);
      const rk=id+':'+ord;
      raw[i]=rk;
      full[i]=/*control.lazy-key*/;
    }
    entry={parentKey,keyFn,regionId,nodeKey,raw,full};
    if(itemOnly)windowKeyCache.set(src,entry);
  }
  const owner={src,raw,emit:emitFn,site};
  const n=src.length,out=new Array(n);
  for(let i=0;i<n;i++)out[i]={key:full[i],_i:i,_w:owner};
  if(itemOnly)out._same=entry;
  return out;
}
function windowResolve(slot,row){
  if(!row?._w)return row;
  if(!row._r){
    const w=row._w,i=row._i,rk=w.raw[i];
    /*control.lazy-scope-open*//*control.lazy-ids-open*/
    try{row._r=w.emit(w.src[i],rk,w.site)[0];}
    finally{/*control.lazy-ids-close*//*control.lazy-scope-close*/}
  }
  /*control.lazy-scope-sync*/
  return row._r;
}
function windowClearStub(row){
  if(row?._w){row._r=null;/*control.lazy-stub-clear*/}
}
/*control.lazy-reuse*/
