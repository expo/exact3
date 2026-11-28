let sink;
function* effect(n){let acc=0;for(let i=0;i<n;i++){const inc=(x)=>x+1;const run=(x)=>inc(x);const step=(x)=>run(x);acc=yield step}return acc}
function apply(f,x){return f(x)}
function check(x){return x>=0?x:-1}
function main(){const it=effect(10000);let acc=0;let r=it.next();while(!r.done){acc=check(apply(r.value,acc));r=it.next(acc)}return r.value===10000?1122304:-1}
