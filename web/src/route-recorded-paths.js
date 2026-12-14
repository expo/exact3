function publicPath(path){
  return !path.some(key=>privateKey.test(key));
}
const captures=new Map();
/*continuation{*/if(regionState.depart?.paths)captures.set(regionState.depart.key,regionState.depart.paths);/*}else{*//*}continuation*/
function savePaths(fields){
  const key=historyEntry().key,prior=captures.get(key);
  captures.set(key,{...prior,...fields});
  const {focus/*route-scroll{*/,scroll/*}else{*//*}route-scroll*/}=fields;
  if(focus&&!publicPath(focus))fields={...fields,focus:[],focusVisit:null,focusFrame:null};
  /*route-scroll{*/if(scroll)fields.scroll={...scroll,nodes:scroll.nodes.filter(([path])=>publicPath(path))};/*}else{*//*}route-scroll*/
  try{writeRecord(fields);}catch(error){
    if(prior)captures.set(key,prior);else captures.delete(key);
    throw error;
  }
}
const entryPaths=()=>Object.assign(Object.create(current()),captures.get(historyEntry().key));
