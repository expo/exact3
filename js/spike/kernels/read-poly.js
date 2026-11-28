const opaqueCells=[];function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
const a=opaque({x:1,b:2,c:3,d:4}),b=opaque({b:2,x:1,c:3,d:4}),c=opaque({b:2,c:3,x:1,d:4});let sink;
function main(){let s=0;for(let i=0;i<1000000;i++){sink=a.x;sink=b.x;sink=c.x;s++}return s}
