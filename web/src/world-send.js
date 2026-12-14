function gameSend(name,[topic,value]){
  const state=[...gameHandles.values()].find(m=>m.name===name);
  if(!state?.ready){gameStatus(name,false,'The world is not ready');return;}
  try{Promise.resolve(state.handle.send(topic,value)).catch(state.refused);}
  catch(error){state.refused(error);}
}
