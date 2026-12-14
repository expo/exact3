import { replySchema } from './reply-schema.mjs';
import { readCommand,frameMagic,frameVersion,textureUsage,mipCommands,computeCommands } from './command-reader.mjs';

export const gpuTimestamps=typeof EXACT_GPU_TIMESTAMPS==='undefined'||EXACT_GPU_TIMESTAMPS;
const FEATURES=[['indirect-first-instance',1],['shader-f16',16],['texture-compression-astc',32],['texture-compression-bc',64],['texture-compression-etc2',128]];
export function webGpuDeviceDescriptor(adapter,optionalFeatures=[]) {
  const f=adapter?.features,requiredFeatures=f?.has?optionalFeatures.filter(n=>f.has(n)):[];
  return requiredFeatures.length?{requiredFeatures}:undefined;
}
const capabilitiesOf=raw=>{
  const f=raw?.features;let bits=0;
  if(f?.has){for(const [k,v] of FEATURES)if(f.has(k))bits|=v;if(gpuTimestamps&&f.has('timestamp-query'))bits|=256;}
  return bits;
};
/* TIMESTAMPS */
const MAX_TS_PASSES=2048,MAX_TS_QUERIES=MAX_TS_PASSES*2,MAX_TS_LIVE=8;
const tsPools=gpuTimestamps?new WeakMap():null;
function tsPool(device){let pool=tsPools.get(device);if(!pool)tsPools.set(device,pool={free:[],live:new Set()});return pool;}
function tsAcquire(device,raw){
  const pool=tsPool(device),reused=pool.free.pop();
  if(reused){reused.passes.length=0;return reused;}
  if(pool.live.size>=MAX_TS_LIVE)return null;
  let querySet,resolve,staging;
  try{
    querySet=raw.createQuerySet({type:'timestamp',count:MAX_TS_QUERIES});
    resolve=raw.createBuffer({size:MAX_TS_QUERIES*8,usage:516});
    staging=raw.createBuffer({size:MAX_TS_QUERIES*8,usage:9});
  }catch(e){
    try{querySet?.destroy();}catch{}try{resolve?.destroy();}catch{}try{staging?.destroy();}catch{}
    throw e;
  }
  const slot={querySet,resolve,staging,passes:[],dead:false};
  pool.live.add(slot);return slot;
}
function tsRetire(device,slot){
  if(slot.dead)return;
  slot.dead=true;tsPools.get(device)?.live.delete(slot);
  try{slot.querySet.destroy();}catch{}try{slot.resolve.destroy();}catch{}try{slot.staging.destroy();}catch{}
}
function tsRelease(device,slot){
  if(slot.dead)return;
  const pool=tsPools.get(device);
  if(!pool){tsRetire(device,slot);return;}
  slot.passes.length=0;pool.free.push(slot);
}
function tsDrop(device){
  const pool=tsPools?.get(device);if(!pool)return;
  tsPools.delete(device);
  for(const slot of pool.live){
    slot.dead=true;
    try{slot.querySet.destroy();}catch{}try{slot.resolve.destroy();}catch{}try{slot.staging.destroy();}catch{}
  }
  pool.free.length=0;pool.live.clear();
}
function tsEncode(slot,encoder){
  const count=slot.passes.length;if(!count)return null;
  const passes=slot.passes.slice();slot.passes.length=0;
  encoder.resolveQuerySet(slot.querySet,0,count*2,slot.resolve,0);
  encoder.copyBufferToBuffer(slot.resolve,0,slot.staging,0,count*16);
  return passes;
}
function tsReadback(device,slot,passes,id,live,reply){
  // WebGPU implementations may quantize GPU timestamps (for example to 100 us) to limit timing side channels.
  return slot.staging.mapAsync(1).then(()=>{
    try{
      if(!slot.dead&&live()){
        const ticks=new BigUint64Array(slot.staging.getMappedRange(),0,passes.length*2);
        let prevEnd=null;
        for(let i=0;i<passes.length;i++){
          const start=ticks[i*2],end=ticks[i*2+1];
          // Overlapping passes share GPU execution; charge each from the later of its start and prior pass end.
          let nanos=null;
          if(end>=start){
            const from=prevEnd!==null&&prevEnd>start?prevEnd:start;
            nanos=end>=from?end-from:0n;
            if(prevEnd===null||end>prevEnd)prevEnd=end;
          }
          reply(id,{name:'PassTime',pass:passes[i],nanos});
        }
      }
    }finally{
      try{slot.staging.unmap();}catch{}
      tsRelease(device,slot);
    }
  },()=>{
    if(!slot.dead&&live())for(const pass of passes)reply(id,{name:'PassTime',pass,nanos:null});
    tsRelease(device,slot);
  });
}
/* TIMESTAMPS_END */
/* COMPUTE */
function preflightCompute(c,frame,buffers,limits,texture,buffer,arena){
  if(c.name==='CreateBuffer')buffers.set(c.handle.index,c.desc);
  if(c.name==='CreateComputePipeline')arena(frame,c.desc.entry);
  if(c.name==='CreateTextureViewMip') {
    const d=texture(c.texture),mips=d.mips??1;
    if(!c.mip_count||c.base_mip+c.mip_count>mips)fail('texture mip view range; fix: keep base_mip + mip_count within texture mip levels with mip_count >= 1');
  }
  if(c.name==='DispatchWorkgroups'&&(!c.x||!c.y||!c.z||c.x>65535||c.y>65535||c.z>65535))fail('dispatch workgroups; fix: supply non-zero workgroup counts within 1..=65535');
  if(c.name==='DispatchWorkgroupsIndirect') {
    const b=buffer(c.buffer),off=number(c.offset);
    if(off%4||!(b.usage&64)||off+12>number(b.size))fail('indirect dispatch buffer; fix: align offset to 4 bytes on an INDIRECT buffer with >= 12 bytes');
  }
  if(c.name==='ReadBuffer') {
    const b=buffer(c.buffer),off=number(c.offset),sz=number(c.size);
    if(!sz||off%4||sz%4||!(b.usage&1)||off+sz>number(b.size)||sz>limits.maxBufferSize)fail('buffer readback; fix: supply positive 4-byte aligned range inside a COPY_SRC buffer within limits');
  }
}
function readBuffer(src,raw,c,id,live,reply,track,work){
  const offset=number(c.offset),size=number(c.size);
  const staging=raw.createBuffer({size,usage:9});
  const encoder=raw.createCommandEncoder();
  encoder.copyBufferToBuffer(src,offset,staging,0,size);
  raw.queue.submit([encoder.finish()]);
  track(staging.mapAsync(1).then(()=>{
    if(live()){
      const bytes=new Uint8Array(staging.getMappedRange(0,size)).slice();
      reply(id,{name:'BufferReadback',id:c.into,bytes});
    }
  },e=>{if(live())reply(id,{name:'Fault',command_index:null,reason:`${e}; fix: retry readback`});}).finally(()=>{try{staging.unmap();}catch{}staging.destroy();}),work);
}
/* COMPUTE_END */

