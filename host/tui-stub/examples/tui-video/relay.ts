// Zero-dependency Bun HTTP + WebSocket camera relay for Exact 3 `tui-video` (`LLP 1211.002`).
//
// Usage:
//   bun relay.ts [--port 8745] [--host 127.0.0.1]
//
// Routes:
//   GET  /s/:room      Mobile Safari camera capture page (HTTPS required for iOS getUserMedia)
//   WS   /ws/pub/:room Phone publisher sends binary `[u16 LE w, u16 LE h, ...rgb24]` frames
//   WS   /ws/sub/:room Terminal viewer (`tui-video`) receives binary frames + publisher status
//   GET  /health       JSON health & room counts

import type { ServerWebSocket } from "bun";

interface SocketData {
  role: "pub" | "sub";
  room: string;
}

interface RoomState {
  pub: ServerWebSocket<SocketData> | null;
  subs: Set<ServerWebSocket<SocketData>>;
  frames: number;
}

const rooms = new Map<string, RoomState>();

function getRoom(id: string): RoomState {
  let r = rooms.get(id);
  if (!r) {
    r = { pub: null, subs: new Set(), frames: 0 };
    rooms.set(id, r);
  }
  return r;
}

function cleanupRoom(id: string) {
  const r = rooms.get(id);
  if (r && !r.pub && r.subs.size === 0) {
    rooms.delete(id);
  }
}

function parseArgs() {
  let port = Number(process.env.PORT || 8745);
  let hostname = process.env.HOST || "127.0.0.1";
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--port" && argv[i + 1]) port = Number(argv[++i]);
    else if (argv[i] === "--host" && argv[i + 1]) hostname = argv[++i];
  }
  return { port, hostname };
}

