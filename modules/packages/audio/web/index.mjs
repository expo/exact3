// @exact/audio real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Implements a preloaded multitrack sample bank over Web Audio API (AudioContext) with zero globals.

export const PACKAGE_ID = "@exact/audio";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_audio_sequencer"]);
export const MAX_POLYPHONY = 32;
export const MAX_PRELOADED_BYTES = 64 * 1024 * 1024;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

export function createAudioAdapter(options = {}) {
  const AudioContextCtor =
    options.AudioContext ??
    (typeof globalThis !== "undefined"
      ? globalThis.AudioContext || globalThis.webkitAudioContext || null
      : null);
  let destroyed = false;
  let audioCtx = null;
  let bankBytes = 0;
  let nextVoiceId = 1;
  const samples = new Map();
  const activeVoices = new Map();

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "audio adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "audio operation aborted");
    }
  }

  function ensureContext() {
    if (!audioCtx && AudioContextCtor) {
      audioCtx = new AudioContextCtor({ latencyHint: "interactive" });
    }
    return audioCtx;
  }

  async function preloadSample(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const id = String(args?.id || "").trim();
    if (!id) {
      throw new ExactModuleError("InvalidArgument", "sample id is required");
    }
    const sampleRateHz = Number(args?.sampleRateHz ?? 48000);
    if (!Number.isFinite(sampleRateHz) || sampleRateHz < 8000 || sampleRateHz > 192000) {
      throw new ExactModuleError("InvalidSampleRate", `unsupported sample rate ${sampleRateHz}`);
    }
    const channels = Number(args?.channels ?? 1);
    if (channels !== 1 && channels !== 2) {
      throw new ExactModuleError("InvalidChannels", `unsupported channel count ${channels}`);
    }
    const frames =
      args?.frames instanceof Float32Array
        ? args.frames
        : new Float32Array(Array.isArray(args?.frames) ? args.frames : []);
    const addedBytes = frames.byteLength;
    const prevBytes = samples.has(id) ? samples.get(id).byteLength : 0;
    if (bankBytes - prevBytes + addedBytes > MAX_PRELOADED_BYTES) {
      throw new ExactModuleError("BankMemoryExceeded", "audio sample bank exceeded 64 MiB limit");
    }
    let audioBuffer = null;
    const ctx = ensureContext();
    if (ctx && typeof ctx.createBuffer === "function" && frames.length > 0) {
      audioBuffer = ctx.createBuffer(channels, Math.max(1, Math.floor(frames.length / channels)), sampleRateHz);
      audioBuffer.copyToChannel(frames.subarray(0, audioBuffer.length), 0);
    }
    bankBytes = bankBytes - prevBytes + addedBytes;
    samples.set(id, { id, sampleRateHz, channels, frames, byteLength: addedBytes, audioBuffer });
  }

  async function triggerSample(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const sampleId = String(args?.sampleId ?? args?.id ?? "");
    const sample = samples.get(sampleId);
    if (!sample) {
      throw new ExactModuleError("UnknownSample", `sample ${sampleId} is not preloaded`);
    }
    const gain = Number(args?.gain ?? 1.0);
    if (!Number.isFinite(gain) || gain < 0 || gain > 2) {
      throw new ExactModuleError("InvalidGain", "gain must be finite in 0..2");
    }
    if (activeVoices.size >= MAX_POLYPHONY) {
      const oldestKey = activeVoices.keys().next().value;
      if (oldestKey !== undefined) {
        const oldest = activeVoices.get(oldestKey);
        try {
          oldest?.source?.stop?.();
        } catch (_) {}
        activeVoices.delete(oldestKey);
      }
    }
    const voiceId = nextVoiceId++;
    let source = null;
    const ctx = ensureContext();
    if (ctx && sample.audioBuffer && typeof ctx.createBufferSource === "function") {
      source = ctx.createBufferSource();
      source.buffer = sample.audioBuffer;
      source.loop = Boolean(args?.loop);
      const gainNode = ctx.createGain();
      gainNode.gain.value = gain;
      source.connect(gainNode);
      gainNode.connect(ctx.destination);
      source.onended = () => activeVoices.delete(voiceId);
      source.start(0);
    }
    activeVoices.set(voiceId, { voiceId, sampleId, source });
    return voiceId;
  }

  async function stopVoice(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const voiceId = Number(args?.voiceId ?? 0);
    const active = activeVoices.get(voiceId);
    if (active) {
      try {
        active.source?.stop?.();
      } catch (_) {}
      activeVoices.delete(voiceId);
    }
  }

  function destroy() {
    destroyed = true;
    for (const active of activeVoices.values()) {
      try {
        active.source?.stop?.();
      } catch (_) {}
    }
    activeVoices.clear();
    samples.clear();
    bankBytes = 0;
    if (audioCtx && typeof audioCtx.close === "function") {
      try {
        audioCtx.close();
      } catch (_) {}
    }
    audioCtx = null;
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    preloadSample,
    triggerSample,
    stopVoice,
    destroy,
  });
}

export async function preloadSample(args = {}, options = {}) {
  const adapter = createAudioAdapter(options);
  try {
    return await adapter.preloadSample(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function triggerSample(args = {}, options = {}) {
  const adapter = createAudioAdapter(options);
  try {
    return await adapter.triggerSample(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function stopVoice(args = {}, options = {}) {
  const adapter = createAudioAdapter(options);
  try {
    return await adapter.stopVoice(args, options);
  } finally {
    adapter.destroy();
  }
}
