const firstHoverMount=!r._hover,hover=r._hover??={};
if(firstHoverMount)addEventListener('pageshow',restoreHover);
let retiredHover;
function retireHover(node,owner){
  if(hover.hot?.node===node)retiredHover={...hover.hot,owns:owner?.()};
}
function releaseHover(){
  if(!retiredHover)return;
  hover.removed=retiredHover;
  retiredHover=hover.hot=null;
  hoverFrame();
}
function hoverLive(sample){return sample&&!sample.node._retired&&r.contains(sample.node);}
function hoverLeave(sample){
  if(!sample.owns||sample.owns())sample.deliver({type:'pointerleave',target:sample.node,stopPropagation(){}});
}
function restoreHover(event){
  if(!event.persisted)return;
  const sample=hover.removed||hover.hot;
  if(hover.pending!==undefined)cancelAnimationFrame(hover.pending);
  hover.pending=undefined;
  hover.latest=hover.exit=hover.removed=hover.hot=null;
  if(sample&&r.isConnected)hoverLeave(sample);
}
function hoverFrame(){
  if(hover.pending!==undefined)return;
  hover.pending=requestAnimationFrame(()=>{
    hover.pending=undefined;
    if(!r.isConnected){hover.latest=hover.exit=hover.removed=hover.hot=null;return;}
    const removed=hover.removed;
    if(removed){
      hover.removed=null;
      hoverLeave(removed);
    }else{
      const sample=hoverLive(hover.latest)?hover.latest:hoverLive(hover.exit)?hover.exit:null;
      hover.latest=hover.exit=null;
      if(sample){
        const old=hover.hot;
        hover.hot=sample.event.type==='pointerenter'?sample:null;
        const result=sample.deliver(sample.event);
        if(result==='CommitRefused'||result==='Dropped'||result==='OwnerGone')hover.hot=old;
      }
    }
    if(hover.removed||hover.latest)hoverFrame();
  });
}
function queueHover(node,deliver,event){
  if(node._retired||!r.contains(node)||event.pointerType==='touch'&&(event.type!=='pointerleave'||hover.hot?.node!==node))return;
  hover.latest={node,deliver,event};
  if(event.type==='pointerleave'&&hover.hot?.node===node)hover.exit=hover.latest;
  hoverFrame();
}
