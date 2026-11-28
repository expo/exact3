let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const f=opaque(function(a,b,c){return c});
function main(){let s=0;for(let i=0;i<1000000;i++){sink=f(0,0,1);s++}return s===1000000?999424:-1}
