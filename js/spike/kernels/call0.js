const opaqueCells=[];function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
const f=opaque(function(){return 1});let sink;
function main(){let s=0;for(let i=0;i<1000000;i++){sink=f();s++}return s}
