const hostSelectionPending=()=>hostStamp===null&&!hostAdoptionAgrees;
const hostSelectionOwns=node=>node?._hostStyleOwner===hostStyleOwner;
const hostSameKeys=(left,right)=>left.length===right.length&&left.every((key,index)=>key===right[index]);
const hostPlaceKey=({file,start,end})=>JSON.stringify([file,start,end]);
let hostSelectionSites,hostSitesByPlace;
function hostSelectionSiteIds(place){
  if(hostSelectionSites!==hostSites){
    hostSelectionSites=hostSites;
    hostSitesByPlace=new Map();
    hostSites.forEach((entry,id)=>{
      if(!entry?.site?.source)return;
      const key=hostPlaceKey({...entry.site.source,file:entry.file});
      const sites=hostSitesByPlace.get(key);
      if(sites)sites.push(id);
      else hostSitesByPlace.set(key,[id]);
    });
  }
  return hostSitesByPlace.get(hostPlaceKey(place))??[];
}
// The public node number is a DOM ordinal. Index mounted sites when the structure changes.
const hostSelectionNumbers=new WeakMap(),hostMountedBySite=new Map();
let hostSelectedNode,hostSelectedUse;
function hostIndexSelectionNodes(){
  hostMountedBySite.clear();
  r.querySelectorAll('[data-site]').forEach((node,index)=>{
    hostSelectionNumbers.set(node,index);
    const site=+node.dataset.site,nodes=hostMountedBySite.get(site);
    if(nodes)nodes.push(node);
    else hostMountedBySite.set(site,[node]);
  });
}
hostIndexSelectionNodes();
new MutationObserver(records=>{
  if(records.some(record=>record.type==='attributes'
    ?record.oldValue!==record.target.getAttribute('data-site')
    :[...record.addedNodes,...record.removedNodes].some(node=>node.nodeType===1)))
    hostIndexSelectionNodes();
}).observe(r,{subtree:true,childList:true,attributes:true,attributeOldValue:true,attributeFilter:['data-site']});
function hostUsePlace(id){
  if(id===undefined)return;
  const at=hostSites.at(-1)?.uses?.[id];
  if(!at)throw Error('Missing component use; rebuild the development publication');
  const [file,start,end]=at;
  return {file,start,end};
}
function hostMountedSite({file,site},id){
  const call=hostUsePlace(id);
  if(!call)return {file,site};
  const {start,end}=call;
  return {file,site:{...site,instance:{use_id:id,file:call.file,source:{file:0,start,end}}}};
}
Object.assign(r.sessionHost,{
  inspectSite(node,entry){
    const id=hostSites.at(-1)?.uses&&this.mounted([+node.dataset.site],[node])[0].use_id;
    return hostMountedSite(entry,id);
  },
  readSelected(expected,property){
    if(hostSelectionPending())throw Error('The server children differ from the development rows; open the page first');
    const node=hostSelectedNode;
    const mount=node&&this.mounted([expected.site],[node])[0];
    if(!mount||mount.use_id!==hostSelectedUse||!hostSelectionOwns(node)||!r.contains(node)||+node.dataset.site!==expected.site||
        hostSelectionNumbers.get(node)!==expected.node||
        !hostSameKeys(mount.keys,expected.keys))
      throw Error('The selected node changed while reading it; select a mounted declaration');
    if(property!==null)return {style_trace:this.styleTrace('node '+expected.node,property)};
    const entry=hostSites[expected.site];
    if(!entry)throw Error('No authored selection site; rebuild the development publication');
    return {inspected:hostInspectRange(hostMountedSite(entry,mount.use_id))};
  },
  selectionRevision:()=>({applied:hostApplied,presented:hostPresented}),
  selectionNode({target,site}){
    if(hostSelectionPending())return {Err:'not_mounted'};
    const point=target?.point;
    const hit=point&&document.elementFromPoint(...point)?.closest('[data-site]');
    if(hit&&!hostSelectionOwns(hit))return {Err:'foreign_publication'};
    const visible=node=>{
      if(node.closest('[hidden],[inert]'))return false;
      if(getComputedStyle(node).visibility!=='visible')return false;
      for(let e=node;e&&e!==r;e=e.parentElement)if(getComputedStyle(e).display==='none')return false;
      return true;
    };
    const entryFor=node=>hostSites[node.dataset.site];
    const range=entry=>({...entry.site.source,file:entry.file});
    const mounted=(node,index)=>({...this.mounted([+node.dataset.site],[node])[0],node:index});
    let place=site&&hostUnshiftPlace(site.place),keys=site?.keys,pickedUse;
    const caller=site?.call&&hostPlaceKey(hostUnshiftPlace(site.call));
    if(!site){
      const nodes=r.querySelectorAll('[data-site]');
      const pick=(node,index)=>point?node===hit:
        target.node!==undefined?index===target.node:node.dataset.testid===target.test_id;
      let candidate,foreign=false;
      for(let index=0;index<nodes.length;index++){
        const node=nodes[index];
        if(!pick(node,index)||!visible(node))continue;
        if(!hostSelectionOwns(node)){foreign=true;continue;}
        if(candidate)return {Err:'ambiguous'};
        const entry=entryFor(node);
        if(!entry)throw Error('No authored selection site; rebuild the development publication');
        candidate=mounted(node,index);
        place=range(entry);
        keys=candidate.keys;
        pickedUse=candidate.use_id;
      }
      if(!candidate)return {Err:foreign?'foreign_publication':'not_mounted'};
    }
    const candidates=new Map();
    for(const ordinal of hostSelectionSiteIds(place)){
      for(const node of hostMountedBySite.get(ordinal)??[]){
        if(!hostSelectionOwns(node)||!visible(node))continue;
        const mount=mounted(node,null);
        if(!hostSameKeys(mount.keys,keys))continue;
        if(caller){
          const call=hostUsePlace(mount.use_id);
          if(!call||hostPlaceKey(call)!==caller)continue;
        }else if(mount.use_id!==pickedUse)continue;
        candidates.set(node,mount);
      }
    }
    let found,selectedNode;
    for(const [node,mount] of candidates){
      let parent=node.parentElement;
      while(parent&&parent!==r&&!candidates.has(parent))parent=parent.parentElement;
      if(candidates.has(parent))continue;
      if(found)return {Err:'ambiguous'};
      selectedNode=node;
      found={node:mount,...hostInspectRange(hostMountedSite(entryFor(node),mount.use_id))};
    }
    if(!found)return {Err:'not_mounted'};
    const number=hostSelectionNumbers.get(selectedNode);
    if(number===undefined)throw Error('The mounted node has no number; reopen the development publication');
    hostSelectedNode=selectedNode;
    hostSelectedUse=found.node.use_id;
    found.node.node=number;
    return {Ok:found};
  },
});
