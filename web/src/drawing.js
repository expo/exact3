export default function installDrawing(r,load,pending) {
    const drawNodes = new WeakMap(), drawBoxes = new Map(), drawModules = [];
    let drawGeneration = 0, drawResolution, drawStopped = false;
    const drawSame = (a,b) => Object.is(a,b) || Array.isArray(a) && Array.isArray(b)
        && a.length === b.length && a.every((v,i) => drawSame(v,b[i]));

    function readDrawing(buffer,scale) {
        if (buffer.byteLength % 40 || buffer.byteLength > 120) throw Error('invalid rectangle reply');
        const view = new DataView(buffer), commands = [];
        for (let at = 0; at < buffer.byteLength; at += 40) {
            const fill = view.getUint32(at+36,true);
            const args = Array.from({length:4},(_,i) => view.getFloat64(at+8*i,true));
            if (fill > 1 || !args.every(Number.isFinite)) throw Error('invalid rectangle command');
            commands.push([fill,view.getUint32(at+32,true),args]);
        }
        return ctx => {
            ctx.setTransform(scale,0,0,scale,0,0);
            for (const [fill,rgba,args] of commands) {
                if (fill) {
                    ctx.fillStyle = '#' + rgba.toString(16).padStart(8,'0');
                    ctx.fillRect(...args);
                } else ctx.clearRect(...args);
            }
        };
    }

    /*pixels{*/function readPixels(buffer,scale,width,height) {
        if (buffer.byteLength !== width*height*4) throw Error('invalid RGBA reply');
        const image = new ImageData(new Uint8ClampedArray(buffer),width,height);
        return ctx => ctx.putImageData(image,0,0);
    }
    /*}else{*//*}pixels*/
    function drawAttached(record) {
        return !drawStopped && r.contains(record.canvas);
    }

    function drawDeliver(state,generation,version,reply) {
        const record = state.current;
        if (record?.generation!==generation || record.sent!==version) return;
        const args = state.sentArgs;
        clearTimeout(state.deadline);
        state.current = null;
        state.sentArgs = undefined;
        if (typeof reply==='string') {
            /*pixels{*/if (state.pixels && record.version !== version) {
                sendDrawing(state);
                return;
            }
            /*}else{*//*}pixels*/if (drawAttached(record)) drawRefuseValues(record,reply,args);
        } else if (!record.failed && drawAttached(record)&&record.version===version) {
            try {
                const {canvas,box,scale} = record;
                const width = Math.round(box.width*scale), height = Math.round(box.height*scale);
                const paint = state.read(reply,scale,width,height);
                const ctx = canvas.getContext('2d');
                if (!ctx) throw Error('Canvas 2D is unavailable');
                if (canvas.width !== width) canvas.width = width;
                if (canvas.height !== height) canvas.height = height;
                paint(ctx);
            } catch (error) { drawFailRecord(record,error.message); }
        }
        sendDrawing(state);
    }

    function drawFailRecord(record,message) {
        if (record.failed) return;
        record.failed = true;
        drawReport(record,message);
    }

    function drawRefuseValues(record,message,args=record.args) {
        record.refused = drawSame(record.args,args);
        drawReport(record,message + '; change the drawing arguments to retry');
    }

    function drawReport(record,message) {
        console.error('Canvas 2D ' + record.state.name + ': ' + message);
    }

    function drawModule(index) {
        const [name,pack,pixels] = drawLayouts[index];
        const read = /*pixels{*/pixels ? readPixels : /*}else{*//*}pixels*/readDrawing;
        return drawModules[index] ??= {index,name,pack,read,pixels,records:new Set(),pending:new Set()};
    }

    function openDrawModule(state) {
        let transport;
        const current = () => state.transport===transport && !drawStopped;
        const fail = message => {
            if (!current()) return;
            state.failed = true;
            closeDrawModule(state);
            state.pending.clear();
            console.error('Canvas 2D ' + state.name + ': ' + message + '; reload to retry');
        };
        try {
            const module = load(state.index).then(result => {
                if (typeof result === 'number') throw Error('drawer fetch returned HTTP ' + result);
                if (typeof result === 'string') throw Error(result);
                return result;
            });
            transport = openDrawing(module,() => {
                if (!current()) return;
                state.ready = true;
                sendDrawing(state);
            },(...reply) => { if (current()) drawDeliver(state,...reply); },fail);
            state.transport = transport;
        } catch (error) { fail(error.message); }
    }

    function closeDrawModule(state) {
        clearTimeout(state.deadline);
        state.transport?.close();
        state.transport = undefined;
        state.ready = false;
        state.current = null;
        state.sentArgs = undefined;
    }

    function restartDrawing(state,excluded) {
        closeDrawModule(state);
        for (const record of state.records) {
            if (record===excluded) continue;
            record.sent = undefined;
            requestDrawing(record);
        }
    }

    function drawTimedOut(state,record,message) {
        drawFailRecord(record,message);
        restartDrawing(state,record);
    }

    const canDraw = record => !record.failed && !record.refused && record.box?.width>0 &&
        record.box.height>0 && record.sent!==record.version;

    function requestDrawing(record) {
        const {state} = record;
        if (state.failed || !canDraw(record)) return;
        state.pending.add(record);
        if (!state.transport) openDrawModule(state);
        sendDrawing(state);
    }

    function sendDrawing(state) {
        if (!state.ready || state.current) return;
        for (const record of state.pending) {
            state.pending.delete(record);
            if (!canDraw(record) || !drawAttached(record)) continue;
            try {
                const {args,box,scale,generation,version} = record;
                const input = state.pack(args,box,scale);
                state.current = record;
                record.sent = version;
                state.sentArgs = args;
                state.deadline = setTimeout(() => drawTimedOut(state,record,'draw exceeded 2000 ms'),2000);
                state.transport.submit(generation,version,input);
                return;
            } catch (error) {
                clearTimeout(state.deadline);
                state.current = null;
                state.sentArgs = undefined;
                if (error instanceof DrawingValueError) drawRefuseValues(record,error.message);
                else drawFailRecord(record,error.message);
            }
        }
    }

    function drawSize(record,box,scale) {
        if (record.box && ['x','y','width','height'].every(k => record.box[k] === box[k]) &&
            record.scale === scale) return;
        const width = Math.round(box.width*scale), height = Math.round(box.height*scale);
        if (width > 8192 || height > 8192 || width*height > 16777216) {
            drawFailRecord(record,'backing store exceeds the canvas ceiling');
            return;
        }
        /*pixels{*/if (record.state.pixels) record.refused = false;
        /*}else{*//*}pixels*/record.box = box;
        record.scale = scale;
        const style = record.canvas.style;
        style.left = box.x+'px'; style.top = box.y+'px';
        style.width = box.width+'px'; style.height = box.height+'px';
        record.version++;
        requestDrawing(record);
    }

    const drawObserver = new ResizeObserver(entries => {
        for (const {target,contentRect} of entries) {
            const record = drawBoxes.get(target);
            if (record && drawAttached(record)) drawSize(record,contentRect,devicePixelRatio);
        }
    });
    function watchDrawResolution() {
        drawResolution = matchMedia('(resolution: '+devicePixelRatio+'dppx)');
        drawResolution.addEventListener('change',drawResolutionChanged,{once:true});
    }
    function drawResolutionChanged() {
        for (const record of drawBoxes.values()) {
            if (record.box && drawAttached(record)) drawSize(record,record.box,devicePixelRatio);
        }
        watchDrawResolution();
    }
    function unwatchDrawResolution() {
        drawResolution?.removeEventListener('change',drawResolutionChanged);
        drawResolution = undefined;
    }

    function commitDrawing(parent,canvas,[index,args]) {
        let record = drawBoxes.get(parent);
        if (!record || record.canvas !== canvas) {
            if (record) retireDrawing(record.canvas);
            canvas.style.cssText = drawingStyle;
            canvas.setAttribute('aria-hidden','true');
            canvas.hidden = false;
            const state = drawModule(index);
            record = {canvas,parent,state,generation:++drawGeneration,version:0};
            state.records.add(record);
            drawNodes.set(canvas,record);
            drawBoxes.set(parent,record);
            drawObserver.observe(parent);
            if (!drawResolution) watchDrawResolution();
        }
        if (drawSame(record.args,args)) return;
        record.args = args;
        record.refused = false;
        record.version++;
        requestDrawing(record);
    }

    function retireDrawing(canvas) {
        const record = drawNodes.get(canvas);
        if (!record) return;
        const {state,parent} = record;
        drawObserver.unobserve(parent);
        drawBoxes.delete(parent);
        drawNodes.delete(canvas);
        state.records.delete(record);
        state.pending.delete(record);
        if (!state.records.size) closeDrawModule(state);
        else if (state.current===record) restartDrawing(state,record);
        if (!drawBoxes.size) unwatchDrawResolution();
    }

    const removed = new MutationObserver(changes => {
        for (const {removedNodes} of changes) for (const node of removedNodes) {
            if (node.nodeType!==1 || r.contains(node)) continue;
            retireDrawing(node);
            for (const canvas of node.querySelectorAll('canvas')) retireDrawing(canvas);
        }
    });
    removed.observe(r,{childList:true,subtree:true});

    addEventListener('pagehide',event => {
        if (event.persisted) return;
        drawStopped = true;
        removed.disconnect();
        drawObserver.disconnect();
        unwatchDrawResolution();
        for (const state of drawModules) if (state) closeDrawModule(state);
        drawModules.length = 0;
        drawBoxes.clear();
    });
    addEventListener('pageshow',event => {
        if (!event.persisted) return;
        for (const state of drawModules) {
            if (state?.current) drawTimedOut(state,state.current,'draw expired on return from the page cache');
        }
    });
    function commitDrawings(rows) {
        for (const [canvas,args] of rows) {
            if (r.contains(canvas)) commitDrawing(canvas.parentElement,canvas,args);
        }
    }
    commitDrawings(pending);
    return rows => commitDrawings(new Map(rows));
}
