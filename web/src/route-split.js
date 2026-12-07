let routeSplitPane, routeSplitShown=false, routeSplitProject, routeSplitAuthored=false;
/*split-decl{*/const routeSplitNodes=new Map(),routeSplitPanes=[];/*}else{*//*}split-decl*/
/*split-modal{*/const routeSplitModals=new Map();let routeSplitBlocked=false;
function routeSplitModal(){
  const selected=new Set(nav.stack.slice(1).map(visit=>String(visit[0])));
  let blocked=false;
  for(const [node,visit]of routeSplitModals){
    if(!node.isConnected)routeSplitModals.delete(node);
    else if(selected.has(visit))blocked=true;
  }
  if(!blocked){
    for(let i=1;i<nav.stack.length;i++){
      const pr=routeRows.find(r=>r.name===nav.stack[i][1])?.presentation;
      if(pr==='sheet'||pr==='fullscreen'||(pr==='modalOnCompact'&&typeof matchMedia==='function'&&matchMedia('(max-width:599px)').matches)){blocked=true;break;}
    }
  }
  return blocked;
}
/*}else{*//*}split-modal*/
/*split-reading{*/let routeSplitMeasuring=false;/*}else{*//*}split-reading*/
/*split-position{*/let routeSplitActive,routeSplitRetained;
function routeSplitKeep(pane){
  routeSplitRetained=pane===routeSplitActive?pane:undefined;
  routeSplitActive=pane;
}
/*}else{*//*}split-position*/
function routeSplitRoot(key){return String(nav.stack[0][0])===key;}
function routeSplitRemember(node,row){
  /*split-modal{*/const modal=row.attrs['data-route-modal'];
  if(modal!==undefined)routeSplitModals.set(node,modal);/*}else{*//*}split-modal*/
  /*split-decl{*/if(row.attrs['data-route-top']!==undefined&&row.key)routeSplitNodes.set(node,row);/*}else{*//*}split-decl*/
  /*split-reading{*/if(routeSplitMeasuring)$work.splitRows=($work.splitRows||0)+1;/*}else{*//*}split-reading*/
  if(row.split){
    routeSplitPane=node;
    routeSplitProject=row.splitProject;
    routeSplitAuthored=row.attrs.inert==='';
  }else if(routeSplitPane===node){
    routeSplitPane=undefined;
    routeSplitAuthored=false;
  }
}
function routeSplitInert(pane,next){
  next=next||routeSplitAuthored;
  if(pane.inert===next)return;
  if(next){const ae=(typeof r!=='undefined'&&r.getRootNode?r.getRootNode():document).activeElement;if(ae&&pane.contains(ae))ae.blur?.();}
  pane.inert=next;
  /*split-control{*/if(next)controlInside(pane,controlEnd);/*}else{*//*}split-control*/
}
function routeSplitCommit(){
  /*split-decl{*/routeSplitDeclCommit();/*}else{*//*}split-decl*/
  const pane=routeSplitPane;
  /*split-modal{*/const modal=routeSplitModal();/*}else{*//*}split-modal*/
  if(!pane?.isConnected){
    routeSplitPane=routeSplitProject=undefined;
    routeSplitShown=false;
    /*split-position{*/routeSplitKeep(undefined);/*}else{*//*}split-position*/
    return;
  }
  const top=pane.dataset.routeTop==='true';
  routeSplitShown=top||routeSplitMedia.matches;
  /*split-position{*/routeSplitKeep(routeSplitShown?pane:undefined);/*}else{*//*}split-position*/
  /*split-modal{*/routeSplitBlocked=!top&&modal;/*}else{*//*}split-modal*/
  routeSplitInert(pane,!routeSplitShown/*split-modal{*/||routeSplitBlocked/*}else{*//*}split-modal*/);
}
function routeSplitView(key,shown,read){
  /*split-scopes{*/const id='split|'+key,owner=routeSeen;
  let current=scopeCapture(id,()=>read(shown));
  return {children:current.value,splitProject:()=>{
    const previous=routeSeen;
    routeSeen=scopeNew();
    let next;
    try{next=scopeCapture(id,()=>read(true));}finally{routeSeen=previous;}
    scopeRetire(current.scope,next.scope);
    owner.children.set(id,next.scope);
    current=next;
    return next.value;
  }};/*}else{*/return {children:read(shown),splitProject:()=>read(true)};/*}split-scopes*/
}
routeSplitMedia.addEventListener('change',({matches})=>{
  const pane=routeSplitPane;
  if(!pane?.isConnected||pane.dataset.routeTop==='true'||matches===routeSplitShown)return;
  /*split-position{*/routeScrollResize(()=>{/*}else{*//*}split-position*/
  if(matches&&routeSplitProject){
    /*split-reading{*/$work.splitRegions=($work.splitRegions||0)+1;
    routeSplitMeasuring=true;
    try{/*}else{*//*}split-reading*/
    patch(pane,routeSplitProject());
    /*split-reading{*/}finally{routeSplitMeasuring=false;}/*}else{*//*}split-reading*/
  }
  routeSplitShown=matches;
  /*split-position{*/routeSplitKeep(matches?pane:undefined);if(!matches)routeScrollFinishList(pane);/*}else{*//*}split-position*/
  routeSplitInert(pane,!matches/*split-modal{*/||routeSplitBlocked/*}else{*//*}split-modal*/);
  /*split-position{*/});/*}else{*//*}split-position*/
});
/*split-decl{*/function routeSplitDeclCommit(){
  routeSplitPanes.length=0;
  for(const [n]of routeSplitNodes)if(!n.isConnected)routeSplitNodes.delete(n);
  const stack=nav.stack,w=typeof innerWidth==='number'?innerWidth:1024,fold=routeFoldMedia.matches;
  const modal=typeof routeSplitModal==='function'&&routeSplitModal();
  const cols=new Array(stack.length).fill(0);
  if(!modal){
    let col=0,prevBase=-1;
    const colOwner=[-1,-1,-1];
    for(let i=0;i<stack.length;i++){
      const rIdx=routeRows.findIndex(x=>x.name===stack[i][1]);
      if(i>0&&rIdx>=0&&prevBase>=0&&col<2){
        const r=routeRows[rIdx],prevSpec=routeSplits[routeRows[prevBase]?.name];
        const isDesc=Array.isArray(r.anc)&&r.anc.includes(prevBase);
        if(prevSpec&&isDesc&&(fold||w>=prevSpec[1])&&colOwner[col]===prevBase)col++;
      }
      cols[i]=col;
      if(colOwner[col]<0)colOwner[col]=rIdx;
      prevBase=rIdx;
    }
  }
  let offset=0;
  const maxCol=cols.length?Math.max(...cols):0;
  const byVisit=new Map();
  for(const [node]of routeSplitNodes){
    const m=/,"(\d+):0"\]\]$/.exec(node.dataset.k||'');
    if(m)byVisit.set(Number(m[1]),node);
  }
  for(let i=0;i<stack.length;i++){
    const node=byVisit.get(stack[i][0]);
    if(!node)continue;
    const isTop=i===stack.length-1,c=cols[i],spec=routeSplits[stack[i][1]];
    node.dataset.routeCol=String(c);
    const activeSplit=!isTop&&spec&&c<maxCol&&!modal&&(fold||w>=spec[1]);
    if(activeSplit){
      node.dataset.routeList=String(spec[0]);
      node.dataset.routeMin=String(spec[1]);
      node.style.setProperty('--exact-col-offset',offset+'px');
      node.style.setProperty('--exact-col-width',spec[0]+'px');
      if(fold&&maxCol>=2&&c===0)node.dataset.routeSplitFoldHide='';else delete node.dataset.routeSplitFoldHide;
      offset+=spec[0];
      routeSplitPanes.push(node);
      routeSplitInert(node,false);
    }else{
      delete node.dataset.routeSplitFoldHide;
      if(isTop&&spec){node.dataset.routeList=String(spec[0]);node.dataset.routeMin=String(spec[1]);}
      else{delete node.dataset.routeList;delete node.dataset.routeMin;}
      if(isTop){node.style.setProperty('--exact-detail-offset',offset+'px');routeSplitInert(node,false);}
      else routeSplitInert(node,true);
    }
  }
}
routeFoldMedia.addEventListener('change',routeSplitDeclCommit);
if(typeof addEventListener==='function')addEventListener('resize',routeSplitDeclCommit,{passive:true});/*}else{*//*}split-decl*/
