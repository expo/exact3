let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const os=opaque([{a:1,b:2,c:3,d:4},{c:3,a:1,b:2,d:4},{d:4,b:2,a:1,c:3},{a:1,b:2,c:3,d:4}]);
function main(){let s=0;for(let i=0;i<1000000;i++){os[i&3].c=i;s++}return s===1000000?1056768:-1}
