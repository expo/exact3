function drawingExports(instance) {
    const wasm = instance.exports;
    const base = wasm.__heap_base?.value;
    let reserved = 120, draw = wasm.draw_run;
    /*pixels{*/if (wasm.draw_rgba) {
        reserved = 4;
        draw = wasm.draw_rgba;
    }
    /*}else{*//*}pixels*/if (typeof draw !== 'function') throw Error('drawer needs a drawing function');
    if (!Number.isInteger(base) || base % 8 || base < 8 || base+reserved > wasm.memory?.buffer.byteLength)
        throw Error('drawer needs aligned memory and __heap_base');
    return wasm;
}

function runDrawing(wasm, input) {
    /*pixels{*/if (wasm.draw_rgba) {
        const header = new DataView(input), scale = header.getFloat64(16,true);
        const width = Math.round(header.getFloat64(0,true)*scale);
        const height = Math.round(header.getFloat64(8,true)*scale);
        const bytes = width*height*4;
        if (!(width>0 && height>0 && width<=8192 && height<=8192 && bytes<=67108864))
            throw Error('invalid pixel dimensions');
        const base = wasm.__heap_base.value, out = base+input.byteLength;
        const memory = wasm.memory.buffer;
        if (input.byteLength > 1 << 20 || bytes > memory.byteLength-out)
            throw Error('pixel frame exceeds module memory');
        new Uint8Array(memory,base,input.byteLength).set(new Uint8Array(input));
        new Uint8Array(memory,out,bytes).fill(0);
        if (wasm.draw_rgba(base,input.byteLength,out,bytes) !== bytes)
            throw Error('incomplete RGBA frame');
        return memory.slice(out,out+bytes);
    }
    /*}else{*//*}pixels*/const base = wasm.__heap_base.value, start = base+120;
    const memory = wasm.memory.buffer;
    if (input.byteLength > 1 << 20 || input.byteLength > memory.byteLength-start)
        throw Error('drawer input exceeds module memory');
    new Uint8Array(memory,base,120).fill(0);
    new Uint8Array(memory,start,input.byteLength).set(new Uint8Array(input));
    const count = wasm.draw_run(start,input.byteLength,base);
    if (count < 0 || count > 3) throw Error('drawer issued more than three rectangles');
    return wasm.memory.buffer.slice(base,base+40*count);
}
