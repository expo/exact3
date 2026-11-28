let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const checks=opaque([
  function(v){return v>=0?v:-1},
  function(v){return v<1000000?v+1:-1},
  function(v){return v!==7?v*2:-1},
  function(v){return v-1},
]);
function leaf(r){const a=checks[0](r.a),b=checks[1](r.b),c=checks[2](r.c),d=checks[3](r.d);if(a<0||b<0||c<0)return null;return {a:a,b:b,c:c,d:d}}
function mid(r){const x=leaf(r.x),y=leaf(r.y),z=leaf(r.z),n=checks[0](r.n);if(x===null||y===null||z===null||n<0)return null;return {x:x,y:y,z:z,n:n}}
function top(r){const p=mid(r.p),q=mid(r.q),u=mid(r.u),n=checks[1](r.n);if(p===null||q===null||u===null||n<0)return null;return {p:p,q:q,u:u,n:n}}
const input=[];
for(let k=0;k<10000;k++){const l=()=>({a:k,b:1,c:2,d:3});const m=()=>({x:l(),y:l(),z:l(),n:k});input.push({p:m(),q:m(),u:m(),n:k})}
function main(){let s=0;for(let i=0;i<10000;i++){const r=top(input[i]);if(r===null)return -1;s+=r.p.x.a+r.n}return s===100000000?1114112:-1}
