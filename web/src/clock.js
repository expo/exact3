const c=globalThis.exactClock||{now:()=>performance.now(),set:setTimeout.bind(),clear:clearTimeout.bind()};
let h,z=0;
function tick(K){c.clear(h);const n=c.now();K?.forEach((k,i)=>{const t=T[i];if(k!==t.k){t.k=k;t.at=k===null?Infinity:n+t.d;}});const t=T.reduce((a,b)=>b.at<a.at?b:a),s=++z;if(t.at<Infinity)h=c.set(()=>{if(s!==z||hidden||!r.isConnected)return;if(c.now()>=t.at){t.at=Infinity;turn(t.f);}tick();},Math.min(2147483647,Math.ceil(t.at-n)));}
