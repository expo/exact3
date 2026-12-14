function routeArrive(visit){
  /*native-pop{*/entry/*}else{*/const entry/*}native-pop*/=historyEntry();
  requestAnimationFrame(()=>{
    const active=/*embed{*/r.getRootNode()/*}else{*/document/*}embed*/.activeElement;
    if(routeTop()!==visit||historyEntry()!==/*native-pop{*/entry/*}else{*/entry/*}native-pop*/||active?.isConnected&&!active.matches('body,[inert],[inert] */*arrival.cover*/')/*arrival.overlay*/)return;
    const pane=/*arrival.pane*/;
    const heading=pane?.querySelector(':scope>header :is(h1,h2,h3,h4,h5,h6,[role=heading])');
    const node=routeVisible(heading)?heading:pane;
    if(routeVisible(node)){
      if(!node.hasAttribute('tabindex'))node.tabIndex=-1;
      node.focus({preventScroll:true});
    }
  });
}
