// Exact 3 TUI Video Player (`LLP 1211.002`)
// Streams live phone camera video via QR-paired WebSocket relay (`relay.ts`),
// local/URL video via `ffmpeg`, or a built-in real-time procedural RGB24 video generator.

import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { cameraPageHtml } from "./camera_page";
import { encodeQr, renderQrCells } from "./qr";

type ModeId =
  | "sextant"
  | "halfblock"
  | "quadrant"
  | "braille"
  | "ascii"
  | "shape"
  | "mosaic"
  | "ts-cells";
type FitId = "contain" | "cover" | "stretch";

const MODE_META: Record<ModeId, { key: string; label: string }> = {
  sextant: { key: "1", label: "Sextant 2x3" },
  halfblock: { key: "2", label: "HalfBlock 1x2" },
  quadrant: { key: "3", label: "Quadrant 2x2" },
  braille: { key: "4", label: "Braille 2x4" },
  ascii: { key: "5", label: "ASCII Bayer" },
  shape: { key: "6", label: "ANSI ShapeMatch" },
  mosaic: { key: "7", label: "Edge Mosaic Art" },
  "ts-cells": { key: "8", label: "TS CellFrame" },
};

const FITS: FitId[] = ["contain", "cover", "stretch"];
const SRC_W = 160;
const SRC_H = 90;
const FRAME_BYTES = SRC_W * SRC_H * 3;

function randomSessionToken(): string {
  // 48-bit cryptographically random session token (12 lowercase hex chars).
  return randomBytes(6).toString("hex");
}

function parseCliOpts() {
  const args = process.argv.slice(2);
  let servePort: number | null = null;
  let serveHost = "127.0.0.1";
  let publicUrl = (process.env.EXACT_VIDEO_PUBLIC_URL || "").replace(/\/+$/, "");
  let relayBase = (process.env.EXACT_VIDEO_RELAY || "").replace(/\/+$/, "");
  let wsOverride = "";
  let room = "";
  let mediaSrc = "";
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === "--serve") {
      if (args[i + 1] && !args[i + 1].startsWith("-")) {
        servePort = Number(args[++i]);
      } else {
        servePort = 8745;
      }
    } else if (a === "--port" && args[i + 1]) {
      servePort = Number(args[++i]);
    } else if (a === "--host" && args[i + 1]) {
      serveHost = args[++i];
    } else if (a === "--public-url" && args[i + 1]) {
      publicUrl = args[++i].replace(/\/+$/, "");
      if (servePort === null) servePort = 8745;
    } else if (a === "--relay" && args[i + 1]) {
      relayBase = args[++i].replace(/\/+$/, "");
    } else if (a === "--ws" && args[i + 1]) {
      wsOverride = args[++i];
    } else if (a === "--room" && args[i + 1]) {
      room = args[++i];
    } else if (!a.startsWith("-") && !mediaSrc) {
      mediaSrc = a;
    }
  }
  if (!room) room = randomSessionToken();
  return { servePort, serveHost, publicUrl, relayBase, wsOverride, room, mediaSrc };
}

const cli = parseCliOpts();

let mode: ModeId = "sextant";
let fitIdx = 0;
let paused = false;
let showPanel = true;
let sourceLabel = "Procedural Plasma (160x90)";
let phoneStatus =
  cli.servePort !== null
    ? "In-process server starting..."
    : cli.relayBase
      ? "Scan QR with phone camera"
      : "Pass --serve 8745 --public-url https://...";
let notice = "";

let paneCols = 80;
let paneRows = 24;
let paneVisible = true;
let mountGen = 0;
let caps = tui.capabilities();

let fps = 0;
let flushMs = 0;
let dropped = 0;
let framesThisSec = 0;
let lastFpsTs = Date.now();
let inFlight = false;
let phoneStreaming = false;
let ffmpegStreaming = false;
let activeServer: TuiServer | null = null;
let activePublisher: TuiServerWebSocket | null = null;

let pairUrl = cli.publicUrl
  ? `${cli.publicUrl}/s/${cli.room}`
  : cli.relayBase
    ? `${cli.relayBase}/s/${cli.room}`
    : `http://127.0.0.1:${cli.servePort ?? 8745}/s/${cli.room}`;

