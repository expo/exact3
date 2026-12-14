const coldStack=regionState.stack,coldTop=coldStack.at(-1),coldTab=coldStack[0][1];
/*tabs{*/const coldTabs=regionRoots.map(([name,url],id)=>[name,[[id,name,url,name,coldTop[4].map(()=>''),'']]]);
const routeTab=(tabs,name)=>tabs.find(t=>t?.[0]===name);
const coldSelected=routeTab(coldTabs,coldTab),coldRoot=coldSelected[1][0];
let coldNext=coldTabs.length;
for(const visit of coldStack){
  visit[0]=visit===coldStack[0]&&(visit===coldTop||visit[2]===coldRoot[2])?coldRoot[0]:coldNext++;
  visit[3]=coldTab;
}
coldSelected[1]=coldStack;
const coldRouter={tab:coldTab,tabs:coldTabs,stack:coldStack,next:coldNext};
/*}else{*/for(const [id,visit] of coldStack.entries()){visit[0]=id;visit[3]=coldTab;}
const coldRouter={stack:coldStack,next:coldStack.length};/*}tabs*/
function coldPrior(router){
  const I=Number.isSafeInteger,Q=new Set(),d={url:coldTop[2]};
  if(/*route.valid*/){
    return /*tabs{*/{...router,stack:routeTab(router.tabs,router.tab)[1]}/*}else{*/router/*}tabs*/;
  }
}
function regionFragment(event){
  if(!event.hashChange)return false;
  const depart=regionState.depart;
  if(depart?.pending===navigation.currentEntry){
    navigation.addEventListener('navigatesuccess',()=>{
      if(event.signal.aborted||regionState.depart!==depart)return;
      regionState.depart=null;
      regionState.native=true;
      try{
        history.replaceState(history.state,'',regionState.entry+new URL(event.destination.url).hash);
        if(depart.state!==undefined)navigation.updateCurrentEntry({state:depart.state});
      }finally{regionState.native=false;}
    },{once:true,signal:event.signal});
  }
  return true;
}
function regionCapture(event){
  const entry=navigation.currentEntry,state=entry.getState();
  regionState.entry=location.pathname+location.search;
  const depart=regionState.depart={key:entry.key,state};
  const {scope,router,visitState,focus,focusVisit,focusFrame,scroll,kept,...host}=state||{};
  const compatible=typeof scope==='string'&&scope.startsWith(scopeKey);
  const record={...host,scope:compatible?scope:scopeKey+crypto.randomUUID()};
  const prior=compatible&&coldPrior(router);
  const visit=(prior||coldRouter).stack.at(-1)[0];
  const path=routePath(document.activeElement),fields=path.length?{focus:path,focusVisit:visit,focusFrame:null}:{};
  /*scroll{*/fields.scroll={visit,window:[scrollX,scrollY],nodes:Array.from(r.inert||r.hidden?[]:r.querySelectorAll(regionScrollers),n=>[routePath(n),n.scrollLeft,n.scrollTop,null])};/*}else{*//*}scroll*/
  /*private{*/depart.paths={...fields};
  const allowed=path=>!path.some(k=>privateKey.test(k));
  if(!allowed(path))Object.assign(fields,{focus:[],focusVisit:null,focusFrame:null});
  /*scroll{*/fields.scroll={...fields.scroll,nodes:fields.scroll.nodes.filter(([p])=>allowed(p))};/*}else{*//*}scroll*/
  /*}else{*//*}private*/
  const restore=()=>{
    if(navigation.currentEntry===entry&&regionState.depart===depart){
      regionState.depart=null;
      navigation.updateCurrentEntry({state:state??null});
    }
  };
  event.signal.addEventListener('abort',restore,{once:true});
  try{
    if(fields.focus||fields.scroll)navigation.updateCurrentEntry({state:Object.assign(record,fields)});
    record.router=prior||coldRouter;
    navigation.updateCurrentEntry({state:record});
    depart.record=record;
    return true;
  }catch(error){
    if(!event.cancelable){restore();throw error;}
    event.preventDefault();
    restore();
    return false;
  }
}
