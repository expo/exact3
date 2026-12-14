function routePath(node){const path=[];for(;node&&node!==r;node=node.parentElement){if(!node.dataset?.k)return [];path.unshift(node.dataset.k);}return path;}