const visitCommand=readCommand;
const fail = why => { throw Error(`${why}; fix: validate a complete frame in the current generation`); };
const submission = id => { if(typeof id!=='bigint'||id<0n||id>0xffffffffffffffffn)fail('submission identity must be u64 bigint'); };
const number = value => { const n=Number(value); if(!Number.isSafeInteger(n)) fail('integer exceeds JavaScript range'); return n; };
const bytesOf = input => input instanceof Uint8Array ? input : ArrayBuffer.isView(input) ? new Uint8Array(input.buffer,input.byteOffset,input.byteLength) : new Uint8Array(input);
const equal = (a,b) => { if(a.length!==b.length)return false;for(let i=0;i<a.length;i++)if(a[i]!==b[i])return false;return true; };
export function hash(bytes) {
  let lo=0x84222325, hi=0xcbf29ce4;
  for(const byte of bytes) {
    lo=(lo^byte)>>>0;
    const product=lo*435;
    hi=(Math.imul(hi,435)+Math.imul(lo,256)+Math.floor(product/4294967296))>>>0;
    lo=product>>>0;
  }
  return (BigInt(hi)<<32n)|BigInt(lo);
}
export function encodeWire(value,schema,type) {
  const chunks=[];let length=0;
  const append=b=>{chunks.push(b);length+=b.length;};
  const num=(v,t)=>{const b=new Uint8Array(t==='u8'?1:t==='u64'?8:4),d=new DataView(b.buffer);if(t==='u8')d.setUint8(0,v);else if(t==='u64')d.setBigUint64(0,BigInt(v),true);else if(t==='i32')d.setInt32(0,v,true);else d.setUint32(0,v,true);append(b);};
  const fields=(v,rows)=>{for(const [k,t] of rows)write(v[k],t);};
  const write=(v,t)=>{
    if(t==='bool')num(v?1:0,'u8');
    else if(t==='string')write(new TextEncoder().encode(v),{vec:'u8'});
    else if(typeof t==='string')num(v,t);
    else if(t.record)fields(v,t.record);
    else if(t.variants){const row=t.variants.find(r=>r[1]===v.name);if(!row)fail('reply variant');num(row[0],'u32');fields(v,row[2]);}
    else if(t.option){num(v==null?0:1,'u8');if(v!=null)write(v,t.option);}
    else if(t.vec){num(v.length,'u64');if(t.vec==='u8')append(v);else for(const item of v)write(item,t.vec);}
    else if(t.array)for(const item of v)write(item,t.array[1]);
    else fail('uncovered encoder primitive');
  };
  append(new TextEncoder().encode(schema.magic));num(schema.version,'u32');write(value,type);
  const out=new Uint8Array(length+8);let at=0;for(const b of chunks){out.set(b,at);at+=b.length;}
  new DataView(out.buffer).setBigUint64(length,hash(out.subarray(0,length)),true);return out;
}
export const encodeReplies=replies=>encodeWire(replies,replySchema,{vec:replySchema.record});
class FrameReader {
  constructor(input,encoded=false) {
    this.bytes=bytesOf(input);this.view=new DataView(this.bytes.buffer,this.bytes.byteOffset,this.bytes.byteLength);this.at=0;this.end=this.bytes.length-8;
    if(this.bytes.length<32)fail('truncated frame');
    if(!encoded&&this.view.getBigUint64(this.end,true)!==hash(this.bytes.subarray(0,this.end)))fail('checksum mismatch');
    if(String.fromCharCode(...this.blob(4))!==frameMagic)fail('wire version');
    const version=this.u32();this.live=version===(frameVersion+0x80000000);
    if(version!==frameVersion&&!(encoded&&this.live))fail('wire version');
  }
  fail(why){fail(why);}
  safe(n){return number(n);}
  take(n){if(!Number.isSafeInteger(n)||n<0||n>this.end-this.at)fail('wire length');const p=this.at;this.at+=n;return p;}
  blob(n){const p=this.take(n);return this.bytes.subarray(p,p+n);}
  u8(){return this.view.getUint8(this.take(1));}
  u32(){return this.view.getUint32(this.take(4),true);}
  i32(){return this.view.getInt32(this.take(4),true);}
  u64(){return this.view.getBigUint64(this.take(8),true);}
  bool(){const b=this.u8();if(b>1)fail('option or bool tag');return b===1;}
  length(){const n=number(this.u64());if(n>this.end-this.at)fail('vector length');return n;}
}
Object.freeze(FrameReader.prototype);
Object.freeze(FrameReader);
/** A drawing comparison records the whole frame, removing only the local mark.
 * The caller supplies the arena length from the encoder that owns these bytes.
 */
export function recordedFrame(input,arenaLength) {
  const bytes=bytesOf(input),view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  if(view.getUint32(4,true)===frameVersion)return bytes;
  const r=new FrameReader(bytes,true),end=r.end-arenaLength-8;
  r.take(end-r.at);if(r.length()!==arenaLength)fail('encoder arena length');
  if(view.getBigUint64(r.end,true)!==hash(bytes.subarray(0,r.at)))fail('checksum mismatch');
  const out=bytes.slice(),v=new DataView(out.buffer);v.setUint32(4,frameVersion,true);
  v.setBigUint64(r.end,hash(out.subarray(0,r.end)),true);return out;
}
const choice=v=>v.name.replace(/([a-z])([A-Z])/g,'$1-$2').toLowerCase();
const format=v=>{const m={Astc4x4Unorm:'astc-4x4-unorm',Astc4x4UnormSrgb:'astc-4x4-unorm-srgb',Astc8x8Unorm:'astc-8x8-unorm',Astc8x8UnormSrgb:'astc-8x8-unorm-srgb',Bc7RgbaUnorm:'bc7-rgba-unorm',Bc7RgbaUnormSrgb:'bc7-rgba-unorm-srgb'};return m[v.name]??v.name.toLowerCase().replace('srgb','-srgb');};
const blockSize=name=>name.startsWith('Astc8x8')?8:name.startsWith('Astc4x4')||name.startsWith('Bc7')?4:1;
const blockBytes=name=>blockSize(name)>1?16:name==='R8Unorm'?1:name==='Rgba16Float'?8:4;
const scalar=v=>{const b=new ArrayBuffer(4),d=new DataView(b);d.setUint32(0,v,true);return d.getFloat32(0,true);};
const blend=b=>({srcFactor:choice(b.src),dstFactor:choice(b.dst),operation:choice(b.operation)});
const stencil=f=>({compare:choice(f.compare),failOp:choice(f.fail),depthFailOp:choice(f.depth_fail),passOp:choice(f.pass)});
const createKind=c=>mipCommands&&c?.name==='CreateMipTexture'?'Texture':computeCommands&&c?.name==='CreateTextureViewMip'?'TextureView':c?.name==='CreateAnisotropicSampler'?'Sampler':c?.name.startsWith('Create')?c.name.slice(6):null;

/** Instantiates a compiled encoder and creates its session. Captured exports read
 * frames in place; draw consumes or owns them before returning to the caller.
 * A caller's exports or session pointer cannot acquire encoder provenance.
 * `refused`, when supplied, captures the encoder's refusal before another call replaces it.
 */
export function bindEncoder(raw,module,options={}) {
  if(!(module instanceof WebAssembly.Module))throw Error('encoder module required; fix: pass a compiled WebAssembly.Module');
  if(!options||typeof options!=='object'||'pointer' in options||'encoder' in options)throw Error('foreign encoder pointer; fix: let the ring construct its session');
  let binding;
  const device=new RingDevice(raw,{...options,encoder:{module,identity:options.identity??1n,imports:options.imports,bind:value=>{binding=value;}}});
  return {device,...binding};
}

/* WARMUP */
const describeOnly={createRenderPipelineAsync:descriptor=>descriptor};

// A prediction may fail after the submitting command has popped its scopes.
// Keep the retry and its three checks in the same promise the frame awaits.
async function retryPipeline(raw,desc){
  raw.pushErrorScope('out-of-memory');raw.pushErrorScope('internal');raw.pushErrorScope('validation');
  let made;
  try {made=raw.createRenderPipelineAsync(desc);}
  catch(error){made=Promise.reject(error);}
  const checks=[raw.popErrorScope(),raw.popErrorScope(),raw.popErrorScope()];
  const [pipeline,...errors]=await Promise.all([made,...checks]);
  const error=errors.find(Boolean);
  if(error)throw error;
  return pipeline;
}

// Hints never enter the submission queue or publish a handle. The real command
// must still validate and commit. Keep at most two speculative requests running.
function warmPipelines(raw, hints, held) {
  const entries=new Map();
  let active=0,closed=false,timer;
  function schedule(){
    if(!closed&&!held&&hints.size&&active<2&&timer===undefined)timer=setTimeout(pump,0);
  }
  function pump(){
    timer=undefined;
    while(!closed&&!held&&active<2&&hints.size){
      const [id,desc]=hints.entries().next().value;
      hints.delete(id);
      let promise;
      try {promise=raw.createRenderPipelineAsync(desc);}
      catch {continue;} // Demand retries with its own frame's error scopes.
      entries.set(id,{desc,promise});
      active++;
      const finish=ok=>{
        if(closed)return;
        active--;
        if(!ok)entries.delete(id);
        schedule();
      };
      promise.then(()=>finish(true),()=>finish(false));
    }
  }
  schedule();
  return {
    target(id){
      return {createRenderPipelineAsync:desc=>this.take(id,desc)??raw.createRenderPipelineAsync(desc)};
    },
    take(id,desc){
      hints.delete(id);
      const entry=entries.get(id);
      if(!entry)return;
      entries.delete(id);
      const prior=entry.desc;
      // Both descriptors come from the same reader. The GPU objects themselves
      // have no enumerable state, so compare their identity separately.
      if(prior.layout!==desc.layout||prior.vertex.module!==desc.vertex.module||
         JSON.stringify(prior)!==JSON.stringify(desc))return;
      return entry.promise.catch(error=>{
        if(closed)throw error;
        return retryPipeline(raw,desc);
      });
    },
    hold(value){held=value;schedule();},
    close(){closed=true;clearTimeout(timer);entries.clear();hints.clear();}
  };
}
/* WARMUP_END */

/** Executes encoded frames; the caller retains unchanged bytes until a terminal reply.
 * Development connects the shared Rust validator at the creation barrier.
 * External bytes are preflighted; opaque local encoder tokens are read once.
 * A direct fault may follow partial execution; browser-refused creations publish nothing.
 */
