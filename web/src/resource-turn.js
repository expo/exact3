let verdict='Accepted',effects=[];
function turn(body){const saved=read(),rows=resources.map(r=>({...r}));effects=[];try{body();gates();const prepared=view();patch(r,prepared);for(const effect of effects)effect();return verdict='Accepted';}catch(error){effects=[];restore(saved);resources.forEach((r,i)=>Object.assign(r,rows[i]));turn.error=error;return verdict='CommitRefused';}}
function refresh(index,forced){const resource=resources[index];resource.pending=true;resource.failed=false;resource.failure=null;effects.push(()=>ask(index,forced));}