const videoSurface = tui.surface("video");
const qrSurface = tui.surface("qr");

// Reusable buffers (zero per-frame GC churn).
const rgbBuf = new Uint8Array(FRAME_BYTES);
let lastFrameW = SRC_W;
let lastFrameH = SRC_H;
let lastFrameData: Uint8Array = rgbBuf;
let tsCellBuf = new Uint8Array(0);
let tsCellDv = new DataView(tsCellBuf.buffer);
let tick = 0;

function paintQrCode() {
  const qr = encodeQr(pairUrl);
  const rendered = renderQrCells(qr);
  qrSurface.presentCells(rendered.cols, rendered.rows, rendered.data);
}

paintQrCode();

tui.onCapabilitiesChange((next) => {
  caps = next;
  tui.invalidate("getState");
});

videoSurface.onResize((g) => {
  paneCols = g.cols;
  paneRows = g.rows;
  paneVisible = g.visible;
  mountGen = g.mountGen;
  inFlight = false;
  tui.invalidate("getState");
});

qrSurface.onResize((g) => {
  if (g.visible) paintQrCode();
});

videoSurface.onFramePresented((ack) => {
  inFlight = false;
  flushMs = ack.lastFlushMs;
  framesThisSec++;
  const now = Date.now();
  if (now - lastFpsTs >= 1000) {
    fps = Math.round((framesThisSec * 1000) / Math.max(1, now - lastFpsTs));
    framesThisSec = 0;
    lastFpsTs = now;
    tui.invalidate("getState");
  }
});

/** Pure TypeScript pixel -> 12-byte CellFrame transform (`presentCells` showcase). */
function presentViaTsCells(width: number, height: number, rgb: Uint8Array) {
  const cols = Math.max(1, paneCols);
  const rows = Math.max(1, paneRows);
  const needed = cols * rows * 12;
  if (tsCellBuf.length < needed) {
    tsCellBuf = new Uint8Array(needed);
    tsCellDv = new DataView(tsCellBuf.buffer);
  }
  const xStep = width / cols;
  const yStep = height / (rows * 2);
  for (let r = 0; r < rows; r++) {
    const sy0 = Math.min(height - 1, (r * 2 * yStep) | 0);
    const sy1 = Math.min(height - 1, ((r * 2 + 1) * yStep) | 0);
    const row0 = sy0 * width;
    const row1 = sy1 * width;
    for (let c = 0; c < cols; c++) {
      const sx = Math.min(width - 1, (c * xStep) | 0);
      const i0 = (row0 + sx) * 3;
      const i1 = (row1 + sx) * 3;
      const off = (r * cols + c) * 12;
      tsCellDv.setUint32(off, 0x2580, true); // '▀'
      tsCellBuf[off + 4] = rgb[i0];
      tsCellBuf[off + 5] = rgb[i0 + 1];
      tsCellBuf[off + 6] = rgb[i0 + 2];
      tsCellBuf[off + 7] = 0x03; // HAS_FG | HAS_BG
      tsCellBuf[off + 8] = rgb[i1];
      tsCellBuf[off + 9] = rgb[i1 + 1];
      tsCellBuf[off + 10] = rgb[i1 + 2];
      tsCellBuf[off + 11] = 0;
    }
  }
  const ack = videoSurface.presentCells(cols, rows, tsCellBuf.subarray(0, needed), { mountGen });
  if (ack.dropped) dropped++;
  inFlight = ack.submittedGen > ack.presentedGen;
}

function submitRgbFrame(width: number, height: number, rgb: Uint8Array) {
  lastFrameW = width;
  lastFrameH = height;
  lastFrameData = rgb;
  if (paused || !paneVisible || paneCols <= 0 || paneRows <= 0) return;
  if (mode === "ts-cells") {
    presentViaTsCells(width, height, rgb);
    return;
  }
  const ack = videoSurface.presentPixels(width, height, rgb, {
    format: "rgb24",
    mode,
    fit: FITS[fitIdx],
    mountGen,
  });
  if (ack.dropped) dropped++;
  inFlight = ack.submittedGen > ack.presentedGen;
}

