function resourceKey(v){if(!['string','number','boolean'].includes(typeof v)||typeof v==='number'&&!Number.isFinite(v))throw Error('resource each key needs a string, finite number or bool');return JSON.stringify(v);}
function gates(){
  let changed;
  do{changed=false;
    resources.forEach((f,family)=>{if(!f.entries)return;
      const old=f.members,left=new Map(old.map(i=>[resources[i].key,i])),seen=new Map();
      let next=0;
      const order=f.entries().map(([keyValue,item])=>{
        const key=resourceKey(keyValue);
        if(seen.has(key))return seen.get(key);
        let index=left.get(key);
        if(!left.delete(key)){
          while(next<resources.length&&resources[next].free!==family)next++;
          index=next++;
          resources[index]={...f,entries:null,members:null,family,key,value:f.initial()};
        }
        seen.set(key,index);
        const row=resources[index],enabled=f.gate(item),args=f.args(item),signature=JSON.stringify(args);
        if(row.enabled!==enabled||enabled&&(row.signature!==signature||forced.has(family))){
          const force=forced.has(family)||row.enabled===false;
          row.enabled=enabled;row.signature=signature;row.failed=false;row.failure=null;row.pending=enabled;
          row.active=enabled?{resource:index,request:f.request(args),forced:force}:null;changed=true;
        }
        return index;
      });
      for(const i of left.values()){resources[i]={free:family};changed=true;}
      f.members=order;
      const state=()=>JSON.stringify([f.value,f.pending,f.failed,f.failure]);
      const before=state(),rows=order.map(i=>resources[i]);
      f.value=f.each?rows.map(r=>r.value):rows[0].value;
      f.pending=rows.some(r=>r.pending);
      f.failed=rows.some(r=>r.failed);
      f.failure=rows.find(r=>r.failed)?.failure||null;
      if(before!==state())changed=true;
    });
    forced.clear();
  }while(changed);
}