export class RingDevice {
  /* WARMUP */
  #warm;
  /** Read predictions only after the frame that created their dependencies committed. */
  prewarm(bytes) {
    this.#live();
    if(this.#dead||this.#warm)return;
    const frame=this.#scan(bytes);
    if(frame.commands.some(c=>c.name!=='CreateRenderPipeline'))fail('expected only pipeline hints');
    this.#preflight(frame);
    const hints=new Map();
    for(const c of frame.commands)hints.set(c.handle.index,this.#create(c,frame,null,true));
    if(hints.size)this.#warm=warmPipelines(this.#raw,hints,this.#held);
  }
  /* WARMUP_END */
  #raw;#epoch;#caps;#validator;#request;#objects;#surfaces;#replies;#waiting;#staged;#tasks;#dead;#closed;#loss;#recovery;#waiters=new Set();
  #encoded=new WeakMap();
  #plan;#previous;
  #available=[];
  #module;
  #uploads=new Map();#uploadBytes=0;#held=false;
  // Test seam.
  /** Builds a local fixture token. No bytes or encoder memory are exposed to its caller. */
  async encode_fixture(g,kind,k) {
    this.#live();const module=await (this.#module??=WebAssembly.compileStreaming(fetch(new URL('./fixture.wasm',import.meta.url))));
    this.#live();const wasm=new WebAssembly.Instance(module).exports,p=wasm.session_new(g);
    wasm.fixture(p,g,kind,k);
    const token=Object.freeze({}),bytes=new Uint8Array(wasm.memory.buffer,wasm.output(p),wasm.output_len(p));
    this.#encoded.set(token,{bytes,arenaLength:wasm.output_arena_len(p),staging:!!wasm.output_staged(p)});
    return token;
  }
  /** Refuses bytes and foreign tokens. Faults may report a frame that ran part-way. */
  submit_encoded(id,token) {
    this.#live();submission(id);const encoded=this.#encoded.get(token);
    if(!encoded){this.#reply(id,{name:'Refused',refusal:{command_index:0,reason:'foreign encoder token; fix: use submit_bytes for external frames'}});return;}
    this.#enqueue(id,encoded.bytes,encoded);
  }
  /** Preflights every external frame before any GPU call. */
  submit_bytes(id,input){this.#enqueue(id,input,null);}
  /** Compatibility entry for recordings and transferred bytes; always preflights. */
  submit(id,input){this.submit_bytes(id,input);}

  constructor(raw,{generation=1,validator=null,request=null,encoder=null,refused=null}={}) {
    this.#raw=raw;this.#epoch=generation;this.#caps=capabilitiesOf(raw);this.#validator=validator;this.#request=request;
    this.#validator?.capabilities?.(this.#caps);
    this.#objects=new Map();this.#surfaces=new Map();this.#replies=[];this.#waiting=[];
    this.#staged=null;this.#tasks=new Set();this.#dead=false;this.#watch(raw);
    if(encoder) {
      const {module,identity=1n,imports,bind}=encoder;
      if(!(module instanceof WebAssembly.Module)||'pointer' in encoder)fail('encoder module required; foreign encoder pointer');
      const wasm=(imports?new WebAssembly.Instance(module,imports):new WebAssembly.Instance(module)).exports;
      const {memory,session_new,frame,output,output_len,output_arena_len,output_staged}=wasm;
      if(!(memory instanceof WebAssembly.Memory)||[session_new,frame,output,output_len,output_arena_len,output_staged].some(f=>typeof f!=='function'))fail('encoder exports missing');
      const pointer=session_new(generation,identity);
      if(!pointer)fail('encoder session refused; use a fresh instance');
      bind({wasm,pointer,draw:(id,view,phase)=>{
        this.#live();if(this.#dead)fail('device lost; recover and rebuild resources');
        if(frame(pointer,view,phase)!==0){if(refused)throw refused();fail('encoder refused frame; read its message');}
        const bytes=new Uint8Array(memory.buffer,output(pointer),output_len(pointer));
        this.#enqueue(id,bytes,{arenaLength:output_arena_len(pointer),staging:!!output_staged(pointer)});
      }});
    }
  }
  #watch(raw) {
    // One handler a device: it wakes whoever waits in `settled`, each of whom removes itself once woken.
    this.#loss=raw.lost.then(()=>{
      for(const wake of this.#waiters)wake();
      if(this.#raw!==raw||this.#dead||this.#closed)return;
      /* WARMUP */ this.#warm?.close();this.#warm=null; /* WARMUP_END */
      this.#dead=true;this.#encoded=new WeakMap();this.#plan=this.#previous=null;
      this.#tasks.clear();this.#available.length=0;
      const pending=[...(this.#staged?[this.#staged]:[]),...this.#waiting];
      this.#staged=null;this.#waiting=[];this.#validator?.finish(false);
      for(const p of pending)this.#reply(p.id,{name:'Refused',refusal:{command_index:0,reason:'device lost before commit; fix: recover and resubmit'}});
      if(gpuTimestamps)tsDrop(this);
      this.#dropUploads();this.#objects.clear();this.#reply(0n,{name:'DeviceLost',generation:this.#epoch});
    });
  }
  #live(){if(this.#closed)throw Error('session released; fix: open a new session');}
  generation(){this.#live();return this.#epoch;}
  capabilities(){this.#live();return this.#caps;}
  adapter(){this.#live();const a=this.#raw.adapterInfo;return Object.fromEntries(['vendor','architecture','device','description','isFallbackAdapter'].map(k=>[k,a[k]]));}
  lost(){this.#live();return this.#loss;}
  pending(){this.#live();return !!(this.#staged||this.#waiting.length||this.#tasks.size||this.#replies.length);}
  #reply(id,body){this.#replies.push({submission:id,generation:this.#epoch,body});}
  /** Settles when a poll may find more: at once while replies wait, nothing is pending or frames only wait; else when a staged
   * frame's creations are checked, a tracked task is done, or the device is lost. Never rejects. */
  settled(){
    this.#live();if(this.#replies.length||!this.pending()||!this.#staged&&!this.#tasks.size)return Promise.resolve();
    return new Promise(resolve=>{
      const wake=()=>{this.#waiters.delete(wake);resolve();};this.#waiters.add(wake);
      for(const p of [this.#staged?.checked,...this.#tasks])p?.then(wake,wake);
    });
  }
  poll(){this.#live();this.#advance();const replies=this.#replies;this.#replies=[];return encodeReplies(replies);}
  #enqueue(id,input,encoded){this.#live();
    submission(id);
    if(this.#dead){this.#reply(id,{name:'Refused',refusal:{command_index:0,reason:'device lost; fix: recover and rebuild resources'}});return;}
    const work=this.#available.pop()??{objects:new Map()};
    work.id=id;work.bytes=bytesOf(input);work.encoded=encoded;
    work.owned=false;work.ready=false;work.committed=false;work.done=false;
    work.frame=work.resume=work.previous=work.refusal=null;
    work.written=work.submitted=work.readers=0;
    work.hasPicture=false;
    if(this.#staged){
      if(encoded){work.bytes=work.bytes.slice();work.owned=true;}
      this.#waiting.push(work);
    }else this.#start(work);
  }
  #lookup(kind,h,staged) {return this.#reference(kind,h.index,h.generation,staged);}
  #reference(kind,index,generation,staged) {
    if(generation!==this.#epoch)fail('stale generation');
    const entry=staged?.get(kind)?.get(index)??this.#objects.get(kind)?.get(index);
    if(!entry||entry.generation!==generation||entry.retired)fail(`missing ${kind} handle ${index}`);
    return entry;
  }
  #insert(table,kind,index,entry) {
    let entries=table.get(kind);if(!entries)table.set(kind,entries=new Map());entries.set(index,entry);
  }
  #scan(input) {
    const r=new FrameReader(input),count=r.length();
    if(count>(r.end-r.at)/4)fail('command length');
    const frame={commands:new Array(count),offsets:new Uint32Array(count),reader:r},overlay=new Map();
    const state={frame,run:false,pass:false,index:0,ref:(kind,index,g)=>this.#reference(kind,index,g,overlay)};
    state.check=c=>this.#checkCommand(c,state,overlay);
    for(;state.index<count;state.index++) {
      frame.offsets[state.index]=r.at;visitCommand(r.u32(),r,state);
    }
    if(state.pass)fail('unterminated render pass');
    if(computeCommands&&state.cpass)fail('unterminated compute pass');
    frame.bytes=r.blob(r.length());if(r.at!==r.end)fail('trailing bytes');return frame;
  }
  #encodedFrame(work) {
    if(!work.encoded.staging)for(let slot=0;slot<2;slot++) {
      const plan=slot===0?this.#plan:this.#previous;
      if(!plan||work.bytes.length!==plan.header.length+work.encoded.arenaLength+8)continue;
      let same=true;
      for(let i=0;i<plan.header.length;i++)if(work.bytes[i]!==plan.header[i]){same=false;break;}
      if(!same)continue;
      for(let i=0;i<8;i++)if(work.bytes[work.bytes.length-8+i]!==plan.footer[i]){same=false;break;}
      if(!same)continue;
      const frame=plan.frame,at=work.bytes.byteOffset+plan.header.length;
      if(frame.bytes.buffer!==work.bytes.buffer||frame.bytes.byteOffset!==at)frame.bytes=new Uint8Array(work.bytes.buffer,at,work.encoded.arenaLength);
      frame.plan=plan;return frame;
    }
    const r=new FrameReader(work.bytes,true),count=r.length(),end=r.end-work.encoded.arenaLength-8;
    if(end<r.at||count>(end-r.at)/4)fail('encoder frame bounds');
    r.at=end;const length=r.length();
    if(length!==work.encoded.arenaLength)fail('encoder arena length');
    const header=r.bytes.subarray(0,r.at),checksum=r.view.getBigUint64(r.end,true);
    const matches=p=>r.live&&p?.checksum===checksum&&equal(header,p.header);
    const plan=matches(this.#plan)?this.#plan:matches(this.#previous)?this.#previous:null;
    if(r.live&&!plan&&checksum!==hash(header))fail('checksum mismatch');
    const bytes=r.blob(length);if(r.at!==r.end)fail('trailing bytes');
    r.at=16;r.end=end;
    return {reader:r,commands:[],count,bytes,direct:true,staging:work.encoded.staging,header,checksum,plan};
  }
  #visit(r,s) {visitCommand(r.u32(),r,s);}
  #checkCommand(c,s,overlay) {
    const get=(kind,h)=>s.ref(kind,h.index,h.generation),kind=createKind(c);
    if(kind) {
      if(s.pass)fail('creation inside render pass');
      if(computeCommands&&s.cpass)fail('creation inside compute pass');
      if(c.handle.generation!==this.#epoch)fail('stale generation');
      if(overlay.get(kind)?.has(c.handle.index)||this.#objects.get(kind)?.has(c.handle.index))fail('occupied or retired handle');
    }
    switch(c.name) {
      case 'CreateBindGroupLayout':
        for(const e of c.entries) {
          if(!(e.visibility.tag<3||(computeCommands&&e.visibility.tag===3)))fail('binding visibility');
          if(!(e.kind.tag<7||(computeCommands&&e.kind.tag<=12)))fail('binding kind');
        }break;
      case 'CreateTextureView':get('Texture',c.texture);break;
      case 'CreateBindGroup':
        const layout=get('BindGroupLayout',c.layout).desc;
        for(const e of c.entries) {
          const r=e.resource,entry=get(r.name==='Texture'?'TextureView':r.name,r.view??r.handle);
          const binding=layout.find(x=>x.binding===e.binding)?.kind.tag;
          if(r.name==='Buffer'&&(!r.size||r.offset+r.size>entry.desc.size||(binding<2&&!(entry.desc.usage&(16<<binding)))))fail('buffer binding; fix: supply usage and a positive range');
          if(computeCommands&&r.name==='Buffer'&&binding===7&&!(entry.desc.usage&32))fail('buffer binding; fix: supply usage and a positive range');
        }break;
      case 'CreatePipelineLayout':for(const h of c.groups)get('BindGroupLayout',h);break;
      case 'CreateRenderPipeline':get('PipelineLayout',c.desc.layout);get('ShaderModule',c.desc.shader);break;
      case 'Destroy':{const entry=get(c.kind.name,c.handle);this.#insert(overlay,c.kind.name,c.handle.index,{...entry,retired:true});break;}
      case 'WriteBuffer':get('Buffer',c.buffer);number(c.offset);break;
      case 'WriteTexture':case mipCommands&&'WriteTextureMip':get('Texture',c.texture);break;
      case 'BeginRenderPass':
        if(s.pass||(computeCommands&&s.cpass))fail('nested render pass');
        for(const a of c.desc.colors){get('TextureView',a.view);if(a.resolve)get('TextureView',a.resolve);}
        if(c.desc.depth)get('TextureView',c.desc.depth.view);
        for(const h of c.desc.reads)get('Texture',h);s.pass=true;s.constant=s.reads=false;break;
      case 'EndRenderPass':if(!s.pass)fail('render pass absent');s.pass=false;break;
      case 'ReadTexture':get('Texture',c.texture);break;
      case 'CopyTexture':get('Texture',c.source);get('Texture',c.target);break;
      case 'Present':{
        const image=c.target.image;
        get('Texture',c.target.texture??image.texture);
        if(image&&(image.generation!==this.#epoch||!image.producer_completion))fail('completed image; fix: supply generation and completion');
        break;
      }
      default:if(computeCommands)switch(c.name){
        case 'CreateTextureViewMip':get('Texture',c.texture);break;
        case 'CreateComputePipeline':get('PipelineLayout',c.desc.layout);get('ShaderModule',c.desc.shader);break;
        case 'BeginComputePass':
          if(s.pass||s.cpass)fail('nested compute pass');
          for(const h of c.desc.reads)get('TextureView',h);
          for(const h of c.desc.writes)get('TextureView',h);
          s.cpass=true;break;
        case 'SetComputePipeline':if(!s.cpass)fail('pass ordering');get('ComputePipeline',c.handle);break;
        case 'SetComputeBindGroup':if(!s.cpass)fail('pass ordering');get('BindGroup',c.handle);break;
        case 'DispatchWorkgroups':if(!s.cpass)fail('pass ordering');break;
        case 'DispatchWorkgroupsIndirect':if(!s.cpass)fail('pass ordering');get('Buffer',c.buffer);number(c.offset);break;
        case 'EndComputePass':if(!s.cpass)fail('compute pass absent');s.cpass=false;break;
        case 'ReadBuffer':get('Buffer',c.buffer);number(c.offset);number(c.size);break;
      }break;
    }
    if(s.pass&&['Destroy','WriteBuffer','WriteTexture',...(mipCommands?['WriteTextureMip']:[]),'ReadTexture','CopyTexture','Present'].includes(c.name))fail('command inside render pass');
    if(computeCommands&&s.pass&&c.name==='ReadBuffer')fail('command inside render pass');
    if(computeCommands&&s.cpass&&['Destroy','WriteBuffer','WriteTexture',...(mipCommands?['WriteTextureMip']:[]),'ReadTexture','ReadBuffer','CopyTexture','Present'].includes(c.name))fail('command inside compute pass');
    if(kind)this.#insert(overlay,kind,c.handle.index,{generation:this.#epoch,desc:c.desc??c.entries});
  }
  #preflight(frame) {
    const textures=new Map(),limits=this.#raw.limits;
    const texture=h=>textures.get(h.index)??this.#lookup('Texture',h).desc;
    let buffers;if(computeCommands)buffers=new Map();
    for(const c of frame.commands)if(c){
      this.#preflightCommand(c,frame,textures,limits,texture);
      if(computeCommands)preflightCompute(c,frame,buffers,limits,texture,h=>buffers.get(h.index)??this.#lookup('Buffer',h).desc,(f,r)=>this.#arena(f,r));
    }
  }
  #preflightCommand(c,frame,textures,limits,texture) {
      if(c.bytes)this.#arena(frame,c.bytes);
      if(c.source)this.#arena(frame,c.source);
      if(c.name==='CreateRenderPipeline'){this.#arena(frame,c.desc.vertex_entry);if(c.desc.fragment_entry)this.#arena(frame,c.desc.fragment_entry);}
      if(c.name==='CreateAnisotropicSampler'){
        const d=c.desc;
        if(c.anisotropy<1||c.anisotropy>16)fail('sampler anisotropy; fix: use 1..=16');
        if(c.anisotropy>1&&(d.min.name!=='Linear'||d.mag.name!=='Linear'||d.mipmap.name!=='Linear'))fail('anisotropic filter; fix: use linear min, mag, and mipmap filters');
      }
      if(c.name==='CreateBuffer'&&number(c.desc.size)>limits.maxBufferSize)fail('buffer exceeds device limit');
      if(c.name==='CreateTexture'||mipCommands&&c.name==='CreateMipTexture') {
        if(mipCommands) { c.desc.mips=c.levels??1;
        if(c.desc.mips<1||c.desc.mips>Math.floor(Math.log2(Math.max(c.desc.size.width,c.desc.size.height)))+1||(c.desc.mips>1&&c.desc.samples.tag!==1))fail('texture mip count; fix: supply a single-sample mip chain'); }
        textureUsage(c.desc.usage,globalThis.GPUTextureUsage);textures.set(c.handle.index,c.desc);
        if(c.desc.size.width>limits.maxTextureDimension2D||c.desc.size.height>limits.maxTextureDimension2D)fail('texture exceeds device limit');
        const most=limits.maxTextureArrayLayers;if(c.desc.layers>most)fail(`texture array layers exceed the device's ${most}; fix: ask for at most ${most} layers`);
      }
      if(c.name==='WriteTexture'||(mipCommands&&c.name==='WriteTextureMip')) {
        const d=texture(c.texture),r=c.region,mip=mipCommands?(c.mip??0):0,side=n=>Math.max(1,Math.floor(n/2**mip));
        const bs=blockSize(d.format.name),bpb=blockBytes(d.format.name),row=Math.ceil(r.width/bs)*bpb,rows=Math.ceil(r.height/bs);
        if(mipCommands&&c.name==='WriteTextureMip') {
          if(!(d.usage&2)||d.samples.tag!==1||d.format.name==='Depth32Float')fail('texture write usage; fix: use a single sample color COPY_DST texture');
          if(c.mip>=(d.mips??1)||c.layer>=Math.max(1,d.layers)||!r.width||!r.height||r.x+r.width>side(d.size.width)||r.y+r.height>side(d.size.height))fail('texture mip bounds; fix: write inside an allocated level and layer');
          if(c.bytes_per_row<row||c.bytes.length<c.bytes_per_row*(rows-1)+row)fail('texture mip rows; fix: supply complete rows');
        }
        if(bs>1&&(r.x%bs||r.y%bs||(r.width%bs&&r.x+r.width!==side(d.size.width))||(r.height%bs&&r.y+r.height!==side(d.size.height))))fail('compressed texture write alignment; fix: align region origin and interior extent to block size');
      }
      if(c.name==='ReadTexture') {
        const d=texture(c.texture),bpp=blockBytes(d.format.name);
        if(!(d.usage&1)||d.samples.tag!==1||d.layers!==0)fail('readback usage; fix: use a single sample COPY_SRC texture that is no array');
        if(blockSize(d.format.name)>1)fail('readback usage; fix: use an uncompressed COPY_SRC texture');
        if(Math.ceil(d.size.width*bpp/256)*256*d.size.height>limits.maxBufferSize)fail('readback exceeds buffer limit');
      }
      if(c.name==='CopyTexture') {
        const a=texture(c.source),b=texture(c.target),r=c.region;
        const plain=(d,usage)=>d.usage&usage&&!(d.usage&16)&&d.samples.tag===1&&d.layers===0;
        if(!plain(a,1)||!plain(b,2))fail('copy usage');
        if(a.format.name!==b.format.name||c.source.index===c.target.index)fail('copy textures');
        if(!r.width||!r.height||r.x+r.width>a.size.width||r.y+r.height>a.size.height||c.x+r.width>b.size.width||c.y+r.height>b.size.height)fail('copy region');
        const whole=(x,y,d)=>!x&&!y&&r.width===d.size.width&&r.height===d.size.height;
        if(a.format.name==='Depth32Float'&&!(whole(r.x,r.y,a)&&whole(c.x,c.y,b)))fail('depth copy region');
        const bs=blockSize(a.format.name);if(bs>1&&(r.x%bs||r.y%bs||c.x%bs||c.y%bs||r.width%bs||r.height%bs))fail('compressed copy alignment; fix: align copy origins and extent to block size');
      }
      if(c.name==='Present') {
        const d=texture(c.target.texture??c.target.image.texture);
        if(d.format.name==='Depth32Float'||d.samples.tag!==1||d.layers!==0)fail('present format; fix: present a single sample color texture that is no array');
        if(blockSize(d.format.name)>1)fail('present format; fix: present an uncompressed color texture');
      }
      if(c.name==='Present'&&c.target.name==='Surface') {
        const s=this.#surfaces.get(c.target.surface),d=texture(c.target.texture);
        if(!s)fail(`surface ${c.target.surface} absent; attach it`);
        if(d.size.width!==s.canvas.width||d.size.height!==s.canvas.height||d.format.name!=='Rgba8Unorm'||!(d.usage&1))fail('canvas copy contract');
      }
  }
  #start(work) {
    const {id,bytes}=work;let index=0,staged=work.objects;
    try {
      const refusal=this.#validator?.prepare(bytes,id);
      if(refusal){this.#reply(id,{name:'Refused',refusal});work.done=true;this.#recycle(work);return;}
      work.objects=staged;work.ready=false;
      if(work.encoded){
        const frame=work.frame=this.#encodedFrame(work);
        if(!frame.plan)this.#preflightDirect(frame);
        if(frame.plan)work.resume=frame.plan.run;
        work.previous=frame.plan===this.#plan?this.#previous:this.#plan;
        this.#plan=this.#previous=null;this.#finish(work);return;
      }
      this.#plan=this.#previous=null;
      const frame=this.#scan(bytes);this.#preflight(frame);work.frame=frame;
      const scopes=[];
      for(const c of frame.commands) {
        const kind=createKind(c);
        if(kind) {
          this.#stage(c,frame,staged,scopes,index);
        }
        index++;
      }
      if(scopes.length)this.#waitScopes(work,scopes);else this.#finish(work);
    } catch(e) {
      for(const entries of staged.values())for(const entry of entries.values()){this.#dropUploads(entry.value);entry.value?.destroy?.();}
      this.#validator?.finish(false);
      this.#reply(id,{name:'Refused',refusal:{command_index:index,reason:String(e)}});
      work.done=true;this.#recycle(work);
    }
  }
  #preflightDirect(frame) {
    const r=frame.reader,at=r.at,dummy={desc:{targets:[]}};
    const s={frame,index:0,run:false,direct:false,pass:false,ref:()=>dummy,check:c=>{
      if(c.name==='BeginRenderPass')s.pass=true;
      else if(c.name==='EndRenderPass')s.pass=false;
      else if(c.name==='CreateTexture'||mipCommands&&c.name==='CreateMipTexture')textureUsage(c.desc.usage,globalThis.GPUTextureUsage);
      else if(c.name==='CreateBindGroupLayout')for(const e of c.entries){
        if(!(e.visibility.tag<3||(computeCommands&&e.visibility.tag===3)))fail('binding visibility');
        if(!(e.kind.tag<7||(computeCommands&&e.kind.tag<=12)))fail('binding kind');
      }
    }};
    try {
      for(;s.index<frame.count;s.index++)this.#visit(r,s);
    } finally { r.at=at; frame.commands.length=0; }
  }
  #stage(c,frame,staged,scopes,index) {
    this.#raw.pushErrorScope('out-of-memory');this.#raw.pushErrorScope('internal');this.#raw.pushErrorScope('validation');
    try {
      const value=this.#create(c,frame,staged),entry={value,desc:c.desc??c.entries,generation:this.#epoch};this.#insert(staged,createKind(c),c.handle.index,entry);
      // A pipeline compiles beside the frame's other creations; the frame waits for it as for their checks.
      // A pipeline refused as its device is lost is the loss: its refusal waits for the queue's next answer, before which
      // the device's notice comes and refuses the frame as lost. It waits as `settled` does, on the device's one loss handler.
      if(value instanceof Promise){
        const raw=this.#raw;entry.value=null;
        const answered=()=>new Promise(resolve=>{
          if(this.#raw!==raw||this.#dead)return resolve();
          const wake=()=>{this.#waiters.delete(wake);resolve();};this.#waiters.add(wake);raw.queue.onSubmittedWorkDone().then(wake,wake);
        });
        scopes.push(value.then(made=>{entry.value=made;return null;},e=>answered().then(()=>({command_index:index,reason:`WebGPU validation: ${e.message}; fix: repair this command's descriptor`}))));
      }
    }
    finally {for(let n=0;n<3;n++)scopes.push(this.#raw.popErrorScope().then(error=>error?{command_index:index,reason:`WebGPU validation: ${error.message}; fix: repair this command's descriptor`}:null));}
  }
  #waitScopes(work,scopes) {
    if(work.encoded&&!work.owned)work.frame.bytes=work.frame.bytes.slice();
    this.#staged=work;
    work.checked=Promise.all(scopes).then(errors=>{work.refusal=errors.filter(Boolean).sort((a,b)=>a.command_index-b.command_index)[0];work.ready=true;},e=>{work.refusal={command_index:0,reason:`${e}; fix: recreate the device`};work.ready=true;});
  }
  #advance() {
    if(this.#dead)return;
    if(this.#staged) {
      if(!this.#staged.ready)return;
      const work=this.#staged;this.#staged=null;this.#finish(work);
    }
    while(!this.#staged&&this.#waiting.length)this.#start(this.#waiting.shift());
  }
  #finish(work) {
    if(work.refusal) {
      for(const entries of work.objects.values())for(const entry of entries.values()){this.#dropUploads(entry.value);entry.value?.destroy?.();}
      this.#validator?.finish(false);this.#reply(work.id,{name:'Refused',refusal:work.refusal});work.done=true;this.#recycle(work);return;
    }
    this.#raw.pushErrorScope('validation');
    try {
      if(work.encoded&&!work.resume) {
        const scopes=[];work.resume=this.#execute(work.frame,work.id,work.objects,scopes,work);
        if(scopes.length){this.#waitScopes(work,scopes);return;}
      }
      if(work.resume)work.resume(work.frame.bytes,work.id,work);else this.#execute(work.frame,work.id,work.objects,[],work);
      for(const [kind,entries] of work.objects)for(const [index,entry] of entries) {
        this.#insert(this.#objects,kind,index,entry);
        if(kind==='RenderPipeline')this.#reply(work.id,{name:'PipelineReady',handle:{index,generation:entry.generation}});
      }
      this.#validator?.finish(true);work.committed=true;this.#reply(work.id,{name:'Committed'});
      if(work.hasPicture)this.#reply(work.id,{name:'Presentation',outcome:{name:'NotReported'}});
      work.done=true;
      const frame=work.frame;
      // Only an uninterrupted local stream retains resolved handles. A byte-for-byte
      // header match includes the arena length; payload bytes remain this turn's.
      // Two layouts cover alternating upload ranges without an unbounded cache.
      if(frame.reader.live&&!frame.staging&&(frame.keep??=!frame.commands.some(c=>c&&(computeCommands?['Destroy','ReadTexture','ReadBuffer']:['Destroy','ReadTexture']).includes(c.name)))){
        this.#plan=frame.plan??{header:frame.header.slice(),checksum:frame.checksum,footer:work.bytes.slice(-8),frame,run:work.resume};
        this.#previous=work.previous;
        work.previous=null;
      }
    } catch(e) {
      for(const entries of work.objects.values())for(const entry of entries.values()){this.#dropUploads(entry.value);entry.value?.destroy?.();}
      this.#validator?.finish(false);this.#reply(work.id,{name:'Fault',command_index:null,reason:`${e}; frame may have run part-way; applied ${work.written??0} write bytes and ${work.submitted??0} command buffers; creations unpublished; fix: repair the frame before resubmitting`});
      work.done=true;
    } finally {
      const raw=this.#raw,epoch=this.#epoch;
      this.#track(raw.popErrorScope().then(error=>{if(error&&raw===this.#raw&&!this.#dead)this.#reply(work.id,{name:'Fault',command_index:null,reason:`${error.message}; frame may have run part-way; applied ${work.written??0} write bytes and ${work.submitted??0} command buffers; creations ${work.committed?'published':'unpublished'}; fix: repair the validated frame in generation ${epoch}`});}),work);
    }
  }
  #recycle(work) {
    if(!work.done||work.readers||this.#dead||this.#closed)return;
    work.objects.clear();
    work.bytes=work.encoded=work.frame=work.resume=work.previous=work.checked=null;
    this.#available.push(work);
  }
  #track(promise,work) {
    if(work)work.readers++;
    this.#tasks.add(promise);
    promise.finally(()=>{
      if(this.#tasks.delete(promise)&&work){work.readers--;this.#recycle(work);}
    });
  }
  #arena(frame,r) {
    if(r.offset>frame.bytes.length||r.length>frame.bytes.length-r.offset)fail('arena range');
    const at=frame.bytes.byteOffset+r.offset;
    if(!r.view||r.view.buffer!==frame.bytes.buffer||r.view.byteOffset!==at)
      r.view=new Uint8Array(frame.bytes.buffer,at,r.length);
    return r.view;
  }
  // Three buffers cover in-flight frames. The pool is capped across the device,
  // and exhaustion uses writeBuffer without waiting or changing the frame.
  #uploadPool(target,size) {
    size=Math.ceil(size/4)*4;
    if(size<262144||size>=8388608||this.#uploads.size>=4||this.#uploadBytes+size*3>33554432)return;
    const slots=[];
    this.#uploads.set(target,slots);
    this.#raw.pushErrorScope('out-of-memory');this.#raw.pushErrorScope('internal');this.#raw.pushErrorScope('validation');
    try {
      for(let i=0;i<3;i++) {
        const buffer=this.#raw.createBuffer({size,usage:6,mappedAtCreation:!this.#held});
        const slot={buffer,mapped:null,pending:false,used:false,dead:false,unavailable:false,confirmed:false};
        slots.push(slot);this.#uploadBytes+=size;
        slot.failed=()=>{
          slot.pending=false;
          if(slot.dead)return;
          slot.unavailable=true;
        };
        slot.ready=()=>{
          slot.pending=false;
          if(slot.dead)return;
          if(this.#held)buffer.unmap();
          else try{slot.mapped=new Uint8Array(buffer.getMappedRange());}catch{slot.failed();}
        };
        if(!this.#held)slot.mapped=new Uint8Array(buffer.getMappedRange());
      }
    }catch{this.#dropUploads(target);}
    finally {
      // Even an invalid allocation can expose a mapping; only its scopes confirm it.
      let pending=3;
      const checked=error=>{
        if(this.#uploads.get(target)!==slots)return;
        if(error)this.#dropUploads(target);
        else if(--pending===0)for(const slot of slots)slot.confirmed=true;
      };
      // Unconfirmed slots are never copied; their optional scopes cannot delay a frame's drain.
      for(let i=0;i<3;i++)this.#raw.popErrorScope().then(checked,()=>checked(true));
    }
  }
  #mapUpload(slot) {
    if(slot.dead||slot.unavailable||slot.used||slot.pending||slot.mapped||this.#held)return;
    slot.pending=true;
    try{slot.buffer.mapAsync(2).then(slot.ready,slot.failed);}catch{slot.failed();}
  }
  #dropUploads(target) {
    for(const [buffer,slots] of this.#uploads)if(!target||buffer===target) {
      for(const slot of slots){slot.dead=true;slot.mapped=null;slot.buffer.destroy();this.#uploadBytes-=slot.buffer.size;}
      this.#uploads.delete(buffer);
    }
  }
  /** Releases mapped upload ranges while the page is held or hidden. */
  hold(held) {
    this.#live();this.#held=held;
    /* WARMUP */ this.#warm?.hold(held); /* WARMUP_END */
    for(const slots of this.#uploads.values())for(const slot of slots) {
      if(held&&slot.mapped){slot.buffer.unmap();slot.mapped=null;}
      if(!held)this.#mapUpload(slot);
    }
  }
  #create(c,frame,staged/* WARMUP */,hint=false/* WARMUP_END */) {
    const d=c.desc,get=(kind,h)=>this.#lookup(kind,h,staged).value;
    const text=r=>new TextDecoder('utf-8',{fatal:true}).decode(this.#arena(frame,r));
    switch(c.name) {
      case 'CreateBuffer':{
        const size=number(d.size);let buffer;
        try{buffer=this.#raw.createBuffer({size,usage:((d.usage&3)<<2)|((d.usage&124)<<2)});}
        catch(error){fail(`buffer allocation failed: ${error}; reduce the allocation or rebuild the device`);}
        if(d.usage&2)this.#uploadPool(buffer,size);
        return buffer;
      }
      case 'CreateTexture':case mipCommands&&'CreateMipTexture':return this.#raw.createTexture({size:{...d.size,depthOrArrayLayers:d.layers||1},...(mipCommands?{mipLevelCount:c.levels??1}:{}),format:format(d.format),sampleCount:d.samples.tag,usage:textureUsage(d.usage,globalThis.GPUTextureUsage)});
      case 'CreateTextureView':{const t=this.#lookup('Texture',c.texture,staged);return t.value.createView(t.desc.layers?{dimension:'2d-array'}:undefined);}
      case 'CreateSampler':return this.#raw.createSampler({addressModeU:choice(d.address),addressModeV:choice(d.address),addressModeW:choice(d.address),magFilter:choice(d.mag),minFilter:choice(d.min),mipmapFilter:choice(d.mipmap),compare:d.compare?choice(d.compare):undefined});
      case 'CreateAnisotropicSampler':return this.#raw.createSampler({addressModeU:choice(d.address),addressModeV:choice(d.address),addressModeW:choice(d.address),magFilter:choice(d.mag),minFilter:choice(d.min),mipmapFilter:choice(d.mipmap),compare:d.compare?choice(d.compare):undefined,maxAnisotropy:c.anisotropy});
      case 'CreateShaderModule':return this.#raw.createShaderModule({code:text(c.source)});
      case 'CreateBindGroupLayout':return this.#raw.createBindGroupLayout({entries:c.entries.map(e=>{
        const b={binding:e.binding,visibility:e.visibility.name==='VertexFragment'?3:e.visibility.name==='Vertex'?1:e.visibility.name==='Fragment'?2:computeCommands&&e.visibility.name==='Compute'?4:fail('binding visibility')};
        switch(e.kind.name){
          case 'Uniform':b.buffer={type:'uniform'};break;case 'StorageRead':b.buffer={type:'read-only-storage'};break;
          case 'Texture':b.texture={sampleType:'float'};break;case 'DepthTexture':b.texture={sampleType:'depth'};break;case 'TextureArray':b.texture={sampleType:'float',viewDimension:'2d-array'};break;
          case 'Sampler':b.sampler={type:'filtering'};break;case 'ComparisonSampler':b.sampler={type:'comparison'};break;
          default:if(computeCommands){
            if(e.kind.name==='StorageReadWrite')b.buffer={type:'storage'};
            else if(e.kind.name==='StorageTextureWriteRgba16Float')b.storageTexture={access:'write-only',format:'rgba16float'};
            else if(e.kind.name==='StorageTextureWriteR32Float')b.storageTexture={access:'write-only',format:'r32float'};
            else if(e.kind.name==='StorageTextureWriteRgba8Unorm')b.storageTexture={access:'write-only',format:'rgba8unorm'};
            else if(e.kind.name==='TextureUnfilterable')b.texture={sampleType:'unfilterable-float'};
            else if(e.kind.name==='TextureUint')b.texture={sampleType:'uint'};
            else fail('binding kind');
            break;
          }fail('binding kind');
        }return b;
      })});
      case 'CreateBindGroup':return this.#raw.createBindGroup({layout:get('BindGroupLayout',c.layout),entries:c.entries.map(e=>{
        const r=e.resource;return {binding:e.binding,resource:r.name==='Buffer'?{buffer:get('Buffer',r.handle),offset:number(r.offset),size:number(r.size)}:r.name==='Texture'?get('TextureView',r.view):get('Sampler',r.handle)};
      })});
      case 'CreatePipelineLayout':return this.#raw.createPipelineLayout({bindGroupLayouts:c.groups.map(h=>get('BindGroupLayout',h))});
      case 'CreateRenderPipeline':return (
        /* WARMUP */ hint?describeOnly:this.#warm?.target(c.handle.index)?? /* WARMUP_END */
        this.#raw
      ).createRenderPipelineAsync({
        layout:get('PipelineLayout',d.layout),
        vertex:{module:get('ShaderModule',d.shader),entryPoint:text(d.vertex_entry),buffers:d.vertices.map(v=>({arrayStride:number(v.stride),stepMode:choice(v.step),attributes:v.attributes.map(a=>({format:a.format.name.toLowerCase(),offset:number(a.offset),shaderLocation:a.location}))}))},
        fragment:d.fragment_entry?{module:get('ShaderModule',d.shader),entryPoint:text(d.fragment_entry),targets:d.targets.map(t=>({format:format(t.format),writeMask:t.write_mask,blend:t.blend?{color:blend(t.blend.color),alpha:blend(t.blend.alpha)}:undefined}))}:undefined,
        depthStencil:d.depth?{format:format(d.depth.format),depthWriteEnabled:d.depth.write,depthCompare:choice(d.depth.compare),depthBias:d.depth.bias_constant,depthBiasSlopeScale:scalar(d.depth.bias_slope),stencilFront:stencil(d.depth.stencil.front),stencilBack:stencil(d.depth.stencil.back),stencilReadMask:d.depth.stencil.read_mask,stencilWriteMask:d.depth.stencil.write_mask}:undefined,
        primitive:{topology:choice(d.topology),stripIndexFormat:d.strip_index?choice(d.strip_index):undefined,cullMode:choice(d.cull),frontFace:choice(d.front)},multisample:{count:d.samples.tag},
      });
      default:if(computeCommands){
        if(c.name==='CreateTextureViewMip'){const t=this.#lookup('Texture',c.texture,staged);return t.value.createView({...(t.desc.layers?{dimension:'2d-array'}:{}),baseMipLevel:c.base_mip,mipLevelCount:c.mip_count});}
        if(c.name==='CreateComputePipeline')return this.#raw.createComputePipelineAsync({layout:get('PipelineLayout',d.layout),compute:{module:get('ShaderModule',d.shader),entryPoint:text(d.entry)}});
      }fail('creation command');
    }
  }
  #execute(frame,id,staged=new Map(),scopes=[],work={}) {
    const get=(kind,h)=>this.#lookup(kind,h,staged).value;let encoder,passId,tsSlot,tsTimed,tsFlushed=false,tsCount=0;
    const overlay=frame.direct?new Map():staged;
    const s={frame,index:0,run:true,pass:null,direct:frame.direct,defer:frame.direct?[]:null,ref:(kind,index,g)=>this.#reference(kind,index,g,overlay)};
    const textures=new Map();
    let buffers;if(computeCommands)buffers=new Map();
    const submitted=[null],uploads=[];
    const flush=()=>{if(encoder){
      submitted[0]=encoder.finish();this.#raw.queue.submit(submitted);work.submitted=(work.submitted??0)+1;encoder=undefined;
      if(gpuTimestamps&&tsSlot&&tsSlot.passes.length)tsFlushed=true;
      for(const slot of uploads){slot.used=false;this.#mapUpload(slot);}uploads.length=0;
    }};
    const abandon=()=>{if(s.pass&&typeof s.pass.end==='function')try{s.pass.end();}catch{}s.pass=null;encoder=undefined;for(const slot of uploads){slot.used=false;this.#mapUpload(slot);}uploads.length=0;if(computeCommands){if(s.cpass&&typeof s.cpass.end==='function')try{s.cpass.end();}catch{}s.cpass=null;}if(gpuTimestamps){if(tsSlot){const slot=tsSlot;tsSlot=undefined;if(tsFlushed){const done=this.#raw.queue.onSubmittedWorkDone?.();if(done?.then)done.then(()=>tsRelease(this,slot),()=>tsRetire(this,slot));else tsRetire(this,slot);}else tsRelease(this,slot);}tsFlushed=false;}};
    const commandEncoder=()=>encoder??=this.#raw.createCommandEncoder();
    const command=c=>{
      if(createKind(c))return;
      switch(c.name) {
        case 'Destroy':{
          flush();const entry=this.#lookup(c.kind.name,c.handle,staged);this.#dropUploads(entry.value);entry.value?.destroy?.();entry.value=null;entry.retired=true;break;
        }
        case 'WriteBuffer':{
          // Queue writes precede submitted copies; preserve command order at each write.
          flush();const target=c.resolved??=get('Buffer',c.buffer),offset=number(c.offset),bytes=this.#arena(frame,c.bytes);
          if(offset%4||bytes.length%4||offset>target.size||bytes.length>target.size-offset)fail('buffer range');
          let slots=bytes.length>=262144&&bytes.length<8388608?this.#uploads.get(target):null;
          if(!slots&&target.size>=8388608&&bytes.length>=262144&&bytes.length<8388608){
            this.#uploadPool(target,bytes.length);slots=this.#uploads.get(target);
          }
          let slot;
          if(slots)for(let i=0;i<slots.length;i++)if(slots[i].confirmed&&slots[i].mapped&&!slots[i].used&&slots[i].buffer.size>=bytes.length){slot=slots[i];break;}
          if(slot){slot.mapped.set(bytes);slot.buffer.unmap();slot.mapped=null;slot.used=true;uploads.push(slot);commandEncoder().copyBufferToBuffer(slot.buffer,0,target,offset,bytes.length);}
          else this.#raw.queue.writeBuffer(target,offset,bytes);
          work.written=(work.written??0)+bytes.length;break;
        }
        case 'WriteTexture':case mipCommands&&'WriteTextureMip':{flush();const t=this.#lookup('Texture',c.texture,staged),bs=blockSize(t.desc.format.name),w=Math.ceil(c.region.width/bs)*bs,h=Math.ceil(c.region.height/bs)*bs;this.#raw.queue.writeTexture({texture:t.value,...(mipCommands?{mipLevel:c.mip??0}:{}),origin:{x:c.region.x,y:c.region.y,z:c.layer}},this.#arena(frame,c.bytes),{bytesPerRow:c.bytes_per_row,rowsPerImage:Math.ceil(c.region.height/bs)},{width:w,height:h});work.written=(work.written??0)+c.bytes.length;break;}
        case 'BeginRenderPass':{
          const d=c.desc;passId=d.pass;
          const desc=c.resolved ??= {colorAttachments:d.colors.map(a=>({view:get('TextureView',a.view),resolveTarget:a.resolve?get('TextureView',a.resolve):undefined,loadOp:choice(a.load),storeOp:choice(a.store),clearValue:a.load.value?.map(scalar)})),depthStencilAttachment:d.depth?{view:get('TextureView',d.depth.view),depthLoadOp:choice(d.depth.load),depthStoreOp:choice(d.depth.store),depthClearValue:d.depth.load.value===undefined?undefined:scalar(d.depth.load.value)}:undefined};
          if(gpuTimestamps){
            tsTimed=false;
            if((this.#caps&256)&&tsCount<MAX_TS_PASSES){
              const slot=tsSlot===undefined?tsSlot=tsAcquire(this,this.#raw):tsSlot;
              if(slot){
                const idx=slot.passes.length;slot.passes.push(passId);tsCount++;tsTimed=true;
                desc.timestampWrites={querySet:slot.querySet,beginningOfPassWriteIndex:idx*2,endOfPassWriteIndex:idx*2+1};
              }else if(desc.timestampWrites)desc.timestampWrites=undefined;
            }else if(desc.timestampWrites)desc.timestampWrites=undefined;
          }
          s.pass=commandEncoder().beginRenderPass(desc);
          break;
        }
        case 'EndRenderPass':s.pass.end();s.pass=null;if(!gpuTimestamps||!tsTimed)this.#reply(id,{name:'PassTime',pass:passId,nanos:null});break;
        case 'ReadTexture':flush();this.#readback(c,id,staged);work.submitted=(work.submitted??0)+1;break;
        case 'CopyTexture':commandEncoder().copyTextureToTexture({texture:get('Texture',c.source),origin:{x:c.region.x,y:c.region.y}},{texture:get('Texture',c.target),origin:{x:c.x,y:c.y}},{width:c.region.width,height:c.region.height});break;
        case 'Present':{
          work.hasPicture=true;
          if(c.target.name==='Surface') {
            const p=c.presentation??=(()=>{
              const s=this.#surfaces.get(c.target.surface),t=this.#lookup('Texture',c.target.texture,staged);
              if(!s)fail(`surface ${c.target.surface} absent; attach it`);
              return {surface:s,source:{texture:t.value},target:{texture:null},size:t.desc.size,format:t.desc.format.name};
            })();
            if(p.size.width!==p.surface.canvas.width||p.size.height!==p.surface.canvas.height||p.format!=='Rgba8Unorm')fail('canvas copy contract');
            p.target.texture=p.surface.context.getCurrentTexture();
            commandEncoder().copyTextureToTexture(p.source,p.target,p.size);
          }break;
        }
        default:if(computeCommands)switch(c.name){
          case 'BeginComputePass':{
            const desc={};
            if(gpuTimestamps&&(this.#caps&256)){
              const slot=tsCount<MAX_TS_PASSES?(tsSlot===undefined?tsSlot=tsAcquire(this,this.#raw):tsSlot):null;
              if(slot){
                const idx=slot.passes.length;slot.passes.push(c.desc.pass);tsCount++;
                desc.timestampWrites={querySet:slot.querySet,beginningOfPassWriteIndex:idx*2,endOfPassWriteIndex:idx*2+1};
              }else this.#reply(id,{name:'PassTime',pass:c.desc.pass,nanos:null});
            }
            s.cpass=commandEncoder().beginComputePass(desc);break;
          }
          case 'SetComputePipeline':s.cpass.setPipeline(get('ComputePipeline',c.handle));break;
          case 'SetComputeBindGroup':s.cpass.setBindGroup(c.index,get('BindGroup',c.handle));break;
          case 'DispatchWorkgroups':s.cpass.dispatchWorkgroups(c.x,c.y,c.z);break;
          case 'DispatchWorkgroupsIndirect':s.cpass.dispatchWorkgroupsIndirect(get('Buffer',c.buffer),number(c.offset));break;
          case 'EndComputePass':s.cpass.end();s.cpass=null;break;
          case 'ReadBuffer':{
            flush();const raw=this.#raw,epoch=this.#epoch;
            readBuffer(get('Buffer',c.buffer),raw,c,id,()=>raw===this.#raw&&!this.#dead&&!this.#closed&&epoch===this.#epoch,(sub,body)=>this.#reply(sub,body),(p,w)=>this.#track(p,w),work);
            work.submitted=(work.submitted??0)+1;break;
          }
          default:fail('unimplemented command');
        }else fail('unimplemented command');
      }
    };
    s.command=c=>{
      if(!s.direct)return command(c);
      const pass=s.pass;let cpass;if(computeCommands)cpass=s.cpass;
      this.#checkCommand(c,s,overlay);s.pass=pass;if(computeCommands)s.cpass=cpass;
      const texture=h=>textures.get(h.index)??this.#lookup('Texture',h,staged).desc;
      this.#preflightCommand(c,frame,textures,this.#raw.limits,texture);
      if(computeCommands)preflightCompute(c,frame,buffers,this.#raw.limits,texture,h=>buffers.get(h.index)??this.#lookup('Buffer',h,staged).desc,(f,r)=>this.#arena(f,r));
      if(createKind(c)) {
        if(!frame.staging)fail('encoder creation metadata');
        this.#stage(c,frame,staged,scopes,s.index);this.#insert(overlay,createKind(c),c.handle.index,staged.get(createKind(c)).get(c.handle.index));return;
      }
      if(s.defer){s.defer.push(()=>command(c));if(c.name==='BeginRenderPass')s.pass=true;if(c.name==='EndRenderPass')s.pass=null;if(computeCommands){if(c.name==='BeginComputePass')s.cpass=true;if(c.name==='EndComputePass')s.cpass=null;}}
      else command(c);
    };
    const r=frame.reader;
    try { if(frame.direct) {
      for(;s.index<frame.count;s.index++)this.#visit(r,s);
      if(r.at!==r.end)fail('trailing command bytes');
      if(s.pass)fail('unterminated render pass');
      if(computeCommands&&s.cpass)fail('unterminated compute pass');
      return (bytes=frame.bytes,next=id,nextWork=work)=>{
        frame.bytes=bytes;id=next;work=nextWork;if(gpuTimestamps){tsCount=0;tsSlot=undefined;tsFlushed=false;}
        try{
          for(const action of s.defer)action();
          if(gpuTimestamps&&tsSlot){
            const slot=tsSlot,passes=slot.passes.length?tsEncode(slot,commandEncoder()):null;
            flush();tsSlot=undefined;tsFlushed=false;
            if(passes){const raw=this.#raw,epoch=this.#epoch;this.#track(tsReadback(this,slot,passes,id,()=>raw===this.#raw&&!this.#dead&&!this.#closed&&epoch===this.#epoch,(sub,body)=>this.#reply(sub,body)),work);}
            else tsRelease(this,slot);
          }else{if(gpuTimestamps){tsSlot=undefined;tsFlushed=false;}flush();}
        }catch(e){abandon();throw e;}
      };
    }
    for(;s.index<frame.offsets.length;s.index++){r.at=frame.offsets[s.index];this.#visit(r,s);}
    if(gpuTimestamps&&tsSlot){
      const slot=tsSlot,passes=slot.passes.length?tsEncode(slot,commandEncoder()):null;
      flush();tsSlot=undefined;tsFlushed=false;
      if(passes){const raw=this.#raw,epoch=this.#epoch;this.#track(tsReadback(this,slot,passes,id,()=>raw===this.#raw&&!this.#dead&&!this.#closed&&epoch===this.#epoch,(sub,body)=>this.#reply(sub,body)),work);}
      else tsRelease(this,slot);
    }else{if(gpuTimestamps){tsSlot=undefined;tsFlushed=false;}flush();}}catch(e){abandon();throw e;}
  }

  #readback(c,id,staged) {
    const entry=this.#lookup('Texture',c.texture,staged),d=entry.desc,{width,height}=d.size;
    const bpp=d.format.name==='R8Unorm'?1:d.format.name==='Rgba16Float'?8:4,row=width*bpp,pitch=Math.ceil(row/256)*256;
    const raw=this.#raw,epoch=this.#epoch,buffer=raw.createBuffer({size:pitch*height,usage:9});
    const encoder=raw.createCommandEncoder();encoder.copyTextureToBuffer({texture:entry.value,aspect:d.format.name==='Depth32Float'?'depth-only':'all'},{buffer,bytesPerRow:pitch},{width,height});raw.queue.submit([encoder.finish()]);
    const live=()=>raw===this.#raw&&!this.#dead&&!this.#closed&&epoch===this.#epoch;
    this.#track(buffer.mapAsync(1).then(()=>{
      if(live()) {
        const mapped=new Uint8Array(buffer.getMappedRange()),bytes=new Uint8Array(row*height);
        for(let y=0;y<height;y++)bytes.set(mapped.subarray(y*pitch,y*pitch+row),y*row);
        this.#reply(id,{name:'Readback',id:c.into,width,height,format:d.format,bytes});
      }
    },e=>{if(live())this.#reply(id,{name:'Fault',command_index:null,reason:`${e}; fix: retry readback`});}).finally(()=>{try{buffer.unmap();}catch{}try{buffer.destroy();}catch{}}));
  }
  #configure(raw,canvas,width=canvas.width,height=canvas.height) {
    if(!Number.isInteger(width)||!Number.isInteger(height)||width<=0||height<=0||width>raw.limits.maxTextureDimension2D||height>raw.limits.maxTextureDimension2D)fail('canvas dimensions must be positive integers within device limits');
    const context=canvas.getContext('webgpu');if(!context)fail('canvas context');
    canvas.width=width;canvas.height=height;context.configure({device:raw,format:'rgba8unorm',usage:18,alphaMode:'opaque'});return {canvas,context};
  }
  #surfaceEdit(){this.#live();if(this.#staged||this.#waiting.length)throw Error('surface busy; fix: poll staged submissions before changing attachments');this.#plan=this.#previous=null;}
  async attach(id,canvas) {this.#surfaceEdit();if(this.#dead)fail('device lost');if(this.#surfaces.has(id))fail('surface already attached');const s=this.#configure(this.#raw,canvas);this.#surfaces.set(id,s);this.#validator?.surface(id,true);}
  async resize(id,width,height) {this.#surfaceEdit();const s=this.#surfaces.get(id);if(!s)fail(`surface ${id} missing; attach it`);this.#configure(this.#raw,s.canvas,width,height);}
  detach(id) {this.#surfaceEdit();const s=this.#surfaces.get(id);if(!s)fail(`surface ${id} missing; attach it`);s.context.unconfigure();this.#surfaces.delete(id);this.#validator?.surface(id,false);}
  async recover() {
    this.#live();
    if(this.#recovery)throw Error('recovery pending; fix: await the current recovery attempt');
    if(!this.#dead)throw Error('device not lost; fix: continue using this session');
    if(this.#epoch===0xffffffff)throw Error('device generation exhausted; fix: open a new session');
    if(!this.#request)throw Error('recovery unavailable; fix: supply a device factory');
    const attempt={};this.#recovery=attempt;let raw;
    try {
      raw=await this.#request();
      this.#live();if(this.#recovery!==attempt)throw Error('recovery cancelled; fix: recover the live session');
      if((capabilitiesOf(raw)&this.#caps)!==this.#caps)throw Error('recovered device lacks granted capabilities; fix: open a new session');
      for(const s of this.#surfaces.values())this.#configure(raw,s.canvas);
      this.#validator?.reset(this.#epoch+1,[...this.#surfaces.keys()]);
      this.#validator?.capabilities?.(this.#caps);
      if(gpuTimestamps)tsDrop(this);
      this.#epoch++;this.#raw=raw;this.#dead=false;this.#objects.clear();this.#watch(raw);
    }catch(e){raw?.destroy();throw e;}
    finally{if(this.#recovery===attempt)this.#recovery=null;}
  }
  free(){if(this.#closed)return;/* WARMUP */ this.#warm?.close();this.#warm=null; /* WARMUP_END */ this.#closed=true;this.#recovery=null;this.#plan=this.#previous=null;this.#encoded=new WeakMap();if(gpuTimestamps)tsDrop(this);this.#dropUploads();this.#raw.destroy();this.#validator?.free();this.#validator=null;this.#objects.clear();this.#waiting=[];this.#staged=null;}
}
