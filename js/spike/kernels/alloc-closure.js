let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);

function main(){let s=0;for(let i=0;i<1000000;i++){sink=()=>i;s++}return s===1000000?1081344:-1}
