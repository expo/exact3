/*tabs{*/function routeShape(value){return Object.defineProperties(value,{stack:{get(){return routeTab(this.tabs,this.tab)?.[1]||[];},set(v){routeTab(this.tabs,this.tab)[1]=v;},enumerable:true},0:{get(){return this.tab;}},1:{get(){return this.tabs;}},2:{get(){return this.next;}}});}
const routeTabIndex=Object.create(null);for(let i=0,n=0;i<routeRows.length;i++)if(!routeRows[i].notfound&&routeRows[i].parent===null)routeTabIndex[routeRows[i].name]=n++;
const routeTab=(t,k)=>{const i=routeTabIndex[k];return i!==undefined&&t[i]?.[0]===k?t[i]:t.find(x=>x[0]===k);};
/*}else{*/const routeRoot=/*fallback.root*/;/*}tabs*/
const routeTop=()=>nav.stack.at(-1);
function routeMove(op,live,raw,d,arrival){
  /*continuation{*//*}else{*//*route-scroll{*/d||(fresh=0);/*}else{*//*}route-scroll*//*}continuation*/routeCapture();
  const out=/*tabs{*/routeShape({tabs:live.tabs.map(t=>[...t]),tab:live.tab,next:live.next})/*}else{*/{...live}/*}tabs*/;
  /*saved-router{*/out.next=Math.max(live.next,nav.next);/*}else{*//*}saved-router*/
  const mint=(row,url/*visit-params{*/,params/*}else{*//*}visit-params*//*tabs{*/,tab=out.tab/*}else{*//*}tabs*/,frag=''/*redo{*/,id=out.next++/*}else{*//*}redo*/)=>[/*redo{*/id/*}else{*/out.next++/*}redo*/,row.name,url,/*tabs{*/tab/*}else{*/routeRoot.name/*}tabs*/,/*path-params{*/paramNames.map(n=>params?.[n]||'')/*}else{*/[]/*}path-params*/,frag];
  /*redo{*/if(arrival){
    /*other-tabs{*/const tab=routeTab(out.tabs,arrival.tab);if(tab)out.tab=tab[0];/*}else{*//*}other-tabs*/
    const saved=arrival.stack,stack=out.stack,top=saved.at(-1),id=top?.[0],index=stack.findLastIndex(e=>e[0]===id);
    if(index>=0&&stack[index][2]===raw){out.stack=stack.slice(0,index+1);return out;}
    if(id!=null&&index<0&&saved.length===stack.length+1&&current().scope===routeScope&&top[2]===raw
      &&stack.every((e,i)=>{const v=saved[i];return v?.[0]===e[0]&&v?.[2]===e[2];})
      /*other-tabs{*/&&!out.tabs.some(([,rows])=>rows.some(visit=>visit[0]===id))/*}else{*//*}other-tabs*/)
      {d??=routeURL(raw);out.stack=[...stack,mint(d.row,d.url/*visit-params{*/,d.params/*}else{*//*}visit-params*//*tabs{*/,out.tab/*}else{*//*}tabs*/,d.fragment||'',id)];out.next=Math.max(out.next,id+1);/*owner-kept{*/keptLoad(id);/*}else{*//*}owner-kept*/return out;}
  }
  /*}else{*/if(arrival){
    const id=arrival.stack.at(-1)?.[0],index=out.stack.findLastIndex(e=>e[0]===id&&e[2]===raw);
    if(index>=0){out.stack=out.stack.slice(0,index+1);return out;}
  }/*}redo*/
  /*tabs{*/
  /*select{*/if(op==='select'){const tab=routeTab(out.tabs,raw);if(!tab)throw Error('select needs a declared tab');if(out.tab===raw)tab[1]=tab[1].slice(0,1);out.tab=raw;return out;}/*}else{*//*}select*/
  /*back{*/if(op==='back'){out.stack=out.stack.slice(0,Math.max(1,out.stack.length-1));return out;}/*}else{*//*}back*/
  /*}else{*//*}tabs*//*modal{*/if(op==='dismiss'){let cut=Math.max(1,out.stack.length-1);for(let i=out.stack.length-1;i>0;i--){const pr=routeRows.find(r=>r.name===out.stack[i][1])?.presentation;if(pr==='sheet'||pr==='fullscreen'||(pr==='modalOnCompact'&&typeof matchMedia==='function'&&matchMedia('(max-width:599px)').matches)){cut=i;break;}}out.stack=out.stack.slice(0,cut);return out;}/*}else{*//*}modal*/d??=routeURL(raw);/*guards{*/if(typeof routeAdmit==='function')d=routeAdmit(d);/*}else{*//*}guards*/
  /*tabs{*//*reset{*/if(op==='reset'){out.tabs=[];/*auth-fence{*/routeAuthGen=String(Number(routeAuthGen)+1);try{sessionStorage.setItem('exact:ag:'+scopeKey,routeAuthGen);}catch{}/*}else{*//*}auth-fence*/}/*}else{*//*}reset*//*}else{*//*reset{*/if(op==='reset'){out.stack=[];/*auth-fence{*/routeAuthGen=String(Number(routeAuthGen)+1);try{sessionStorage.setItem('exact:ag:'+scopeKey,routeAuthGen);}catch{}/*}else{*//*}auth-fence*/}/*}else{*//*}reset*//*}tabs*/
  /*tabs{*/if(!out.tabs.length)for(const row of routeRows.filter(r=>!r.notfound&&r.parent===null)){/*visit-params{*/const selected=d.row===row;/*}else{*/const url=d.row===row?d.url:routePathname(row);/*}visit-params*/out.tabs.push([row.name,[mint(row,/*visit-params{*/selected?d.url:routePathname(row),selected?d.params:null/*}else{*/url/*}visit-params*/,row.name,d.row===row?d.fragment||'':'')]]);}/*}else{*//*}tabs*/
  const stack=out.stack,found=op==='go'?stack.findLastIndex(e=>e[2]===d.url):-1;
  /*other-tabs{*/if(op==='go'&&found<0){let r=d.row;while(r.parent!==null)r=routeRows[r.parent];const own=r.name!==out.tab&&routeTab(out.tabs,r.name),tab=own?.[1]?.at(-1)?.[2]===d.url?own:out.tabs.find(t=>t[0]!==out.tab&&t[1].at(-1)?.[2]===d.url);if(tab){out.tab=tab[0];return out;}}/*}else{*//*}other-tabs*/
  if(op==='open'/*empty-stack{*/||!stack.length/*}else{*//*}empty-stack*//*reset{*/||op==='reset'/*}else{*//*}reset*/){
    const chain=/*tab-contexts{*/d.ctx?[d,d.ctx]:/*}else{*//*}tab-contexts*/[d];
    /*tab-contexts{*/if(!d.ctx)/*}else{*//*}tab-contexts*/for(let row=/*fallback{*/d.row.notfound?/*}else{*//*}fallback*/
      /*tabs{*//*fallback{*//*fallback.root*/:/*}else{*//*}fallback*/
      /*}else{*//*fallback{*/routeRoot:/*}else{*//*}fallback*//*}tabs*/routeRows[d.row.parent];row;row=routeRows[row.parent])
      chain.push(/*ancestor{*/routeAncestor(row,d.params)/*}else{*/{row,/*visit-params{*/params:Object.create(null),/*}else{*//*}visit-params*/url:routePathname(row)}/*}ancestor*/);
    /*tabs{*/chain.reverse();if(op==='open'/*reset{*/||op==='reset'/*}else{*//*}reset*/)out.tab=chain[0].row.name;const previous=out.stack;/*}else{*//*}tabs*/
    out.stack=chain/*tabs{*//*}else{*/.reverse()/*}tabs*/.map(({row,/*visit-params{*/params,/*}else{*//*}visit-params*/url,fragment},i)=>
      /*tabs{*/previous/*}else{*/stack/*}tabs*/[i]?.[2]===url?/*tabs{*/previous/*}else{*/stack/*}tabs*/[i]:mint(row,url/*visit-params{*/,params/*}else{*//*}visit-params*//*tabs{*/,out.tab/*}else{*//*}tabs*/,fragment||''));
  }
  /*replace{*/else if(op==='replace'){
    const last=stack.length-1,old=stack[last];
    if(last===0&&old[1]!==d.row.name)throw Error('replace cannot change the root route');
    const np=/*path-params{*/paramNames.map(n=>d.params[n]||'')/*}else{*/[]/*}path-params*/;
    const same=old[1]===d.row.name&&np.every((v,i)=>v===old[4][i])/*id-queries{*/&&identityQueries.every(k=>(new URLSearchParams(old[2].split('?')[1]||'').get(k)||'')===(new URLSearchParams(d.url.split('?')[1]||'').get(k)||''))/*}else{*//*}id-queries*/;
    out.stack=stack.slice();out.stack[last]=[same?old[0]:out.next++,d.row.name,d.url,old[3],np,d.fragment||''];
  }/*}else{*//*}replace*/
  else if(found>=0)out.stack=stack.slice(0,found+1);
  else if(stack.at(-1)[2]!==d.url)/*owner-kept{*/{
    const visit=mint(d.row,d.url/*visit-params{*/,d.params/*}else{*//*}visit-params*//*tabs{*/,out.tab/*}else{*//*}tabs*/,d.fragment||''),saved=arrival?.stack.at(-1);
    if(saved?.[2]===raw&&current().scope===routeScope)keptLoad(visit[0],saved[0]);
    out.stack=[...stack,visit];
  }/*}else{*/out.stack=[...stack,mint(d.row,d.url/*visit-params{*/,d.params/*}else{*//*}visit-params*//*tabs{*/,out.tab/*}else{*//*}tabs*/,d.fragment||'')];/*}owner-kept*/
  return out;}
