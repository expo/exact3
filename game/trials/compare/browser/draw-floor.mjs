// Capture one warmed submission. Restore the browser methods before timing the bare calls.
export function captureDraw(draw) {
  const calls = [], restore = [];
  const types = [GPUDevice, GPUQueue, GPUCommandEncoder, GPURenderPassEncoder, GPUCanvasContext, GPUTexture];
  try {
    for (const type of types) {
      const proto = type.prototype;
      for (const key of Object.getOwnPropertyNames(proto)) {
        const method = Object.getOwnPropertyDescriptor(proto, key)?.value;
        if (typeof method !== 'function' || key === 'constructor') continue;
        proto[key] = function (...args) {
          calls.push({ key, receiver: this, args });
          return method.apply(this, args);
        };
        restore.push(() => { proto[key] = method; });
      }
    }
    draw();
  } finally { for (const undo of restore) undo(); }
  const end = calls.findIndex(c => c.key === 'end');
  const bindings = calls.slice(5, end);
  const expected = ['pushErrorScope', 'writeBuffer', 'writeBuffer', 'createCommandEncoder', 'beginRenderPass',
    ...bindings.map(c => c.key), 'end', 'getCurrentTexture', 'copyTextureToTexture', 'finish', 'submit', 'popErrorScope'];
  if (calls.map(c => c.key).join() !== expected.join() || !bindings.some(c => c.key === 'draw' || c.key === 'drawIndexed')) {
    throw Error(`camera device calls differ: ${calls.map(c => c.key)}`);
  }
  const [, pose, camera, , pass] = calls;
  const [, surface, copy] = calls.slice(end);
  const upload = ({ args: [buffer, offset, bytes] }) => [buffer, offset, bytes.slice()];
  const a = upload(pose), b = upload(camera);
  if (a[2].length !== 40 || b[2].length !== 336) throw Error('camera device bytes differ');
  const [source, destination, size] = copy.args, target = { ...destination }, submit = [null];
  const [descriptor] = pass.args;
  const raw = calls[0].receiver, queue = raw.queue, context = surface.receiver;
  return {
    raw, source, size,
    draw(skipDraws) {
      raw.pushErrorScope('validation');
      queue.writeBuffer(a[0], a[1], a[2]);
      queue.writeBuffer(b[0], b[1], b[2]);
      const encoder = raw.createCommandEncoder();
      const pass = encoder.beginRenderPass(descriptor);
      for (const { key, args } of bindings) {
        if (!skipDraws || (key !== 'draw' && key !== 'drawIndexed')) pass[key](...args);
      }
      pass.end();
      target.texture = context.getCurrentTexture();
      encoder.copyTextureToTexture(source, target, size);
      submit[0] = encoder.finish(); queue.submit(submit);
      return raw.popErrorScope();
    },
  };
}

async function picture({ raw, source, size }) {
  const pitch = Math.ceil(size.width * 4 / 256) * 256;
  const buffer = raw.createBuffer({ size: pitch * size.height, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  try {
    const encoder = raw.createCommandEncoder();
    encoder.copyTextureToBuffer(source, { buffer, bytesPerRow: pitch }, size);
    raw.queue.submit([encoder.finish()]); await buffer.mapAsync(GPUMapMode.READ);
    return new Uint8Array(await crypto.subtle.digest('SHA-256', buffer.getMappedRange()));
  } finally { buffer.destroy(); }
}

/** Only the captured WebGPU calls are timed. The ordinary frame supplies the picture oracle. */
export async function measureDraw(captured, warm, frames, skipDraws) {
  const expected = await picture(captured), rows = [];
  for (let i = 0; i < warm + frames; i++) {
    await new Promise(resolve => requestAnimationFrame(resolve));
    const at = performance.now(), reply = captured.draw(skipDraws);
    const us = (performance.now() - at) * 1000;
    const error = await reply;
    if (error) throw Error(error.message);
    if (i >= warm) rows.push(us);
  }
  const actual = await picture(captured);
  if (!expected.every((b, i) => b === actual[i])) throw Error('bare draw picture differs');
  return rows;
}
