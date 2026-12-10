const c=globalThis.exactClock||{now:()=>performance.now(),set:setTimeout.bind(),clear:clearTimeout.bind()};
let h,z=0;
function tick(K){c.clear(h);const n=c.now();T.forEach((t,i)=>{const k=K[i];if(k!==t.k){t.k=k;t.at=k===null?Infinity:n+t.d;}});const t=T.reduce((a,b)=>b.at<a.at?b:a,{at:Infinity}),s=++z;if(t.at<Infinity)h=c.set(()=>{if(s!==z||hidden||!r.isConnected)return;if(c.now()>=t.at){t.at=Infinity;turn(t.f);}tick(T.map(t=>t.k));},Math.min(2147483647,Math.ceil(t.at-n)));}
