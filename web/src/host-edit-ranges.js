// Full publications own the base coordinates. Edits carry one literal displacement.
const hostShifts=[];
function hostValidShift(shift){
  return shift&&(shift.file==='app.contract'||shift.file==='app.forma')
    &&[shift.start,shift.end,shift.line,shift.column,shift.delta].every(Number.isSafeInteger)
    &&shift.start>=0&&shift.end>=shift.start&&shift.end+shift.delta>=shift.start
    &&shift.line>=1&&shift.column>=1&&shift.column+shift.delta>=1;
}
function hostAddShift(shift){
  if(!shift.delta)return;
  const last=hostShifts[hostShifts.length-1];
  if(last&&last.file===shift.file&&last.start===shift.start&&last.end+last.delta===shift.end){
    last.delta+=shift.delta;
    if(!last.delta)hostShifts.pop();
  }else hostShifts.push({...shift});
}
function hostMovePlace(place,boundary,delta){
  if(place.start>=boundary)place.start+=delta;
  place.end+=delta;
}
function hostUnshiftPlace(place){
  const next={...place};
  for(let i=hostShifts.length-1;i>=0;i--){
    const {file,end,delta}=hostShifts[i],boundary=end+delta;
    if(file===next.file&&next.end>=boundary)hostMovePlace(next,boundary,-delta);
  }
  return next;
}
function hostShiftRange(range,file=range.file){
  let next=range;
  for(const {file:source,end,line,column,delta}of hostShifts){
    if(source!==file||next.end<end)continue;
    if(next===range)next={...range};
    hostMovePlace(next,end,delta);
    if(next.line===line&&next.col>=column)next.col+=delta;
    if(next.end_line===line&&next.end_col>=column)next.end_col+=delta;
  }
  return next;
}
function hostShiftTrace(value){
  if(!hostShifts.length||!value||typeof value!=='object')return value;
  if(Array.isArray(value))return value.map(hostShiftTrace);
  if(typeof value.file==='string'&&Number.isSafeInteger(value.start)&&Number.isSafeInteger(value.end))return hostShiftRange(value);
  return Object.fromEntries(Object.entries(value).map(([key,part])=>[key,hostShiftTrace(part)]));
}
function hostDialSites(sites,styles){
  if(sites===undefined)return [];
  if(!Array.isArray(sites))throw Error('Invalid development dial sites; reopen the page');
  return sites.map(([site,property])=>{
    const record=hostSites[site],omitted=record?.origins.omitted?.[property]?.record;
    if(!omitted||!Object.hasOwn(styles,site))throw Error('Missing development dial reader; reopen the page');
    return {record,omitted,property};
  });
}
function hostAuthorColor({record,omitted,property}){
  const {bindings,tokens,omitted:omissions}=record.origins;
  bindings[property]={kind:'authored',range:omitted.applying};
  tokens[omitted.token]=[omitted.alias,omitted.declaration];
  const order=record.site.tokens,index=order.findIndex(([name])=>name>property);
  order.splice(index<0?order.length:index,0,[property,omitted.token]);
  delete omissions[property];
}
const hostSetEdit=r.sessionHost.setTokens,hostReadInspect=r.sessionHost.inspect,hostReadTrace=r.sessionHost.styleTrace;
let hostEditReceipt,hostOffer,hostEditLayouts;
function hostPrepareOffer(styles,sites,apply,restore){
  const previous=Object.create(null),priorSites=hostSites;
  for(const [site,value] of Object.entries(styles))
    if(Object.hasOwn(hostStyles,site)&&hostStyles[site]!==value)previous[site]=hostStyles[site];
  const advance=hostAdvance;
  let cancelled=false,applied,presented;
  const offeredAdvance=()=>{
    applied=hostApplied;
    presented=hostPresented;
    const revision=++hostApplied;
    if(typeof requestAnimationFrame==='function'&&!self.exactSessionHeld)
      requestAnimationFrame(()=>requestAnimationFrame(()=>{
        if(!cancelled)hostPresented=Math.max(hostPresented,revision);
      }));
  };
  const preview=()=>{
    hostAdvance=offeredAdvance;
    let wrote=false;
    try{
      hostSetEdit.call(r.sessionHost,styles,sites);
      wrote=true;
      apply();
    }catch(error){
      if(wrote)try{undo();}catch{}
      throw error;
    }finally{hostAdvance=advance;}
  };
  const undo=()=>{
    cancelled=true;
    hostAdvance=()=>{};
    try{
      if(!r.isConnected)throw Error('The offered document is detached');
      hostSetEdit.call(r.sessionHost,previous,priorSites);
      restore();
    }finally{hostAdvance=advance;}
    if(applied!==undefined&&hostApplied===applied+1){
      hostApplied=applied;
      if(hostPresented>applied)hostPresented=presented;
    }
  };
  return {preview,undo};
}
function hostFinishEdit(edit,accepted){
  if(!hostOffer||hostEditReceipt!==edit)return 'ignored';
  const {undo,commit}=hostOffer;
  hostEditReceipt=null;
  hostOffer=null;
  if(accepted)commit();
  else try{undo();}catch{return 'reload';}
  return 'settled';
}
r.sessionHost.finishEdit=hostFinishEdit;
r.sessionHost.setTokens=function(styles,sites,edit,css,dialSites){
  if(hostOffer)throw Error('Settle the previous edit before offering another');
  const replace=Array.isArray(sites);
  if(!replace&&!hostValidShift(sites))throw Error('Invalid development sites; reopen the page');
  const sheet=css===undefined?null:r.ownerDocument.head.querySelector('style[data-exact-edit-sheet]');
  if(css!==undefined&&(!sheet||typeof css!=='string'))throw Error('Invalid development stylesheet; reopen the page');
  const readers=hostDialSites(dialSites,styles);
  const priorSites=hostSites;
  const layouts=replace?hostEditLayouts?.(styles,priorSites,sites):undefined;
  const before=hostApplied,oldCss=sheet?.textContent;
  const apply=()=>{
    if(sheet)sheet.textContent=css;
    layouts?.apply();
    if((sheet||layouts)&&hostApplied===before)hostAdvance();
  };
  const restore=()=>{
    if(sheet){
      if(!sheet.isConnected)throw Error('The offered stylesheet is detached');
      sheet.textContent=oldCss;
    }
    layouts?.restore();
  };
  const commit=()=>{
    if(replace)hostSites=sites;
    layouts?.accept();
    for(const reader of readers)hostAuthorColor(reader);
    if(replace)hostShifts.length=0;else hostAddShift(sites);
  };
  const target=replace?sites:hostSites;
  if(edit===undefined){
    hostSetEdit.call(this,styles,target);
    apply();
    commit();
  }else{
    const {preview,undo}=hostPrepareOffer(styles,priorSites,apply,restore);
    preview();
    if(hostEditReceipt===undefined)addEventListener('pageshow',event=>{
      if(event.persisted&&hostEditReceipt!=null)self.exactSessionRestore(String(hostEditReceipt));
    });
    hostEditReceipt=edit;
    hostOffer={undo,commit};
  }
};
function hostInspectRange({file,site}){
/*mounted-caller{*/  if(site.instance){
    const call=site.instance;
    site={...site,instance:{...call,source:hostShiftRange(call.source,call.file)}};
  }
/*}else{*//*}mounted-caller*/  return {file,site:{...site,source:hostShiftRange(site.source,file)}};
}
r.sessionHost.inspect=function(id){
  return hostInspectRange(hostReadInspect.call(this,id));
};
r.sessionHost.styleTrace=function(id,property){
  return hostShiftTrace(hostReadTrace.call(this,id,property));
};
