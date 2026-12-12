const gameHandles=new Map();
function gameUpdate(name,apply,status=false){
  return turn(()=>{for(const row of resources)if(row.world===name/*metrics{*/||status&&row.worldSize===name/*}else{*//*}metrics*/)apply(row);});
}
function gameStatus(name,pending,error){
  return gameUpdate(name,row=>{
    if(pending)row.value=row.zero();
    row.pending=pending;
    row.failed=error!=null;
    row.failure=error==null?null:['world',String(error),''];
  },true);
}
/*metrics{*/function gameObserveSize(canvas,name,current){
  const rows=resources.filter(row=>row.worldSize===name);
  if(!rows.length)return;
  let width,height;
  const read=()=>{
    if(!current()||(width===canvas.width&&height===canvas.height))return;
    width=canvas.width;height=canvas.height;
    const value={pixelWidth:width,pixelHeight:height};
    turn(()=>{for(const row of rows)row.value=row.decode(value);});
  };
  const observer=new MutationObserver(read);
  observer.observe(canvas,{attributes:true,attributeFilter:['width','height']});
  read();
  if(!current())observer.disconnect();
  return observer;
}/*}else{*//*}metrics*/
/*scale{*/function gameScale(canvas,value){
  canvas._gameScale=value;
  gameHandles.get(canvas._worldId)?.rescale?.();
}/*}else{*//*}scale*/
function gameOpen(id,name){
  if(gameHandles.has(id))return;
  const canvas=worldMounted.get(id);
  const state={name,handle:null,ready:false,sequence:0};
  gameHandles.set(id,state);
  const current=()=>gameHandles.get(id)===state;
  queueMicrotask(async()=>{
    if(!current())return;
    const wrapper=canvas.parentElement;
    const inert=wrapper.inert;
    wrapper.inert=true;
    const label=wrapper.getAttribute('aria-label');
    if(label)canvas.setAttribute('aria-label',label);
    let startupFailure;
    const report=error=>{
      if(!current()||(!state.ready&&startupFailure===String(error)))return;
      if(!state.ready)startupFailure=String(error);
      gameStatus(name,false,error);
      wrapper.dispatchEvent(new ErrorEvent('error',{message:String(error)}));
    };
    try{
      gameStatus(name,true,null);
      const {mount}=await import(gameBundles.get(name));
      if(!current())return;
      /*scale{*/let sentScale=canvas._gameScale;/*}else{*//*}scale*/
      const handle=mount(canvas,{
        ...JSON.parse(canvas.dataset.worldOptions||'{}'),
        /*scale{*/...(sentScale===undefined?{}:{renderScale:sentScale}),/*}else{*//*}scale*/
        keyTarget:wrapper,
        onRecord(record,sequence){
          if(!current()||sequence<=state.sequence)return;
          let problem;
          const verdict=gameUpdate(name,row=>{
            try{row.value=row.decode(record);row.failed=false;row.failure=null;}
            catch(error){problem=error;row.failed=true;row.failure=['shape',String(error),''];}
          });
          if(verdict==='Accepted')state.sequence=sequence;
          if(problem)wrapper.dispatchEvent(new ErrorEvent('error',{message:String(problem)}));
        },
        onMessage(topic,payload){
          if(current())wrapper.dispatchEvent(new MessageEvent('message',{data:JSON.stringify({topic,payload})}));
        },
        onError:report,onRefused:report
      });
      if(!current()){handle.close();return;}
      state.handle=handle;
      if(await handle.ready&&current()){
        state.ready=true;
        /*scale{*/if(sentScale!==undefined){
          let busy=false;
          state.rescale=async()=>{
            if(busy)return;
            busy=true;
            try{
              while(current()&&!Object.is(sentScale,canvas._gameScale)){
                sentScale=canvas._gameScale;
                try{await handle.renderScale({renderScale:sentScale});}catch(error){report(error);}
              }
            }finally{busy=false;}
          };
          state.rescale();
        }/*}else{*//*}scale*/
        wrapper.inert=inert;
        gameStatus(name,false,null);
        /*metrics{*/if(current())state.sizeObserver=gameObserveSize(canvas,name,current);/*}else{*//*}metrics*/
      }
    }catch(error){
      if(!current())return;
      wrapper.inert=inert;
      if(!error?.reported)report(error);
    }
  });
}
function gameClose(id){
  const state=gameHandles.get(id);
  gameHandles.delete(id);
  /*metrics{*/state.sizeObserver?.disconnect();/*}else{*//*}metrics*/
  state.handle?.close();
  queueMicrotask(()=>{
    if(hidden||[...gameHandles.values()].some(m=>m.name===state.name))return;
    gameUpdate(state.name,row=>{row.value=row.zero();row.failed=false;row.pending=false;row.failure=null;},true);
  });
}
function gamePost(name,text){
  const state=[...gameHandles.values()].find(m=>m.name===name);
  if(!state?.ready){gameStatus(name,false,'The world is not ready');return;}
  state.handle.post(text);
}
