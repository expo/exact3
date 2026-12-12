function elementGeometry(id,key,measure){
  return focusById(id,key,node=>{
    if(!node.getClientRects().length)return;
    const rect=node.getBoundingClientRect();
    if(!measure)return [rect.x,rect.y,rect.width,rect.height,false,false];
    const style=node.style,height=style.height,priority=style.getPropertyPriority('height');
    try{
      style.setProperty('height','auto','important');
      return [rect.x,rect.y,node.offsetWidth,node.offsetHeight,false,false];
    }finally{
      if(height)style.setProperty('height',height,priority);
      else style.removeProperty('height');
    }
  })??[0,0,0,0,false,true];
}
