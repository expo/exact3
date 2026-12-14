const worldExact=globalThis.exact??=(globalThis.exact={});
const worldViews=worldExact.views??=(new Map());
let worldNextId=1,worldReady=false,worldBusy=false,worldDirty=false;
const worldMounted=new Map();
function worldNotify(id,name){
  /*bundle{*/if(gameBundles.has(name)){gameOpen(id,name);return;}/*}else{*//*}bundle*/
  if(worldExact.gpu?.surface){
    worldBusy=true;
    try{worldExact.gpu.surface(id,name,[]);}finally{worldBusy=false;}
    if(worldDirty){worldDirty=false;queueMicrotask(()=>{if(!hidden)turn(()=>{});});}
  }else{(worldExact.pendingSurfaces??=[]).push({id,name,values:[]});}
}
function worldStart(){
  worldReady=true;
  for(const [id,node] of [...worldMounted])if(worldMounted.has(id))worldNotify(id,node._worldName);
}
/*cursor{*/function worldCursor(canvas){
  let hold;
  const clear=()=>{
    hold?.abort();
    hold=null;
    canvas.removeAttribute('data-world-pressed');
  };
  const down=e=>{
    if(hold||!e.isPrimary||e.button!==0)return;
    hold=new AbortController();
    const options={capture:true,signal:hold.signal};
    const end=event=>{if(event.pointerId===e.pointerId)clear();};
    for(const type of ['pointerup','pointercancel','lostpointercapture'])window.addEventListener(type,end,options);
    window.addEventListener('blur',clear,{signal:hold.signal});
    window.addEventListener('pagehide',clear,options);
    canvas.setAttribute('data-world-pressed','');
  };
  canvas.addEventListener('pointerdown',down,true);
  return ()=>{canvas.removeEventListener('pointerdown',down,true);clear();};
}/*}else{*//*}cursor*/
function worldMount(node,name){
  let id=node._worldId;
  if(id&&node._worldName===name&&worldViews.get(id)===node)return;
  if(id)worldUnmount(node);
  do{id=worldNextId++;}while(worldViews.has(id));
  for(const post of worldExact.pendingPosts??[])if(post.name===name&&post.id===undefined)post.id=id;
  node._worldId=id;
  node._worldName=name;
  /*cursor{*/if(node.hasAttribute('data-world-cursor'))node._dropCursor=worldCursor(node);/*}else{*//*}cursor*/
  worldViews.set(id,node);
  worldMounted.set(id,node);
  if(worldReady)worldNotify(id,name);
}
function worldUnmount(node){
  if(node._worldId){
    const id=node._worldId;
    delete node._worldId;
    delete node._worldName;
    /*cursor{*/node._dropCursor?.();delete node._dropCursor;/*}else{*//*}cursor*/
    worldViews.delete(id);
    worldMounted.delete(id);
    /*bundle{*/if(gameHandles.has(id))gameClose(id);else /*}else{*//*}bundle*/if(worldExact.gpu?.destroy)worldExact.gpu.destroy(id);
    else {
      if(worldExact.pendingSurfaces)worldExact.pendingSurfaces=worldExact.pendingSurfaces.filter(s=>s.id!==id);
      if(worldExact.pendingPosts)worldExact.pendingPosts=worldExact.pendingPosts.filter(p=>p.id!==id);
    }
  }
  if(node.children)for(const child of node.children)worldUnmount(child);
}
function worldDestroyAll(){for(const node of [...worldMounted.values()])worldUnmount(node);}
function worldPost(text,target){
  const body=String(text),name=String(target);
  /*bundle{*/if(gameBundles.has(name)){gamePost(name,body);return;}/*}else{*//*}bundle*/
  if(worldExact.gpu?.post){worldExact.gpu.post(name,body,performance.now());return;}
  const queue=worldExact.pendingPosts??=[];
  let id;
  for(const [key,node] of worldMounted)if(node._worldName===name)id=key;
  if(queue.length<64)queue.push({id,name,text:body,at:performance.now()});
}
function worldApplyRecord(name,json){
  if(json==null){
    let any=false;
    for(const row of resources){if(row.world===name){row.value=row.zero();row.pending=false;row.failed=false;row.failure=null;any=true;}}
    if(any){if(worldBusy)worldDirty=true;else if(!hidden)turn(()=>{});}
    return;
  }
  const text=String(json);
  if(text.length>16777216)return;
  let parsed;
  try{parsed=JSON.parse(text);}catch{return;}
  if(!parsed||typeof parsed!=='object'||Array.isArray(parsed))return;
  let any=false;
  for(const row of resources){
    if(row.world!==name)continue;
    try{row.value=row.decode(parsed);row.failed=false;row.failure=null;any=true;}
    catch(e){row.failed=true;row.failure=['shape',e.message,''];any=true;}
  }
  if(any){if(worldBusy)worldDirty=true;else if(!hidden)turn(()=>{});}
}
worldExact.surfaceRecord=worldApplyRecord;