/** Built-in real-time procedural RGB24 video (3D plasma + orbiting spheres + color bars). */
function renderProceduralFrame(t: number) {
  const s1x = SRC_W * (0.5 + 0.32 * Math.cos(t * 0.9));
  const s1y = SRC_H * (0.45 + 0.25 * Math.sin(t * 1.3));
  const s2x = SRC_W * (0.5 + 0.35 * Math.sin(t * 0.7));
  const s2y = SRC_H * (0.45 + 0.22 * Math.cos(t * 1.1));
  const r1 = 16 * 16;
  const r2 = 12 * 12;

  for (let y = 0; y < SRC_H; y++) {
    const yn = y / SRC_H;
    const isBar = y >= SRC_H - 8;
    for (let x = 0; x < SRC_W; x++) {
      const i = (y * SRC_W + x) * 3;
      if (isBar) {
        const band = ((x * 7) / SRC_W) | 0;
        const palette = [
          [235, 235, 235],
          [235, 235, 16],
          [16, 235, 235],
          [16, 235, 16],
          [235, 16, 235],
          [235, 16, 16],
          [16, 16, 235],
        ];
        const col = palette[band % 7];
        rgbBuf[i] = col[0];
        rgbBuf[i + 1] = col[1];
        rgbBuf[i + 2] = col[2];
        continue;
      }

      const dx1 = x - s1x;
      const dy1 = y - s1y;
      const d1 = dx1 * dx1 + dy1 * dy1;
      if (d1 < r1) {
        const shade = Math.sqrt(1 - d1 / r1);
        const spec = Math.pow(
          Math.max(0, 1 - ((dx1 + 5) * (dx1 + 5) + (dy1 + 5) * (dy1 + 5)) / r1),
          4
        );
        rgbBuf[i] = Math.min(255, (40 + 210 * shade + 180 * spec) | 0);
        rgbBuf[i + 1] = Math.min(255, (140 + 90 * shade + 180 * spec) | 0);
        rgbBuf[i + 2] = Math.min(255, (220 * shade + 200 * spec) | 0);
        continue;
      }

      const dx2 = x - s2x;
      const dy2 = y - s2y;
      const d2 = dx2 * dx2 + dy2 * dy2;
      if (d2 < r2) {
        const shade = Math.sqrt(1 - d2 / r2);
        rgbBuf[i] = Math.min(255, (240 * shade + 30) | 0);
        rgbBuf[i + 1] = Math.min(255, (90 * shade + 20) | 0);
        rgbBuf[i + 2] = Math.min(255, (170 * shade + 40) | 0);
        continue;
      }

      const xn = x / SRC_W;
      const v =
        Math.sin(xn * 8.0 + t * 1.4) +
        Math.sin(yn * 7.0 - t * 1.1) +
        Math.sin((xn + yn) * 6.0 + t * 0.8) +
        Math.sin(Math.hypot(xn - 0.5, yn - 0.5) * 12.0 - t * 2.0);
      rgbBuf[i] = (128 + 120 * Math.sin(v * 0.9)) | 0;
      rgbBuf[i + 1] = (128 + 120 * Math.sin(v * 0.9 + 2.094)) | 0;
      rgbBuf[i + 2] = (128 + 120 * Math.sin(v * 0.9 + 4.188)) | 0;
    }
  }
}

function startFfmpegStream(input: string) {
  ffmpegStreaming = true;
  sourceLabel = input.length > 36 ? `...${input.slice(-33)}` : input;
  const child = spawn("ffmpeg", [
    "-re",
    "-stream_loop",
    "-1",
    "-i",
    input,
    "-an",
    "-f",
    "rawvideo",
    "-pix_fmt",
    "rgb24",
    "-vf",
    `scale=${SRC_W}:${SRC_H}`,
    "-",
  ]);
  let offset = 0;
  child.stdout.on("data", (chunk: Uint8Array) => {
    let pos = 0;
    while (pos < chunk.length) {
      const take = Math.min(FRAME_BYTES - offset, chunk.length - pos);
      rgbBuf.set(chunk.subarray(pos, pos + take), offset);
      offset += take;
      pos += take;
      if (offset === FRAME_BYTES) {
        offset = 0;
        if (!inFlight) submitRgbFrame(SRC_W, SRC_H, rgbBuf);
        else dropped++;
      }
    }
  });
  child.on("error", () => {
    ffmpegStreaming = false;
    sourceLabel = "Procedural Plasma (ffmpeg missing)";
    notice = "ffmpeg not found; procedural fallback";
    tui.invalidate("getState");
  });
  child.on("exit", (code: number) => {
    if (code !== 0) {
      ffmpegStreaming = false;
      notice = `ffmpeg exited (${code}); procedural fallback`;
      tui.invalidate("getState");
    }
  });
}

