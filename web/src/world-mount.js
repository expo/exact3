const gameHandles=new Map();
function gameUpdate(name,apply){
  return turn(()=>{for(const row of resources)if(row.world===name)apply(row);});
}
function gameStatus(name,pending,error){
  return gameUpdate(name,row=>{
    row.pending=pending;
    row.failed=error!=null;
    row.failure=error==null?null:['world',String(error),''];
  });
}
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
    /*send{*/state.refused=report;/*}else{*//*}send*/
    try{
      gameStatus(name,true,null);
      const {mount}=await import(gameBundles.get(name));
      if(!current())return;
      const handle=mount(canvas,{
        ...JSON.parse(canvas.dataset.worldOptions||'{}'),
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
          if(!current())return;
          let data;
          try{
            data=JSON.stringify({topic,payload},(_,value)=>{
              if(typeof value==='bigint'){
                const number=Number(value);
                if(!Number.isSafeInteger(number))throw Error(topic+' requires a safe integer');
                return number;
              }
              if(typeof value==='number'&&!Number.isFinite(value))throw Error(topic+' requires a finite number');
              return value;
            });
          }catch(error){report(error);return;}
          wrapper.dispatchEvent(new MessageEvent('message',{data}));
        },
        onError:report,onRefused:report
      });
      if(!current()){handle.close();return;}
      state.handle=handle;
      if(await handle.ready&&current()){
        state.ready=true;
        wrapper.inert=inert;
        gameStatus(name,false,null);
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
  state.handle?.close();
  queueMicrotask(()=>{
    if(hidden||[...gameHandles.values()].some(m=>m.name===state.name))return;
    gameUpdate(state.name,row=>{row.value=row.zero();row.failed=false;row.pending=false;row.failure=null;});
  });
}
function gamePost(name,text){
  const state=[...gameHandles.values()].find(m=>m.name===name);
  if(!state?.ready){gameStatus(name,false,'The world is not ready');return;}
  state.handle.post(text);
}
