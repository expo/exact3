const opaqueCells=[];function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
const it=opaque(function*(){let n=0;for(;;)yield ++n})();let sink;
function main(){let s=0;for(let i=0;i<10000;i++){
  sink=it.next();const a=()=>1,b=()=>1,c=()=>1;
  sink=a();sink=a();sink=b();sink=b();sink=c();sink=c();s++
}return s}