/*ancestor{*/function routeAncestor(row,leaf){
  const params=Object.create(null);
  const url='/'+(row.spell||row.parts).map(p=>{
    if(!p.startsWith(':'))return p;
    const name=p.slice(1);
    return urlEncode(params[name]=leaf[name]);
  }).join('/');
  return {row,params,url};
}/*}else{*//*}ancestor*/
/*development{*/let routeEntry;/*}else{*//*}development*/
/*tabs{*/let nav=routeShape({tabs:[],tab:'',next:0});/*}else{*/let nav={stack:[],next:0};/*}tabs*/
let published,traversing,publishing=0/*native-pop{*/,entry,pending;const requests=new Map()/*}else{*//*}native-pop*/;
let record,writing/*route-scroll{*/,foreign/*}else{*//*}route-scroll*//*continuation{*//*}else{*//*route-scroll{*/,fresh={}/*}else{*//*}route-scroll*//*}continuation*/;
/*continuation{*/const regionDepart=new Map();/*}else{*//*}continuation*/typeof navigation<'u'||(globalThis.navigation={currentEntry:{key:'0',index:0,getState:()=>history.state},entries(){return[this.currentEntry]},updateCurrentEntry(o){history.replaceState(o.state,'')},addEventListener(t,f){t=='currententrychange'&&addEventListener('popstate',()=>f({navigationType:'traverse'}))},removeEventListener(){},traverseTo(){}});const historyEntry=()=>navigation.currentEntry,current=()=>record??=readRecord();
function readRecord(){
  const state=/*continuation{*/!published&&regionState.depart?regionState.depart.state:(historyEntry().getState()||regionDepart.get(historyEntry().key))/*}else{*/historyEntry().getState()/*}continuation*/;
  if(!state)return /*continuation{*/{}/*}else{*//*route-scroll{*/state===void 0&&fresh||{}/*}else{*/{}/*}route-scroll*//*}continuation*/;
  if(typeof state.scope==='string'&&state.scope.startsWith(scopeKey))return state;
  /*route-scroll{*/if(!published&&!location.hash)foreign=true;/*}else{*//*}route-scroll*/
  const {scope,router,visitState,focus,focusVisit,focusFrame,scroll,kept,...host}=state;
  return host;
}
/*auth-fence{*/let routeAuthGen=(()=>{try{return sessionStorage.getItem('exact:ag:'+scopeKey)||'0';}catch{return '0';}})();/*}else{*//*}auth-fence*/
function writeRecord(fields){
  const old=published?record=readRecord():current(),state={/*startup{*/scope:routeScope,router:published,/*}else{*//*cold-continuation{*/scope:routeScope,/*}else{*//*}cold-continuation*//*}startup*/...old,...fields/*auth-fence{*/,authGen:routeAuthGen/*}else{*//*}auth-fence*/};
  /*owner-kept{*//*startup{*/state.kept??=keptCopy();/*}else{*//*}startup*//*}else{*//*}owner-kept*/
  /*owner-kept{*//*}else{*/delete state.kept;/*}owner-kept*/delete state.visitState;
  writing=true;
  try{navigation.updateCurrentEntry({state});if(record===old)record=state;}finally{writing=false;}
}
/*startup{*/let routeScope;const routeAddress=()=>location.pathname+location.search;/*}else{*/const start=current(),routeScope=start.scope||scopeKey+crypto.randomUUID(),routeAddress=()=>location.pathname+location.search;/*}startup*/
function stamp(url,push){
  if(url){history[push?'pushState':'replaceState'](null,'',/*startup{*//*continuation{*/url+(!published||traversing===true?location.hash:'')/*}else{*/published?url:url+location.hash/*}continuation*//*}else{*//*continuation{*/url+(traversing===true?location.hash:'')/*}else{*/published?url:url+location.hash/*}continuation*//*}startup*/);record=null;}
  else if(routeTop()[2]!==routeAddress())return;
  /*stamp-skip{*/if(!url&&published&&current().router===nav/*owner-kept{*/&&!keptVersion/*}else{*//*}owner-kept*/)return;
  /*}else{*//*}stamp-skip*//*owner-kept{*/const router=nav,version=keptVersion,kept=keptCopy();/*}else{*//*}owner-kept*/
  writeRecord({scope:routeScope,router:nav/*owner-kept{*/,kept/*}else{*//*}owner-kept*/});
  /*owner-kept{*/if(keptVersion===version){
    keptVersion=0;
    if(nav===router)for(const id in keptRows){
      /*kept-prune{*/$work.keptExamined=($work.keptExamined||0)+1;/*}else{*//*}kept-prune*/
      if(!(id in kept))delete keptRows[id];
    }
  }/*}else{*//*}owner-kept*/
  /*development{*/routeRetire(nav);
  /*}else{*//*}development*/}
