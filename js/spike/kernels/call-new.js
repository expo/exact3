let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
class C{constructor(){}} const K=opaque(C);
function main(){let s=0;for(let i=0;i<1000000;i++){sink=new K();s++}return s===1000000?1089536:-1}
