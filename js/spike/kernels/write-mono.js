const opaqueCells=[];function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
const o=opaque({a:1,b:2,c:3,d:4});let sink;
function main(){let s=0;for(let i=0;i<1000000;i++){o.a=i;sink=o;s++}return s}