/*startup{*/function routeOpen(){const start=current();routeScope=start.scope||scopeKey+crypto.randomUUID();/*}else{*//*}startup*/try{
  const d=routeURL(/*continuation{*/regionState.entry||location.pathname+location.search/*}else{*/routeAddress()/*}continuation*/,true),router=start.router;
  /*development{*/routeEntry={status:d.row.notfound?404:200,url:d.url};/*}else{*//*}development*/
  if(router?.stack.at(-1)[2]===d.url/*auth-fence{*/&&(start.authGen===undefined||start.authGen===routeAuthGen)/*}else{*//*}auth-fence*/)nav=/*tabs{*/routeShape(router)/*}else{*/router/*}tabs*/;
  /*redo{*/if(start.scope){
    const at=historyEntry().index;
    for(const entry of navigation.entries()){
      const state=entry.index===at?start:entry.getState();
      /*fixed-root{*/const next=state?.router?.next;if(state?.scope===routeScope&&next>nav.next)nav.next=next;
      /*}else{*/if(state?.scope===routeScope&&state.router?.next>nav.next){nav.next=state.router.next;}/*}fixed-root*/
    }
  }
  /*}else{*//*}redo*/if(!nav.stack.length)nav=routeMove('open',nav,d.url,d);
}catch(refusal){
  /*development{*/r.routeCheck={entry:{status:refusal.reason==='UnknownRoute'?404:400,refusal}};/*}else{*//*}development*/
  /*continuation{*/throw refusal;/*}else{*/r.textContent=JSON.stringify(refusal);return/*startup{*/ true/*}else{*//*}startup*/;/*}continuation*/
}
/*development{*//*startup{*/r.routeCheck.entry=routeEntry;/*}else{*//*}startup*//*}else{*//*}development*/
/*owner-kept{*//*startup{*/keptOpen(start);/*}else{*//*}startup*//*}else{*//*}owner-kept*/
/*startup{*/}/*}else{*//*}startup*/
function routeFocus(){document.activeElement?.blur();}
function routePath(node){const path=[];for(;node&&node!==r;node=node.parentElement){if(!node.dataset?.k)return [];path.unshift(node.dataset.k);}return path;}
function routeNode(path/*frame-record{*/,visit,frame/*}else{*//*}frame-record*//*split-scroll-reader{*/,skipHidden/*}else{*//*}split-scroll-reader*//*scroll-index{*/,index/*}else{*//*}scroll-index*/){let node=r;for(let key of path||[]){/*visit-frame{*/if(frame!==null&&visit!==undefined&&visit!==routeTop()[0]){const match=/^(n\d+)(\[.*\])$/.exec(key);if(match){const pairs=JSON.parse(match[2]),pair=pairs.find(p=>p[0]===frame&&p[1]===visit+':0');if(pair)pair[1]=routeTop()[0]+':0';key=match[1]+JSON.stringify(pairs);}}/*}else{*//*}visit-frame*//*scroll-index{*/if(node&&index){const keys=index.get(node)||new Map(Array.from(node.children,n=>[n.dataset.k,n]).reverse());index.set(node,keys);node=keys.get(key);}else /*}else{*//*}scroll-index*/node=node&&Array.from(node.children).find(n=>n.dataset.k===key);/*split-scroll-reader{*/if(skipHidden&&node&&(node===skipHidden||(!routeSplitShown||node!==routeSplitPane)&&node.dataset.routeTop==='false'))return false;/*}else{*//*}split-scroll-reader*/}return path?.length?node:null;}
/*visit-frame{*/function routeOwner(node){for(;node&&node!==r;node=node.parentElement){const frame=node.getAttribute('data-route-frame');if(frame)return JSON.parse(frame).at(-1)?.[0]??null;}return null;}/*}else{*//*frame-record{*/const routeOwner=()=>null;/*}else{*//*}frame-record*//*}visit-frame*/
const routeVisible=node=>node&&!node.disabled&&!node.closest('[inert],[hidden],[aria-hidden=true]')&&node.getClientRects().length&&getComputedStyle(node).visibility==='visible';
