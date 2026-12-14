function prepareBrowserDialogs(){
  for(const effect of browserCommands)if(effect[0]===openBrowserDialog/*close-dialog{*/||effect[0]===closeBrowserDialog/*}else{*//*}close-dialog*/){
    const id=effect[1],node=/*scoped-dialog{*/effect[2]?r.getRootNode().getElementById(id):/*}else{*//*}scoped-dialog*/r.querySelector('#'+CSS.escape(id));
    if(!node||typeof node.showModal!=='function'/*scoped-dialog{*/||effect[2]&&(!(node instanceof HTMLDialogElement)||!node.isConnected||!r.contains(node)||/*close-dialog{*/effect[0]===openBrowserDialog&&/*}else{*//*}close-dialog*/node.open||node.matches(':popover-open'))/*}else{*//*}scoped-dialog*/)throw Error(/*close-dialog{*/(effect[0]===closeBrowserDialog?'close':'showModal')+' target '+/*}else{*/'showModal target '+/*}close-dialog*/id+' needs a live dialog');
    effect[1]=node;
  }
}
/*close-dialog{*/function closeBrowserDialog(node){
  if(r.contains(node)&&node.open)node.close();
}
/*}else{*//*}close-dialog*/function openBrowserDialog(node){
  if(r.contains(node)&&!node.open)node.showModal();
}
