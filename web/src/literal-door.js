function regionFallback({signal,destination:{url}},error){
  if(!signal.aborted){
    regionState.native=true;
    try{
      if(location.href===url)location.reload();
      else location.replace(url);
    }finally{regionState.native=false;}
  }
  throw error;
}
