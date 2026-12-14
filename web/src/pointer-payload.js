function pointerPayload(e){
  const node=e.currentTarget,box=node.getBoundingClientRect();
  const cancelled=e.type==='pointercancel'||e.type==='lostpointercapture';
  return [e.clientX-box.left-node.clientLeft,e.clientY-box.top-node.clientTop,
    e.button,cancelled?0:e.buttons,e.pressure,e.pointerType,e.pointerId,e.clientX,e.clientY,
    e.shiftKey,e.ctrlKey,e.altKey,e.metaKey];
}
