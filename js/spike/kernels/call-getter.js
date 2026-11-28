let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const o=opaque({get g(){return 1}});
function main(){let s=0;for(let i=0;i<1000000;i++){sink=o.g;s++}return s===1000000?1024000:-1}