function extractBinary(data: unknown): Uint8Array | null {
  if (data instanceof Uint8Array) return data;
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  return null;
}

function startWebSocketRelay(wsUrl: string) {
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  const connect = () => {
    phoneStatus = "Relay connecting...";
    tui.invalidate("getState");
    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    ws.onopen = () => {
      notice = "";
      phoneStatus = "Ready — scan QR with phone";
      tui.invalidate("getState");
    };
    ws.onmessage = (ev: { data: unknown }) => {
      if (typeof ev.data === "string") {
        try {
          const msg = JSON.parse(ev.data);
          if (msg.type === "publisher") {
            if (msg.connected) {
              phoneStatus = "Phone connected — tap Start Camera";
            } else {
              phoneStreaming = false;
              sourceLabel = "Procedural Plasma (160x90)";
              phoneStatus = "Phone disconnected — scan QR";
            }
            tui.invalidate("getState");
          }
        } catch {}
        return;
      }
      handleIncomingBinaryFrame(extractBinary(ev.data));
    };
    ws.onerror = () => {
      notice = "Relay WS error; retrying...";
      tui.invalidate("getState");
    };
    ws.onclose = () => {
      if (phoneStreaming) {
        phoneStreaming = false;
        sourceLabel = "Procedural Plasma (160x90)";
      }
      phoneStatus = "Relay offline — retrying...";
      tui.invalidate("getState");
      if (!reconnectTimer) {
        reconnectTimer = setTimeout(() => {
          reconnectTimer = null;
          connect();
        }, 1500);
      }
    };
  };
  connect();
}

function handleIncomingBinaryFrame(raw: Uint8Array | null) {
  if (!raw || raw.length < 4) return;
  const dv = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const w = dv.getUint16(0, true);
  const h = dv.getUint16(2, true);
  const body = raw.subarray(4);
  if (w > 0 && h > 0 && body.length >= w * h * 3) {
    const firstFrame = !phoneStreaming || sourceLabel !== `Phone Camera (${w}x${h})`;
    phoneStreaming = true;
    if (firstFrame) {
      sourceLabel = `Phone Camera (${w}x${h})`;
      phoneStatus = `LIVE (${w}x${h}) — [p] fullscreen`;
      tui.invalidate("getState");
    }
    if (!inFlight) submitRgbFrame(w, h, body);
    else dropped++;
  }
}

