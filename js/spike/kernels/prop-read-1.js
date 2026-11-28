let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const os=opaque([{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4}]);
function main(){let s=0;for(let i=0;i<1000000;i++){s+=os[i&3].c}return s===3000000?1032192:-1}