function cameraPageHtml(room: string): string {
  const safeRoom = room.replace(/[^a-zA-Z0-9_-]/g, "");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover" />
<title>Exact3 Terminal Camera</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body {
    margin: 0; background: #0d1117; color: #e6edf3;
    font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif;
    display: flex; flex-direction: column; min-height: 100dvh; padding: 14px;
    gap: 12px;
  }
  header { display: flex; justify-content: space-between; align-items: center; }
  h1 { font-size: 16px; margin: 0; letter-spacing: 0.02em; color: #7ee787; }
  .pill {
    font-size: 12px; padding: 4px 10px; border-radius: 999px;
    background: #21262d; color: #8b949e; font-weight: 600;
  }
  .pill.live { background: #1f4d2e; color: #7ee787; }
  .pill.warn { background: #4d2e14; color: #f0883e; }
  .stage {
    position: relative; flex: 1; min-height: 260px; background: #05070b;
    border-radius: 14px; overflow: hidden; border: 1px solid #30363d;
    display: flex; align-items: center; justify-content: center;
  }
  video { width: 100%; height: 100%; object-fit: contain; }
  .overlay {
    position: absolute; bottom: 10px; left: 10px; right: 10px;
    display: flex; justify-content: space-between; font-size: 12px;
    background: rgba(13, 17, 23, 0.72); padding: 6px 10px; border-radius: 8px;
    font-variant-numeric: tabular-nums;
  }
  .controls { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  button, select {
    appearance: none; border: 1px solid #30363d; border-radius: 12px;
    padding: 14px 12px; font-size: 15px; font-weight: 600;
    background: #161b22; color: #e6edf3; text-align: center;
  }
  button.primary {
    grid-column: 1 / -1; background: #238636; border-color: #2ea043; color: #fff;
  }
  button.primary.stop { background: #b62324; border-color: #f85149; }
  .err {
    color: #ff7b72; font-size: 13px; background: #2d1418; padding: 10px 12px;
    border-radius: 10px; border: 1px solid #6e2329; display: none;
  }
</style>
</head>
<body>
  <header>
    <h1>EXACT3 CAM · ${safeRoom}</h1>
    <span id="pill" class="pill">Connecting…</span>
  </header>

  <div id="err" class="err"></div>

  <div class="stage">
    <video id="video" playsinline muted autoplay></video>
    <div class="overlay">
      <span id="stats">0 fps · 0 KB/s</span>
      <span id="res">—</span>
    </div>
  </div>

  <div class="controls">
    <button id="toggle" class="primary">Start Camera</button>
    <button id="flip">Flip Camera</button>
    <select id="quality" aria-label="Resolution">
      <option value="120">Fast (120px)</option>
      <option value="160" selected>Crisp (160px)</option>
      <option value="200">HD Sextant (200px)</option>
    </select>
  </div>

<script>
(() => {
  const room = ${JSON.stringify(safeRoom)};
  const video = document.getElementById("video");
  const pill = document.getElementById("pill");
  const errEl = document.getElementById("err");
  const statsEl = document.getElementById("stats");
  const resEl = document.getElementById("res");
  const toggleBtn = document.getElementById("toggle");
  const flipBtn = document.getElementById("flip");
  const qualitySel = document.getElementById("quality");

  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d", { willReadFrequently: true });

  let ws = null;
  let stream = null;
  let running = false;
  let facingMode = "environment";
  let viewers = 0;
  let timer = null;
  let frameCount = 0;
  let bytesSent = 0;
  let lastStatTs = performance.now();
  let packet = new Uint8Array(0);

  function showErr(msg) {
    errEl.textContent = msg;
    errEl.style.display = msg ? "block" : "none";
  }

  function updatePill() {
    if (!ws || ws.readyState !== 1) {
      pill.textContent = "Reconnecting…";
      pill.className = "pill warn";
    } else if (running && viewers > 0) {
      pill.textContent = "LIVE → Terminal";
      pill.className = "pill live";
    } else if (running) {
      pill.textContent = "Camera on (waiting for terminal)";
      pill.className = "pill warn";
    } else if (viewers > 0) {
      pill.textContent = "Terminal ready";
      pill.className = "pill live";
    } else {
      pill.textContent = "Connected";
      pill.className = "pill";
    }
  }

  function connectWs() {
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    ws = new WebSocket(proto + "//" + location.host + "/ws/pub/" + encodeURIComponent(room));
    ws.binaryType = "arraybuffer";
    ws.onopen = () => updatePill();
    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.type === "viewers") {
          viewers = msg.count || 0;
          updatePill();
        }
      } catch {}
    };
    ws.onclose = () => {
      updatePill();
      setTimeout(connectWs, 1000);
    };
  }

  function sendFrame() {
    if (!running || !video.videoWidth || !video.videoHeight) return;
    if (!ws || ws.readyState !== 1 || ws.bufferedAmount > 140000) return;

    const maxLong = Number(qualitySel.value) || 160;
    const vw = video.videoWidth;
    const vh = video.videoHeight;
    let w, h;
    if (vw >= vh) {
      w = maxLong;
      h = Math.max(16, Math.round((vh / vw) * maxLong));
    } else {
      h = maxLong;
      w = Math.max(16, Math.round((vw / vh) * maxLong));
    }
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      resEl.textContent = w + "×" + h + " rgb24";
    }

    if (facingMode === "user") {
      ctx.save();
      ctx.scale(-1, 1);
      ctx.drawImage(video, -w, 0, w, h);
      ctx.restore();
    } else {
      ctx.drawImage(video, 0, 0, w, h);
    }

    const rgba = ctx.getImageData(0, 0, w, h).data;
    const needed = 4 + w * h * 3;
    if (packet.length !== needed) packet = new Uint8Array(needed);
    packet[0] = w & 0xff;
    packet[1] = (w >> 8) & 0xff;
    packet[2] = h & 0xff;
    packet[3] = (h >> 8) & 0xff;
    let out = 4;
    for (let i = 0; i < rgba.length; i += 4) {
      packet[out++] = rgba[i];
      packet[out++] = rgba[i + 1];
      packet[out++] = rgba[i + 2];
    }
    ws.send(packet);
    frameCount++;
    bytesSent += needed;

    const now = performance.now();
    if (now - lastStatTs >= 1000) {
      const dt = (now - lastStatTs) / 1000;
      const fps = Math.round(frameCount / dt);
      const kbps = Math.round(bytesSent / 1024 / dt);
      statsEl.textContent = fps + " fps · " + kbps + " KB/s";
      frameCount = 0;
      bytesSent = 0;
      lastStatTs = now;
    }
  }

  async function startCamera() {
    showErr("");
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      showErr("Camera API unavailable — open this page over HTTPS (iOS Safari requires a secure context).");
      return;
    }
    stopCamera();
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        video: { facingMode, width: { ideal: 640 }, height: { ideal: 360 } },
        audio: false,
      });
      video.srcObject = stream;
      await video.play();
      running = true;
      toggleBtn.textContent = "Stop Camera";
      toggleBtn.classList.add("stop");
      timer = setInterval(sendFrame, 40); // ~25 fps
      updatePill();
    } catch (e) {
      showErr("Camera error: " + (e && e.message ? e.message : String(e)));
    }
  }

  function stopCamera() {
    if (timer) { clearInterval(timer); timer = null; }
    if (stream) {
      for (const t of stream.getTracks()) t.stop();
      stream = null;
    }
    video.srcObject = null;
    running = false;
    toggleBtn.textContent = "Start Camera";
    toggleBtn.classList.remove("stop");
    updatePill();
  }

  toggleBtn.addEventListener("click", () => (running ? stopCamera() : startCamera()));
  flipBtn.addEventListener("click", () => {
    facingMode = facingMode === "environment" ? "user" : "environment";
    if (running) startCamera();
  });

  connectWs();
})();
</script>
</body>
</html>`;
}

const { port, hostname } = parseArgs();

const server = Bun.serve<SocketData>({
  port,
  hostname,
  fetch(req, srv) {
    const url = new URL(req.url);
    const path = url.pathname;

    if (path === "/health") {
      return Response.json({
        ok: true,
        rooms: Array.from(rooms.entries()).map(([id, r]) => ({
          id,
          publisher: r.pub !== null,
          viewers: r.subs.size,
          frames: r.frames,
        })),
      });
    }

    const pageMatch = path.match(/^\/s\/([a-zA-Z0-9_-]{1,32})$/);
    if (pageMatch) {
      return new Response(cameraPageHtml(pageMatch[1]), {
        headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
      });
    }

    const wsMatch = path.match(/^\/ws\/(pub|sub)\/([a-zA-Z0-9_-]{1,32})$/);
    if (wsMatch) {
      const role = wsMatch[1] as "pub" | "sub";
      const room = wsMatch[2];
      if (srv.upgrade(req, { data: { role, room } })) {
        return undefined;
      }
      return new Response("WebSocket upgrade failed", { status: 400 });
    }

    return new Response("Exact3 TUI Video Relay — open /s/<room>", { status: 404 });
  },
  websocket: {
    maxPayloadLength: 1024 * 1024,
    open(ws) {
      const { role, room } = ws.data;
      const st = getRoom(room);
      if (role === "pub") {
        if (st.pub && st.pub !== ws) {
          try { st.pub.close(); } catch {}
        }
        st.pub = ws;
        ws.send(JSON.stringify({ type: "viewers", count: st.subs.size }));
        const msg = JSON.stringify({ type: "publisher", connected: true });
        for (const sub of st.subs) sub.send(msg);
      } else {
        st.subs.add(ws);
        ws.send(JSON.stringify({ type: "publisher", connected: st.pub !== null }));
        if (st.pub) {
          st.pub.send(JSON.stringify({ type: "viewers", count: st.subs.size }));
        }
      }
    },
    message(ws, message) {
      const { role, room } = ws.data;
      if (role !== "pub" || typeof message === "string") return;
      const st = rooms.get(room);
      if (!st || st.subs.size === 0) return;
      st.frames++;
      for (const sub of st.subs) {
        if (sub.getBufferedAmount() < 262144) {
          sub.sendBinary(message);
        }
      }
    },
    close(ws) {
      const { role, room } = ws.data;
      const st = rooms.get(room);
      if (!st) return;
      if (role === "pub" && st.pub === ws) {
        st.pub = null;
        const msg = JSON.stringify({ type: "publisher", connected: false });
        for (const sub of st.subs) sub.send(msg);
      } else if (role === "sub") {
        st.subs.delete(ws);
        if (st.pub) {
          st.pub.send(JSON.stringify({ type: "viewers", count: st.subs.size }));
        }
      }
      cleanupRoom(room);
    },
  },
});

console.log(`exact3-video-relay listening on http://${server.hostname}:${server.port}`);