function startEmbeddedCameraServer(host: string, port: number, publicBase: string) {
  const token = cli.room;
  const pagePath = `/s/${token}`;
  const wsPath = `/ws/pub/${token}`;
  const html = cameraPageHtml(token);
  const allowedOrigins: string[] = [];
  if (publicBase) {
    try {
      allowedOrigins.push(new URL(publicBase).origin);
    } catch {
      allowedOrigins.push(publicBase);
    }
  }
  try {
    activeServer = tui.serve(
      {
        hostname: host,
        port,
        allowedOrigins,
        maxConnections: 16,
        maxBufferedBytes: 8 * 1024 * 1024,
        onListen(info) {
          if (!publicBase) {
            pairUrl = `http://${info.hostname}:${info.port}${pagePath}`;
            paintQrCode();
          }
          phoneStatus = `Server :${info.port} — scan QR`;
          notice = "";
          tui.invalidate("getState");
        },
      },
      (req: Request) => {
        const url = new URL(req.url);
        if (url.pathname === "/health") {
          return new Response(
            JSON.stringify({ ok: true, publishers: activePublisher ? 1 : 0 }),
            { headers: { "content-type": "application/json; charset=utf-8" } },
          );
        }
        if (url.pathname === pagePath) {
          return new Response(html, {
            headers: {
              "content-type": "text/html; charset=utf-8",
              "cache-control": "no-store",
            },
          });
        }
        if (url.pathname === wsPath) {
          const { socket, response } = tui.upgradeWebSocket(req, {
            ingressPolicy: "latest-binary",
            maxPayloadLength: 1024 * 1024,
          });
          socket.onopen = () => {
            if (activePublisher && activePublisher !== socket) {
              activePublisher.close(1000, "replaced by new publisher");
            }
            activePublisher = socket;
            phoneStatus = "Phone connected — tap Start Camera";
            socket.send(JSON.stringify({ type: "viewers", count: 1 }));
            tui.invalidate("getState");
          };
          socket.onmessage = (ev) => {
            if (typeof ev.data === "string") return;
            handleIncomingBinaryFrame(extractBinary(ev.data));
          };
          socket.onclose = () => {
            if (activePublisher === socket) {
              activePublisher = null;
              phoneStreaming = false;
              sourceLabel = "Procedural Plasma (160x90)";
              phoneStatus = "Phone disconnected — scan QR";
              tui.invalidate("getState");
            }
          };
          return response;
        }
        return new Response("Not Found", { status: 404 });
      },
    );
  } catch (e) {
    notice = `serve failed: ${e instanceof Error ? e.message : String(e)}`;
    phoneStatus = "Server failed to bind";
    tui.invalidate("getState");
  }
}

// Wire active stream source(s): in-process server (`--serve`), external WS relay, and/or ffmpeg.
if (cli.servePort !== null) {
  startEmbeddedCameraServer(cli.serveHost, cli.servePort, cli.publicUrl);
} else if (cli.wsOverride) {
  startWebSocketRelay(cli.wsOverride);
} else if (cli.mediaSrc.startsWith("ws://") || cli.mediaSrc.startsWith("wss://")) {
  startWebSocketRelay(cli.mediaSrc);
} else if (cli.relayBase) {
  const wsBase = cli.relayBase.replace(/^https:/, "wss:").replace(/^http:/, "ws:");
  startWebSocketRelay(`${wsBase}/ws/sub/${cli.room}`);
}

if (cli.mediaSrc && !cli.mediaSrc.startsWith("ws://") && !cli.mediaSrc.startsWith("wss://")) {
  startFfmpegStream(cli.mediaSrc);
}

// Procedural driver runs whenever neither phone camera nor ffmpeg is actively streaming.
setInterval(() => {
  if (phoneStreaming || ffmpegStreaming || paused) return;
  if (inFlight) {
    dropped++;
    return;
  }
  tick += 0.08;
  renderProceduralFrame(tick);
  submitRgbFrame(SRC_W, SRC_H, rgbBuf);
}, 33);

// Render one immediate initial frame so `--headless-print` shows live content right away.
renderProceduralFrame(0.4);
submitRgbFrame(SRC_W, SRC_H, rgbBuf);

export function getState() {
  const m = MODE_META[mode];
  return {
    sourceLabel,
    modeLabel: m.label,
    modeKey: m.key,
    fitLabel: FITS[fitIdx],
    paused,
    showPanel,
    fps,
    flushMs,
    dropped,
    paneSize: `${paneCols}x${paneRows}`,
    capsInfo: `${caps.colors} ${caps.cellPxW}x${caps.cellPxH}px`,
    pairUrl,
    phoneStatus,
    notice,
  };
}

export function setMode(next: string) {
  if (next in MODE_META) {
    mode = next as ModeId;
    submitRgbFrame(lastFrameW, lastFrameH, lastFrameData);
    tui.invalidate("getState");
  }
  return { ok: true };
}

export function togglePause() {
  paused = !paused;
  tui.invalidate("getState");
  return { ok: true };
}

export function cycleFit() {
  fitIdx = (fitIdx + 1) % FITS.length;
  submitRgbFrame(lastFrameW, lastFrameH, lastFrameData);
  tui.invalidate("getState");
  return { ok: true };
}

export function togglePanel() {
  showPanel = !showPanel;
  tui.invalidate("getState");
  return { ok: true };
}

export function quitApp() {
  if (activeServer) {
    activeServer.stop();
    activeServer = null;
  }
  process.exit(0);
  return { ok: true };
}
