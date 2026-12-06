function windowPatchBand(state,rows,keys){
  const {rail,slots,first,end,observer}=state;
  const last=Math.min(rows.length,state.rows?end:slots.size);
  const wanted=Array.from({length:Math.max(0,last-first)},(_,i)=>first+i);
  const pinned=state.pins?.length;
  for(const [i,slot]of slots){
    const index=keys.get(slot.dataset.k.slice(2));
    if(index===undefined)windowRemoveSlot(state,i,slot);
    else if(pinned&&(i<first||i>=end)&&(index<first||index>=last))wanted.push(index);
  }
  if(pinned)wanted.sort((a,b)=>a-b);
  const before=observer&&new Set(slots.values());
  patch(rail,wanted.map(i=>windowSlot(state,i)));
  slots.clear();
  wanted.forEach((i,j)=>{
    const slot=rail.children[j];
    slots.set(i,slot);
    if(before&&!before.delete(slot))observer.observe(slot);
  });
  if(before)for(const slot of before)observer.unobserve(slot);
}
function windowPatchItem(slot,row){
  /*control.patch-resolve*/if(slot._windowItem===row)return;
  patch(slot,[row]);
  slot._windowItem=row;
}
