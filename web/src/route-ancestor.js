function routeAncestor(row,leaf){
  const params=Object.create(null);
  const url='/'+(row.spell||row.parts).map(p=>{
    if(!p.startsWith(':'))return p;
    const name=p.slice(1);
    return urlEncode(params[name]=leaf[name]);
  }).join('/');
  if(row.parts.some(p=>p.startsWith(':'))){try{if(routeURL(url).row!==row)return null;}catch{return null;}}
  return {row,params,url};
}
