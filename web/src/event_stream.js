// The request book owns the reader. A callback can retire it even in the
// middle of a network read, so recheck ownership before consuming each line.
async function startEvents(entry,spec){
  const {resource,request}=entry, controller=entry.controller??=new AbortController();
  const current=()=>!hidden&&entry.status==='Pending'&&resources[resource].active===entry;
  let timeout,expired=false,reader,failure=null;
  function arm(){
    clearTimeout(timeout);
    timeout=setTimeout(()=>{expired=true;controller.abort();},spec.idle);
  }
  function publish(body){
    if(current()&&turn(body)!=='Accepted')throw Error('Stream turn refused');
  }
  try {
    arm();
    const headers=new Headers(request.headers);
    headers.set('Accept','text/event-stream');
    const response=await fetch(request.url,{method:'GET',headers,signal:controller.signal,
      cache:'no-store',credentials:'omit',redirect:'error'});
    clearTimeout(timeout);
    if(!current())return;
    controller.signal.throwIfAborted();
    if(response.status!==200||!response.body||
        response.headers.get('content-type')?.split(';')[0].trim().toLowerCase()!=='text/event-stream'){
      throw Error('Expected HTTP 200 text/event-stream');
    }
    reader=response.body.getReader();
    if(spec.open)publish(spec.open);
    const line=new Uint8Array(65536),decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
    let data=[],size=0,total=0,skipLF=false,first=true,events=0,bytes=0;
    arm();
    while(current()){
      const chunk=await reader.read();
      if(!current())return;
      controller.signal.throwIfAborted();
      if(chunk.done)break;
      if(!chunk.value.length)continue;
      clearTimeout(timeout);
      for(const byte of chunk.value){
        if(events>=32||bytes>=65536){
          events=bytes=0;
          await new Promise(resolve=>setTimeout(resolve,0));
          if(!current())return;
        }
        bytes++;
        if(skipLF){
          skipLF=false;
          if(byte===10){if(total&&++total>line.length)throw Error('Event exceeds 64 KiB');continue;}
        }
        if(++total>line.length)throw Error('Event exceeds 64 KiB');
        if(byte!==10&&byte!==13){line[size++]=byte;continue;}
        skipLF=byte===13;
        let text=decoder.decode(line.subarray(0,size));
        size=0;
        if(first){first=false;if(text.charCodeAt(0)===65279)text=text.slice(1);}
        if(text===''){
          total=0;
          if(!data.length)continue;
          const value=resources[resource].decode(JSON.parse(data.join('\n')));
          data=[];
          publish(()=>{
            const row=resources[resource];
            row.value=value;
            row.pending=false;
            spec.event();
          });
          if(!current())return;
          events++;
        }else if(text==='data')data.push('');
        else if(text.startsWith('data:'))data.push(text.slice(text[5]===' '?6:5));
      }
      arm();
    }
  }catch(error){
    failure=expired?['timeout','Stream idle','']:['error',error.message,''];
  }finally{
    clearTimeout(timeout);
    controller.abort();
    reader?.releaseLock();
    book.delete(entry.capability);
    if(current()){
      const finish=why=>{
        const row=resources[resource];
        row.active=null;
        row.pending=false;
        row.failed=!!why;
        row.failure=why;
      };
      entry.status='Consumed';
      if(turn(()=>{finish(failure);spec.end?.();})==='CommitRefused'){
        turn(()=>finish(['error','Stream end action refused','']));
      }
    }
  }
}
