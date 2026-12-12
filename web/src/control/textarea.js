function writeTextarea(n,value){
  const old=n.value;
  if(old===value)return;
  if(n!==n.ownerDocument?.activeElement||!old||(n.localName!=='textarea'&&!/^(text|search|url|tel|password)$/.test(n.type))||typeof n.setRangeText!=='function'){n.value=value;return;}
  if(n.localName==='input')value=value.replace(/[\r\n]/g,'');
  const common=Math.min(old.length,value.length);
  let prefix=0,suffix=0;
  while(prefix<common&&old[prefix]===value[prefix])prefix++;
  while(suffix<common-prefix&&old[old.length-1-suffix]===value[value.length-1-suffix])suffix++;
  const end=old.length-suffix,text=value.slice(prefix,value.length-suffix);
  const {selectionStart,selectionEnd,selectionDirection}=n;
  const carry=p=>p<=prefix?p:p>=end?p+text.length-(end-prefix):prefix+text.length;
  n.setRangeText(text,prefix,end,'preserve');
  n.setSelectionRange(carry(selectionStart),carry(selectionEnd),selectionDirection);
}
