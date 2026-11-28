let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const it=opaque(function*(){for(;;)yield 1})();
function main(){let s=0;for(let i=0;i<1000000;i++){sink=it.next().value;s++}return s===1000000?1097728:-1}
