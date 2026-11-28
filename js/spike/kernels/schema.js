const validators=[x=>x,x=>x,x=>x,x=>x];let sink;
function main(){let s=0;for(let i=0;i<10000;i++){
  const leaf={a:1,b:2,c:3,d:4};
  const middle={a:leaf,b:leaf,c:leaf,d:leaf};
  const root={a:middle,b:middle,c:middle,d:middle};
  for(const level of [leaf,middle,root])for(let k=0;k<4;k++)sink=validators[k](level[['a','b','c','d'][k]]);
  sink={a:leaf.a,b:leaf.b,c:leaf.c,d:leaf.d};s++
}return s}
