// Executes the publication with held replies; the browser leg uses native fetch.
import vm from 'node:vm';
import {seeds,seed} from './sources-seeds.mjs';
class Node {
  constructor(tag) { this.tagName = tag.toUpperCase(); this.childNodes = []; this.attrs = {}; this.dataset = {}; this.parentElement = null; }
  get children() { return this.childNodes.filter(n => n instanceof Node); }
  get firstElementChild() { return this.children[0] ?? null; }
  get nextElementSibling() { const a = this.parentElement.children; return a[a.indexOf(this) + 1] ?? null; }
  get textContent() { return this.childNodes.map(n => typeof n === 'string' ? n : n.textContent).join(''); }
  set textContent(v) { for (const n of this.children) n.parentElement = null; this.childNodes = [String(v)]; }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  removeAttribute(k) { delete this.attrs[k]; }
  setSelectionRange(start, end, direction) { this.selectionStart = start; this.selectionEnd = end; this.selectionDirection = direction; }
  insertBefore(n, cursor) { n.remove(); n.parentElement = this; const i = cursor ? this.childNodes.indexOf(cursor) : -1; if (i < 0) this.childNodes.push(n); else this.childNodes.splice(i, 0, n); }
  append(n) { this.insertBefore(n, null); }
  remove() { if (this.parentElement) { const a = this.parentElement.childNodes; a.splice(a.indexOf(this), 1); this.parentElement = null; } }
  contains(n) { return n === this || this.children.some(c => c.contains(n)); }
  addEventListener() {}
}


let {html,steps,mutation,ids,replyBody} = JSON.parse(await Bun.stdin.text());
if(typeof mutation==='number')html=seed(html,...seeds[mutation].slice(1));
const root=new Node('body'),requests=[],pending=[];
root.isConnected=true;
const document={currentScript:null,createElement:tag=>new Node(tag),head:{insertAdjacentHTML(){}},addEventListener(){}};
const navigation={currentEntry:{key:'0',index:0,getState(){return this.state}},entries(){return[this.currentEntry]},updateCurrentEntry({state}){this.currentEntry.state=state},addEventListener(){}};
const context=vm.createContext({structuredClone,navigation,URL,URLSearchParams,document,console,crypto,AbortController,Promise,queueMicrotask,setTimeout,clearTimeout,
  location:{pathname:'/',search:'',hash:'',origin:'https://requests.example'},history:{state:null,replaceState(){},pushState(){}},addEventListener(){},performance,
  fetch:(url,options)=>{requests.push({method:options.method,url,path:new URL(url).pathname,
    headers:Object.fromEntries(options.headers.map(([n,v])=>[n.toLowerCase(),v])),body:options.body||''});
    return new Promise(resolve=>pending.push(resolve));}});
const find=id=>{let found;const walk=n=>{if(n.attrs['data-testid']===id)found=n;n.children.forEach(walk)};walk(root);return found;};
const capture=()=>Object.fromEntries((ids??['draft','answer','reading','busy','broken','failure','saved']).map(id=>[id,find(id)?.textContent??'missing']));
const settle=async()=>{for(let i=0;i<4;i++)await new Promise(r=>setTimeout(r,0));};
for(const [,script]of html.matchAll(/<script>([\s\S]*?)<\/script>/g)){
  document.currentScript={parentElement:root,remove(){this.parentElement=null;}};
  vm.runInContext(script,context);
}
document.currentScript=null;
await settle();const frames=[capture()];
for(const step of steps){if(step.press){const node=find(step.press);if(!node?.onclick)throw Error('missing handler '+step.press);node.onclick({stopPropagation(){},target:node});}
else{if(pending.length!==1)throw Error('expected one pending request, got '+pending.length);pending.shift()({status:step.status??200,text:async()=>replyBody??JSON.stringify({data:{answer:{title:step.reply}}})});}
await settle();frames.push(capture());}
console.log(JSON.stringify({requests,frames,scans:context.scans,numberWrites:context.numberWrites}));
