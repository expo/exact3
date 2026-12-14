function regionFactory(module){return module.default(regionContext());}
/*literal{*/function regionLoad(name){
  return regionViews.get(name)??import(regionPaths.get(name)).then(regionFactory);
}
function regionPrepareView(name,factory,destination){
  const previous=nav,mode=traversing;
  let next,rows;
  try{
    traversing='link';
    nav=next=routeMove('go',nav,destination);
    rows=factory();
    if(!Array.isArray(rows))throw Error('Region view needs rows');
  }finally{nav=previous;traversing=mode;}
  return ()=>{
    regionCandidate=[name,rows];
    try{
      const result=turn(()=>{nav=next;});
      if(result==='Accepted')regionViews.set(name,factory);
      else if(result!=='CommitRefused'||(traversing!=='install'&&traversing!=='stamp'))throw turn.error;
    }finally{regionCandidate=null;}
  };
}
/*}else{*/function regionLoad(name/*redirect{*/,fetchCode=/*integrity{*/regionState.loadTemplate/*}else{*/path=>import(path)/*}integrity*//*}else{*//*}redirect*/){
  if(regionViews.has(name))return;
  if(!regionLoads.has(name)){
    const path=regionPaths[name];
    /*redirect{*/const hint=regionHints?.get(path),demand=()=>fetchCode(path).then(regionFactory);
    const load=hint?hint.then(regionFactory).catch(()=>{regionHints.delete(path);return demand();}):demand();
    /*}else{*/const load=/*integrity{*/regionState.loadTemplate(path)/*}else{*/import(path)/*}integrity*/.then(regionFactory);/*}redirect*/
    regionLoads.set(name,load.then(factory=>regionViews.set(name,factory)).finally(()=>regionLoads.delete(name)));
  }
  return regionLoads.get(name);
}
/*}literal*/
