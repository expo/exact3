function controlRead(n){return {value:n.value}}
function controlRepair(n){
  if(/*control.replay*//*control.guard*/!n.composing/*control.hold*/&&n.value!==n.model){n._heard=undefined;/*control.repaint*//*control.write*/}
}
function controlPublish(n,value){/*control.work*/n.model=value;controlRepair(n);}
function controlRun(n,e,run,p){
  /*control.gone*/
  /*control.plain*/
  /*control.blocked*/
  /*control.resume*/
  /*control.heard*/
  try{return run(p?{target:p,stopPropagation:()=>e?.stopPropagation?.()}:e)}
  finally{/*control.live*/controlRepair(n);}
}
function controlEditor(n){
  /*control.ime*/
  n.oninput=e=>{
    /*control.observed*/
    if(n.composing&&!e.isComposing)return finish(e);
    const p=controlRead(n),end=n._heard;if(!n.composing)n._heard=undefined;
    if(end!==p.value)return controlRun(n,e,n._input,p);
  };
  n.addEventListener('compositionstart',()=>{n.composing=true;/*control.start*/n._heard=/*control.initial*/;});
  function finish(e){
    if(!n.composing/*control.retired*/)return;
    /*control.end*/const value=n.value;if(n._input&&n._heard!==value)controlRun(n,e,n._input,{value});
    n.composing=false;controlRepair(n);n._heard=n.value;
  }
  n.addEventListener('compositionend',finish);
  n.addEventListener('focusout',e=>{if(!document.hidden)finish(e);});
}
/*control.release*/
