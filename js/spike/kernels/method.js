const opaqueCells=[];function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
class C{m(){return 1}}const o=opaque(new C());let sink;
function main(){let s=0;for(let i=0;i<1000000;i++){sink=o.m();s++}return s}
