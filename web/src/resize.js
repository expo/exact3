const resizeTargets=new WeakMap();
const elementResize=new ResizeObserver(entries=>{
  for(const {target:node,borderBoxSize} of entries){
    const target=resizeTargets.get(node);
    if(!target||!r.contains(node))continue;
    const {inlineSize:width,blockSize:height}=borderBoxSize[0];
    if(target.width===width&&target.height===height)continue;
    target.width=width;
    target.height=height;
    target.run({target:node,width,height,stopPropagation(){}});
  }
});
function observeElement(node,run){
  resizeTargets.set(node,{run});
  elementResize.observe(node,{box:'border-box'});
}
function retireResize(node){
  if(resizeTargets.delete(node))elementResize.unobserve(node);
}
