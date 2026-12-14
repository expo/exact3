const scopeNew=()=>({locals:new Set(),entries:new Set(),children:new Map()}),scopeRefs=new Map(),cacheRefs=new Map();
function scopeUse(kind,identity){routeSeen.entries.add(kind+'|'+identity);}
function scopeKeep(identity,scope){if(scope)routeSeen.children.set(identity,scope);}
function scopeCapture(identity,compute){const parent=routeSeen,scope=scopeNew();routeSeen=scope;try{return {value:compute(),scope};}finally{routeSeen=parent;scopeKeep(identity,scope);}}
