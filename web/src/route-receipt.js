if(published&&changed&&/*tabs{*//*tab-focus{*/!tabChanged&&traversing!==true&&/*}else{*/traversing!==true&&(tabChanged||/*}tab-focus*//*}else{*/traversing!==true&&/*}tabs*/now.length>=old.length&&(prev[0]!==top[0]||prev[2].split('?')[0]!==url.split('?')[0])/*tabs{*//*tab-focus{*//*}else{*/)/*}tab-focus*//*}else{*//*}tabs*/)routeArrive(top);
published=nav;}finally{publishing--;}
}
/*route-delivery{*//*route-gates{*/function routeGates(){
  /*platform-gates{*/platformReplay();/*}else{*//*}platform-gates*/
  /*gate-sweep{*/let passes=0,changed;do{changed=false;/*}else{*//*}gate-sweep*/
  for(const [index,row]of resources.entries()){
    /*world-gates{*/if(row.world)continue;/*}else{*//*}world-gates*/
    /*platform-gates{*/if(row.platform){
      /*gate-sweep{*/const before=row.enabled;/*}else{*//*}gate-sweep*/
      platformGate(row,forced.has(index));
      /*gate-sweep{*/if(before!==row.enabled||forced.has(index))changed=true;/*}else{*//*}gate-sweep*/
      continue;
    }/*}else{*//*}platform-gates*/
    /*page-gates{*/if(row.pageLimit||row.inputs){
      const moved=row.pageLimit?pageGate(row,index):pageScalarGate(row,index,forced.delete(index));
      /*gate-sweep{*/if(moved)changed=true;/*}else{*//*}gate-sweep*/
      continue;
    }/*}else{*//*}page-gates*/
    if(forced.has(index))row.force=true;
    const enabled=row.gate(),identity=enabled?JSON.stringify(row.request()):null;
    /*gate-sweep{*/if(enabled!==row.enabled||enabled&&(identity!==row.identity||row.force))changed=true;/*}else{*//*}gate-sweep*/
    if(!enabled){row.pending=false;row.failed=false;row.failure=null;row.active=null;}
    else if(identity!==row.identity||row.force){
      row.pending=true;row.failed=false;row.failure=null;
      row.active={resource:index,request:row.request(),forced:!!row.force||row.enabled===false};
      row.force=false;
    }
    row.identity=identity;row.enabled=enabled;
  }
  forced.clear();
  /*gate-sweep{*/if(changed&&++passes>resources.length)throw Error('resource gate cycle');}while(changed);/*}else{*//*}gate-sweep*/
}/*}else{*/function routeGates(){forced.clear();}/*}route-gates*//*}else{*//*}route-delivery*/
/*native-pop{*/function routePop({key}){
  const request=pending={key,visit:routeTop()};requests.set(key,request);
  const release=()=>{if(pending===request)pending=null;if(requests.get(key)===request)requests.delete(key);};
  try{
    const result=navigation.traverseTo(key);
    if(result?.committed)result.committed.catch(release);else release();
    (result?.finished??result)?.catch?.(()=>{});
  }catch{release();}
}/*}else{*//*}native-pop*/
/*continuation{*/regionListen(navigation,'currententrychange',/*}else{*/navigation.addEventListener('currententrychange',/*}continuation*/({navigationType/*native-pop{*/,from/*}else{*//*}native-pop*/})=>{
  if(writing){writing=false;return;}
  /*private-rows{*/const prior=record;/*}else{*//*}private-rows*/
  record=null;
  /*startup{*/if(adoption)return;/*}else{*//*}startup*/
/*private-rows{*/if(!navigationType||navigationType==='replace'){
    const key=historyEntry().key;
    if(captures.has(key)&&(!navigationType||!prior||
      pathFields.some(k=>JSON.stringify(prior[k])!==JSON.stringify(current()[k]))))captures.delete(key);
  }
/*}else{*//*}private-rows*/  if(navigationType!=='traverse'){
    /*native-pop{*/if(!publishing&&navigationType)pending=null;/*}else{*//*}native-pop*/
    return;
  }
/*continuation{*/  /*route-scroll{*/let previous;/*}else{*//*}route-scroll*/
/*}else{*//*}continuation*/  /*native-pop{*/const key=historyEntry().key,request=requests.get(key),active=request===pending;
  if(request){
    requests.delete(key);if(active)pending=null;
    const top=routeTop(),target=active&&top!==request.visit&&routeTarget(top);
    if(target){routePop(target);return;}
    const url=top[2]!==routeAddress()&&top[2];
    if(url&&!active){
      publishing++;
      try{stamp(url,/*tabs{*/nav.tabs.some(([,stack])=>stack.some(e=>e===request.visit))/*}else{*/nav.stack.some(e=>e===request.visit)/*}tabs*/);}
      finally{publishing--;}
      if(from===entry)entry=historyEntry();
      return;
    }
    stamp(url);
  }else/*}else{*//*}native-pop*/{/*native-pop{*/requests.clear();pending=null;/*}else{*//*}native-pop*/
/*continuation{*/    /*route-scroll{*/previous=routeTop();/*}else{*//*}route-scroll*/
/*}else{*//*}continuation*/    /*tx-split{*/const txRaw=routeAddress(),txTarget=routeURL(txRaw).row.name;
    const txCommit=()=>{traversing=true;try{turn(()=>{nav=routeMove('go',nav,routeAddress(),undefined,current().router);});}finally{traversing=false;}routeRestore();};
    if(regionViews.has(txTarget)){txCommit();}else{const txSeq=++regionNavSeq;regionLoad(txTarget).then(()=>{if(txSeq===regionNavSeq&&!hidden)txCommit();},()=>{if(txSeq===regionNavSeq&&!hidden)location.reload();});}return;/*}else{*/traversing=true;/*auth-fence{*/let fenced=false;/*}else{*//*}auth-fence*/
    try{turn(()=>{
      /*auth-fence{*/const curRec=current();fenced=typeof curRec.authGen!=='string'||curRec.authGen!==routeAuthGen;if(fenced){nav=routeMove('open',typeof routeShape==='function'?routeShape({tabs:[],tab:'',next:nav.next}):{stack:[],next:nav.next},routeAddress());return;}/*}else{*//*}auth-fence*//*continuation{*/const raw=routeAddress(),arrival=current().router,d=arrival?.stack?.at(-1)?.[2]===raw?undefined:routeURL(raw,true);
      nav=routeMove('go',nav,d?.url??raw,d,d?.redirected?undefined:arrival);
      /*}else{*/nav=routeMove('go',nav,routeAddress(),undefined,current().router);/*}continuation*/
    });}finally{traversing=false;}
    /*auth-fence{*/if(fenced)return;/*}else{*//*}auth-fence*//*}tx-split*/
  }
  routeRestore(/*continuation{*//*route-scroll{*/undefined,previous===routeTop()/*}else{*//*}route-scroll*//*}else{*//*}continuation*/);
});
addEventListener('pageshow',({persisted})=>{
  if(persisted){record=null;/*startup{*/if(adoption)return;/*}else{*//*}startup*//*native-pop{*/pending=null;requests.clear();/*}else{*//*}native-pop*//*auth-fence{*/routeFencePoll();/*}else{*//*}auth-fence*//*route-scroll{*/routeScrollRestore(true);/*}else{*//*}route-scroll*/}
});
