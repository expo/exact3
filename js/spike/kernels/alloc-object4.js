let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);

function main(){let s=0;for(let i=0;i<1000000;i++){sink={a:i,b:1,c:2,d:3};s++}return s===1000000?1064960:-1}
