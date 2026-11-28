let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const xs=opaque(new Array(1000).fill(1)); let it=xs.values();
function main(){let s=0;for(let i=0;i<1000000;i++){let r=it.next();if(r.done){it=xs.values();r=it.next()}sink=r;s++}return s===1000000?1105920:-1}
