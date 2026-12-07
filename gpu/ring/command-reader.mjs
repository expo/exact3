// Generated from Rust wire declarations; run the frames generator.
export function textureUsage(bits,api){let out=0;for(const [bit,name] of [[1,"COPY_SRC"],[2,"COPY_DST"],[4,"TEXTURE_BINDING"],[8,"RENDER_ATTACHMENT"],[16,"TRANSIENT_ATTACHMENT"],[32,"STORAGE_BINDING"]])if(bits&bit){if(!api?.[name])throw Error('unsupported TransientAttachments; fix: use a device granting the capability or remove TRANSIENT');out|=api[name];}return out;}
export const mipCommands=typeof EXACT_GPU_MIPS==='undefined'||EXACT_GPU_MIPS;
function read0(r){return {index:r.u32(),generation:r.u32()};}
function read1(r){return {size:r.u64(),usage:r.u32()};}
function read3(r){return {width:r.u32(),height:r.u32()};}
function read4(r){switch(r.u32()){case 0:return {tag:0,name:'Rgba8Unorm'};case 1:return {tag:1,name:'Rgba8UnormSrgb'};case 2:return {tag:2,name:'Bgra8Unorm'};case 3:return {tag:3,name:'Bgra8UnormSrgb'};case 4:return {tag:4,name:'Depth32Float'};case 5:return {tag:5,name:'R8Unorm'};case 6:return {tag:6,name:'Rgba16Float'};case 7:return {tag:7,name:'Rg16Float'};case 8:return {tag:8,name:'R32Uint'};case 9:return {tag:9,name:'R32Float'};case 10:return {tag:10,name:'Astc4x4Unorm'};case 11:return {tag:11,name:'Astc4x4UnormSrgb'};case 12:return {tag:12,name:'Astc8x8Unorm'};case 13:return {tag:13,name:'Astc8x8UnormSrgb'};case 14:return {tag:14,name:'Bc7RgbaUnorm'};case 15:return {tag:15,name:'Bc7RgbaUnormSrgb'};default:r.fail('unknown wire tag');}}
function read5(r){switch(r.u32()){case 1:return {tag:1,name:'One'};case 4:return {tag:4,name:'Four'};default:r.fail('unknown wire tag');}}
function read2(r){return {size:read3(r),format:read4(r),usage:r.u32(),samples:read5(r),layers:r.u32()};}
function read7(r){switch(r.u32()){case 0:return {tag:0,name:'ClampToEdge'};case 1:return {tag:1,name:'Repeat'};case 2:return {tag:2,name:'MirrorRepeat'};default:r.fail('unknown wire tag');}}
function read8(r){switch(r.u32()){case 0:return {tag:0,name:'Nearest'};case 1:return {tag:1,name:'Linear'};default:r.fail('unknown wire tag');}}
function read10(r){switch(r.u32()){case 0:return {tag:0,name:'Never'};case 1:return {tag:1,name:'Less'};case 2:return {tag:2,name:'Equal'};case 3:return {tag:3,name:'LessEqual'};case 4:return {tag:4,name:'Greater'};case 5:return {tag:5,name:'NotEqual'};case 6:return {tag:6,name:'GreaterEqual'};case 7:return {tag:7,name:'Always'};default:r.fail('unknown wire tag');}}
function read9(r){return r.bool()?read10(r):null;}
function read6(r){return {address:read7(r),mag:read8(r),min:read8(r),mipmap:read8(r),compare:read9(r)};}
function read11(r){return {offset:r.u32(),length:r.u32()};}
function read14(r){switch(r.u32()){case 0:return {tag:0,name:'Vertex'};case 1:return {tag:1,name:'Fragment'};case 2:return {tag:2,name:'VertexFragment'};case 3:return {tag:3,name:'Compute'};default:r.fail('unknown wire tag');}}
function read15(r){switch(r.u32()){case 0:return {tag:0,name:'Uniform'};case 1:return {tag:1,name:'StorageRead'};case 2:return {tag:2,name:'Texture'};case 3:return {tag:3,name:'Sampler'};case 4:return {tag:4,name:'DepthTexture'};case 5:return {tag:5,name:'ComparisonSampler'};case 6:return {tag:6,name:'TextureArray'};case 7:return {tag:7,name:'StorageReadWrite'};case 8:return {tag:8,name:'StorageTextureWriteRgba16Float'};case 9:return {tag:9,name:'StorageTextureWriteR32Float'};case 10:return {tag:10,name:'StorageTextureWriteRgba8Unorm'};case 11:return {tag:11,name:'TextureUnfilterable'};case 12:return {tag:12,name:'TextureUint'};default:r.fail('unknown wire tag');}}
function read13(r){return {binding:r.u32(),visibility:read14(r),kind:read15(r)};}
function read12(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read13(r));return out;}
function read18(r){switch(r.u32()){case 0:return {tag:0,name:'Buffer',handle:read0(r),offset:r.u64(),size:r.u64()};case 1:return {tag:1,name:'Texture',view:read0(r)};case 2:return {tag:2,name:'Sampler',handle:read0(r)};default:r.fail('unknown wire tag');}}
function read17(r){return {binding:r.u32(),resource:read18(r)};}
function read16(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read17(r));return out;}
function read19(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read0(r));return out;}
function read21(r){return r.bool()?read11(r):null;}
function read24(r){switch(r.u32()){case 0:return {tag:0,name:'Vertex'};case 1:return {tag:1,name:'Instance'};default:r.fail('unknown wire tag');}}
function read27(r){switch(r.u32()){case 0:return {tag:0,name:'Float32'};case 1:return {tag:1,name:'Float32x2'};case 2:return {tag:2,name:'Float32x3'};case 3:return {tag:3,name:'Float32x4'};case 4:return {tag:4,name:'Uint32'};case 5:return {tag:5,name:'Unorm8x4'};default:r.fail('unknown wire tag');}}
function read26(r){return {format:read27(r),offset:r.u64(),location:r.u32()};}
function read25(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read26(r));return out;}
function read23(r){return {stride:r.u64(),step:read24(r),attributes:read25(r)};}
function read22(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read23(r));return out;}
function read33(r){switch(r.u32()){case 0:return {tag:0,name:'Zero'};case 1:return {tag:1,name:'One'};case 2:return {tag:2,name:'Src'};case 3:return {tag:3,name:'OneMinusSrc'};case 4:return {tag:4,name:'SrcAlpha'};case 5:return {tag:5,name:'OneMinusSrcAlpha'};case 6:return {tag:6,name:'Dst'};case 7:return {tag:7,name:'OneMinusDst'};case 8:return {tag:8,name:'DstAlpha'};case 9:return {tag:9,name:'OneMinusDstAlpha'};case 10:return {tag:10,name:'Constant'};case 11:return {tag:11,name:'OneMinusConstant'};default:r.fail('unknown wire tag');}}
function read34(r){switch(r.u32()){case 0:return {tag:0,name:'Add'};case 1:return {tag:1,name:'Subtract'};case 2:return {tag:2,name:'ReverseSubtract'};case 3:return {tag:3,name:'Min'};case 4:return {tag:4,name:'Max'};default:r.fail('unknown wire tag');}}
function read32(r){return {src:read33(r),dst:read33(r),operation:read34(r)};}
function read31(r){return {color:read32(r),alpha:read32(r)};}
function read30(r){return r.bool()?read31(r):null;}
function read29(r){return {format:read4(r),blend:read30(r),write_mask:r.u32()};}
function read28(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read29(r));return out;}
function read39(r){switch(r.u32()){case 0:return {tag:0,name:'Keep'};case 1:return {tag:1,name:'Zero'};case 2:return {tag:2,name:'Replace'};case 3:return {tag:3,name:'Invert'};case 4:return {tag:4,name:'IncrementClamp'};case 5:return {tag:5,name:'DecrementClamp'};case 6:return {tag:6,name:'IncrementWrap'};case 7:return {tag:7,name:'DecrementWrap'};default:r.fail('unknown wire tag');}}
function read38(r){return {compare:read10(r),fail:read39(r),depth_fail:read39(r),pass:read39(r)};}
function read37(r){return {front:read38(r),back:read38(r),read_mask:r.u32(),write_mask:r.u32()};}
function read36(r){return {format:read4(r),write:r.bool(),compare:read10(r),stencil:read37(r),bias_constant:r.i32(),bias_slope:r.u32()};}
function read35(r){return r.bool()?read36(r):null;}
function read40(r){switch(r.u32()){case 0:return {tag:0,name:'PointList'};case 1:return {tag:1,name:'LineList'};case 2:return {tag:2,name:'LineStrip'};case 3:return {tag:3,name:'TriangleList'};case 4:return {tag:4,name:'TriangleStrip'};default:r.fail('unknown wire tag');}}
function read42(r){switch(r.u32()){case 0:return {tag:0,name:'Uint16'};case 1:return {tag:1,name:'Uint32'};default:r.fail('unknown wire tag');}}
function read41(r){return r.bool()?read42(r):null;}
function read43(r){switch(r.u32()){case 0:return {tag:0,name:'None'};case 1:return {tag:1,name:'Front'};case 2:return {tag:2,name:'Back'};default:r.fail('unknown wire tag');}}
function read44(r){switch(r.u32()){case 0:return {tag:0,name:'Ccw'};case 1:return {tag:1,name:'Cw'};default:r.fail('unknown wire tag');}}
function read20(r){return {layout:read0(r),shader:read0(r),vertex_entry:read11(r),fragment_entry:read21(r),vertices:read22(r),targets:read28(r),depth:read35(r),topology:read40(r),strip_index:read41(r),samples:read5(r),cull:read43(r),front:read44(r)};}
function read45(r){switch(r.u32()){case 0:return {tag:0,name:'Buffer'};case 1:return {tag:1,name:'Texture'};case 2:return {tag:2,name:'TextureView'};case 3:return {tag:3,name:'Sampler'};case 4:return {tag:4,name:'ShaderModule'};case 5:return {tag:5,name:'BindGroupLayout'};case 6:return {tag:6,name:'BindGroup'};case 7:return {tag:7,name:'PipelineLayout'};case 8:return {tag:8,name:'RenderPipeline'};case 9:return {tag:9,name:'ComputePipeline'};default:r.fail('unknown wire tag');}}
function read46(r){return {x:r.u32(),y:r.u32(),width:r.u32(),height:r.u32()};}
function read50(r){return r.bool()?read0(r):null;}
function read52(r){return [r.u32(),r.u32(),r.u32(),r.u32()];}
function read51(r){switch(r.u32()){case 0:return {tag:0,name:'Load'};case 1:return {tag:1,name:'Clear',value:read52(r)};default:r.fail('unknown wire tag');}}
function read53(r){switch(r.u32()){case 0:return {tag:0,name:'Store'};case 1:return {tag:1,name:'Discard'};default:r.fail('unknown wire tag');}}
function read49(r){return {view:read0(r),resolve:read50(r),load:read51(r),store:read53(r)};}
function read48(r){const n=r.length(),out=[];for(let i=0;i<n;i++)out.push(read49(r));return out;}
function read56(r){switch(r.u32()){case 0:return {tag:0,name:'Load'};case 1:return {tag:1,name:'Clear',value:r.u32()};default:r.fail('unknown wire tag');}}
function read55(r){return {view:read0(r),load:read56(r),store:read53(r)};}
function read54(r){return r.bool()?read55(r):null;}
function read47(r){return {colors:read48(r),depth:read54(r),reads:read19(r),pass:r.u32()};}
function read59(r){return {backend:r.u32(),vendor:r.u32(),device:r.u32()};}
function read58(r){return {texture:read0(r),adapter:read59(r),format:read4(r),size:read3(r),generation:r.u32(),producer_completion:r.u64(),consumer_release:r.u64()};}
function read57(r){switch(r.u32()){case 0:return {tag:0,name:'Surface',surface:r.u32(),texture:read0(r)};case 1:return {tag:1,name:'SharedTexture',texture:read0(r)};case 2:return {tag:2,name:'CompletedImage',image:read58(r)};default:r.fail('unknown wire tag');}}
function read60(r){return {layout:read0(r),shader:read0(r),entry:read11(r)};}
function read61(r){return {reads:read19(r),writes:read19(r),pass:r.u32()};}
function CreateBuffer(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:0,name:'CreateBuffer',handle:read0(r),desc:read1(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateTexture(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:1,name:'CreateTexture',handle:read0(r),desc:read2(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateTextureView(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:2,name:'CreateTextureView',handle:read0(r),texture:read0(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateSampler(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:3,name:'CreateSampler',handle:read0(r),desc:read6(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateShaderModule(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:4,name:'CreateShaderModule',handle:read0(r),source:read11(r),requires:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateBindGroupLayout(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:5,name:'CreateBindGroupLayout',handle:read0(r),entries:read12(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateBindGroup(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:6,name:'CreateBindGroup',handle:read0(r),layout:read0(r),entries:read16(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreatePipelineLayout(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:7,name:'CreatePipelineLayout',handle:read0(r),groups:read19(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateRenderPipeline(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:8,name:'CreateRenderPipeline',handle:read0(r),desc:read20(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function Destroy(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:9,name:'Destroy',kind:read45(r),handle:read0(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function WriteBuffer(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:10,name:'WriteBuffer',buffer:read0(r),offset:r.u64(),bytes:read11(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function WriteTexture(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:11,name:'WriteTexture',texture:read0(r),region:read46(r),bytes:read11(r),bytes_per_row:r.u32(),layer:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function BeginRenderPass(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:12,name:'BeginRenderPass',desc:read47(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function SetPipeline(r,s){
  const p=r.take(8);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true);
  
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('RenderPipeline',v0,v1);
  s.reads=h0.desc.targets.some(t=>t.blend&&[t.blend.color,t.blend.alpha].some(c=>c.src.tag>9||c.dst.tag>9));
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setPipeline(h0.value));else s.pass.setPipeline(h0.value);}
}
function SetBindGroup(r,s){
  const p=r.take(12);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getUint32(p+8,true);
  
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('BindGroup',v1,v2);
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setBindGroup(v0,h0.value));else s.pass.setBindGroup(v0,h0.value);}
}
function SetVertexBuffer(r,s){
  const p=r.take(28);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getUint32(p+8,true),v3=r.safe(r.view.getUint32(p+12,true)+r.view.getUint32(p+16,true)*4294967296),v4=r.safe(r.view.getUint32(p+20,true)+r.view.getUint32(p+24,true)*4294967296);
  
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('Buffer',v1,v2);
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setVertexBuffer(v0,h0.value,v3,v4));else s.pass.setVertexBuffer(v0,h0.value,v3,v4);}
}
function SetIndexBuffer(r,s){
  const p=r.take(28);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getUint32(p+8,true),v3=r.safe(r.view.getUint32(p+12,true)+r.view.getUint32(p+16,true)*4294967296),v4=r.safe(r.view.getUint32(p+20,true)+r.view.getUint32(p+24,true)*4294967296);
  if(v2!==0&&v2!==1)r.fail('unknown wire tag');
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('Buffer',v0,v1);
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setIndexBuffer(h0.value,(v2===0?'uint16':v2===1?'uint32':r.fail('unknown wire tag')),v3,v4));else s.pass.setIndexBuffer(h0.value,(v2===0?'uint16':v2===1?'uint32':r.fail('unknown wire tag')),v3,v4);}
}
function SetViewport(r,s){
  const p=r.take(24);
  const v0=r.view.getFloat32(p+0,true),v1=r.view.getFloat32(p+4,true),v2=r.view.getFloat32(p+8,true),v3=r.view.getFloat32(p+12,true),v4=r.view.getFloat32(p+16,true),v5=r.view.getFloat32(p+20,true);
  
  if(!s.pass)r.fail('pass ordering');
  
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setViewport(v0,v1,v2,v3,v4,v5));else s.pass.setViewport(v0,v1,v2,v3,v4,v5);}
}
function SetScissor(r,s){
  const p=r.take(16);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getUint32(p+8,true),v3=r.view.getUint32(p+12,true);
  
  if(!s.pass)r.fail('pass ordering');
  
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setScissorRect(v0,v1,v2,v3));else s.pass.setScissorRect(v0,v1,v2,v3);}
}
function Draw(r,s){
  const p=r.take(16);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getUint32(p+8,true),v3=r.view.getUint32(p+12,true);
  
  if(!s.pass)r.fail('pass ordering');
  
  if(s.reads&&!s.constant)r.fail('blend constant unset');
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.draw(v1-v0,v3-v2,v0,v2));else s.pass.draw(v1-v0,v3-v2,v0,v2);}
}
function DrawIndexed(r,s){
  const p=r.take(20);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.view.getInt32(p+8,true),v3=r.view.getUint32(p+12,true),v4=r.view.getUint32(p+16,true);
  
  if(!s.pass)r.fail('pass ordering');
  
  if(s.reads&&!s.constant)r.fail('blend constant unset');
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.drawIndexed(v1-v0,v4-v3,v0,v2,v3));else s.pass.drawIndexed(v1-v0,v4-v3,v0,v2,v3);}
}
function DrawIndirect(r,s){
  const p=r.take(16);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.safe(r.view.getUint32(p+8,true)+r.view.getUint32(p+12,true)*4294967296);
  
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('Buffer',v0,v1);
  if(s.reads&&!s.constant)r.fail('blend constant unset');
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.drawIndirect(h0.value,v2));else s.pass.drawIndirect(h0.value,v2);}
}
function DrawIndexedIndirect(r,s){
  const p=r.take(16);
  const v0=r.view.getUint32(p+0,true),v1=r.view.getUint32(p+4,true),v2=r.safe(r.view.getUint32(p+8,true)+r.view.getUint32(p+12,true)*4294967296);
  
  if(!s.pass)r.fail('pass ordering');
  const h0=s.ref('Buffer',v0,v1);
  if(s.reads&&!s.constant)r.fail('blend constant unset');
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.drawIndexedIndirect(h0.value,v2));else s.pass.drawIndexedIndirect(h0.value,v2);}
}
function EndRenderPass(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:23,name:'EndRenderPass'};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function ReadTexture(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:24,name:'ReadTexture',texture:read0(r),into:r.u64()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function Present(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:25,name:'Present',target:read57(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateMipTexture(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:26,name:'CreateMipTexture',handle:read0(r),desc:read2(r),levels:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function WriteTextureMip(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:27,name:'WriteTextureMip',texture:read0(r),region:read46(r),bytes:read11(r),bytes_per_row:r.u32(),layer:r.u32(),mip:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function SetBlendConstant(r,s){
  const p=r.take(16);
  const v0=r.view.getFloat32(p+0,true),v1=r.view.getFloat32(p+4,true),v2=r.view.getFloat32(p+8,true),v3=r.view.getFloat32(p+12,true);
  
  if(!s.pass)r.fail('pass ordering');
  
  if(![v0,v1,v2,v3].every(c=>c>=0&&c<=1))r.fail('invalid blend constant');s.constant=1;
  if(s.run){if(s.defer)s.defer.push(()=>s.pass.setBlendConstant([v0,v1,v2,v3]));else s.pass.setBlendConstant([v0,v1,v2,v3]);}
}
function CopyTexture(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:30,name:'CopyTexture',source:read0(r),region:read46(r),target:read0(r),x:r.u32(),y:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateComputePipeline(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:31,name:'CreateComputePipeline',handle:read0(r),desc:read60(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function BeginComputePass(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:32,name:'BeginComputePass',desc:read61(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function SetComputePipeline(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:33,name:'SetComputePipeline',handle:read0(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function SetComputeBindGroup(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:34,name:'SetComputeBindGroup',index:r.u32(),handle:read0(r)};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function DispatchWorkgroups(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:35,name:'DispatchWorkgroups',x:r.u32(),y:r.u32(),z:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function DispatchWorkgroupsIndirect(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:36,name:'DispatchWorkgroupsIndirect',buffer:read0(r),offset:r.u64()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function EndComputePass(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:37,name:'EndComputePass'};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function ReadBuffer(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:38,name:'ReadBuffer',buffer:read0(r),offset:r.u64(),size:r.u64(),into:r.u64()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateTextureViewMip(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:39,name:'CreateTextureViewMip',handle:read0(r),texture:read0(r),base_mip:r.u32(),mip_count:r.u32()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
function CreateAnisotropicSampler(r,s){
  if(s.run&&!s.direct)return s.command(s.frame.commands[s.index]);
  const c={tag:40,name:'CreateAnisotropicSampler',handle:read0(r),desc:read6(r),anisotropy:r.u8()};
  s.frame.commands[s.index]=c;if(s.direct)s.command(c);else s.check(c);
}
const commandReaders=[];
commandReaders[0]=CreateBuffer;
commandReaders[1]=CreateTexture;
commandReaders[2]=CreateTextureView;
commandReaders[3]=CreateSampler;
commandReaders[4]=CreateShaderModule;
commandReaders[5]=CreateBindGroupLayout;
commandReaders[6]=CreateBindGroup;
commandReaders[7]=CreatePipelineLayout;
commandReaders[8]=CreateRenderPipeline;
commandReaders[9]=Destroy;
commandReaders[10]=WriteBuffer;
commandReaders[11]=WriteTexture;
commandReaders[12]=BeginRenderPass;
commandReaders[13]=SetPipeline;
commandReaders[14]=SetBindGroup;
commandReaders[15]=SetVertexBuffer;
commandReaders[16]=SetIndexBuffer;
commandReaders[17]=SetViewport;
commandReaders[18]=SetScissor;
commandReaders[19]=Draw;
commandReaders[20]=DrawIndexed;
commandReaders[21]=DrawIndirect;
commandReaders[22]=DrawIndexedIndirect;
commandReaders[23]=EndRenderPass;
commandReaders[24]=ReadTexture;
commandReaders[25]=Present;
if(mipCommands)commandReaders[26]=CreateMipTexture;
if(mipCommands)commandReaders[27]=WriteTextureMip;
commandReaders[29]=SetBlendConstant;
commandReaders[30]=CopyTexture;
commandReaders[31]=CreateComputePipeline;
commandReaders[32]=BeginComputePass;
commandReaders[33]=SetComputePipeline;
commandReaders[34]=SetComputeBindGroup;
commandReaders[35]=DispatchWorkgroups;
commandReaders[36]=DispatchWorkgroupsIndirect;
commandReaders[37]=EndComputePass;
commandReaders[38]=ReadBuffer;
commandReaders[39]=CreateTextureViewMip;
commandReaders[40]=CreateAnisotropicSampler;
Object.freeze(commandReaders);
export function readCommand(tag,r,s){const read=commandReaders[tag];if(!read)r.fail('unknown wire tag');return read(r,s); }
export const frameMagic="EGPU",frameVersion=5;
