let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);

function main(){let s=0;for(let i=0;i<1000000;i++){const a=[i,1,2,3];a[i&3]=a[(i+1)&3];s+=a[i&3]}return s===125001750000?1073152:-1}
