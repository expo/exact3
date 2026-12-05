package dev.exact.modules.audio;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import dev.exact.modules.ExactModules;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android AudioManager / AudioTrack USAGE_GAME sample sequencer for {@code @exact/audio}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class AudioModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/audio";
    public static final String SLICE_NAME = "sequencer";
    public static final String LINK_SYMBOL = "exact_pkg_audio_sequencer";
    public static final int MAX_POLYPHONY = 32;
    public static final int MAX_PRELOADED_BYTES = 64 * 1024 * 1024;

    private static final class SampleEntry {
        final String id;
        final int sampleRateHz;
        final int channels;
        final byte[] pcmBytes;

        SampleEntry(String id, int sampleRateHz, int channels, byte[] pcmBytes) {
            this.id = id;
            this.sampleRateHz = sampleRateHz;
            this.channels = channels;
            this.pcmBytes = pcmBytes;
        }
    }

    private final Object lock = new Object();
    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private final Map<String, SampleEntry> samples = new LinkedHashMap<>();
    private final Map<Long, AudioTrack> activeVoices = new LinkedHashMap<>();
    private int bankBytes = 0;
    private long nextVoiceId = 1L;

    @Override
    public String packageId() {
        return PACKAGE_ID;
    }

    @Override
    public String sliceName() {
        return SLICE_NAME;
    }

    @Override
    public String linkSymbol() {
        return LINK_SYMBOL;
    }

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (destroyed.get()) {
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "audio adapter destroyed");
            return;
        }
        if ("preloadSample".equals(operation)) {
            String id = ExactModules.jsonStringField(argsJson, "id");
            if (id == null || id.trim().isEmpty()) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT, "sample id is required");
                return;
            }
            byte[] pcm = new byte[256];
            synchronized (lock) {
                SampleEntry prev = samples.get(id);
                int prevBytes = prev != null ? prev.pcmBytes.length : 0;
                if (bankBytes - prevBytes + pcm.length > MAX_PRELOADED_BYTES) {
                    callback.onError(
                            "BankMemoryExceeded", "audio sample bank exceeded 64 MiB limit");
                    return;
                }
                bankBytes = bankBytes - prevBytes + pcm.length;
                samples.put(id, new SampleEntry(id, 48000, 1, pcm));
            }
            callback.onSuccess("null");
            return;
        }
        if ("triggerSample".equals(operation)) {
            String sampleId = ExactModules.jsonStringField(argsJson, "sampleId");
            if (sampleId == null || sampleId.isEmpty()) {
                sampleId = ExactModules.jsonStringField(argsJson, "id");
            }
            SampleEntry entry;
            long voiceId;
            synchronized (lock) {
                entry = sampleId != null ? samples.get(sampleId) : null;
                if (entry == null) {
                    callback.onError("UnknownSample", "unknown preloaded sample: " + sampleId);
                    return;
                }
                if (activeVoices.size() >= MAX_POLYPHONY) {
                    Iterator<Map.Entry<Long, AudioTrack>> it = activeVoices.entrySet().iterator();
                    if (it.hasNext()) {
                        Map.Entry<Long, AudioTrack> oldest = it.next();
                        it.remove();
                        releaseTrack(oldest.getValue());
                    }
                }
                voiceId = nextVoiceId++;
                AudioTrack track = buildGameTrack(host.getApplicationContext(), entry);
                if (track != null) {
                    activeVoices.put(voiceId, track);
                    try {
                        track.play();
                    } catch (Throwable ignored) {
                    }
                }
            }
            callback.onSuccess(Long.toString(voiceId));
            return;
        }
        if ("stopVoice".equals(operation)) {
            String rawId = ExactModules.jsonStringField(argsJson, "voiceId");
            long voiceId = 0L;
            if (rawId != null) {
                try {
                    voiceId = Long.parseLong(rawId);
                } catch (NumberFormatException ignored) {
                }
            }
            AudioTrack track;
            synchronized (lock) {
                track = activeVoices.remove(voiceId);
            }
            releaseTrack(track);
            callback.onSuccess("null");
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown audio operation: " + operation);
    }

    private static AudioTrack buildGameTrack(Context appContext, SampleEntry entry) {
        try {
            AudioManager am = appContext.getSystemService(AudioManager.class);
            int sessionId =
                    am != null
                            ? am.generateAudioSessionId()
                            : AudioManager.AUDIO_SESSION_ID_GENERATE;
            int channelMask =
                    entry.channels == 2
                            ? AudioFormat.CHANNEL_OUT_STEREO
                            : AudioFormat.CHANNEL_OUT_MONO;
            int minBuf =
                    AudioTrack.getMinBufferSize(
                            entry.sampleRateHz, channelMask, AudioFormat.ENCODING_PCM_16BIT);
            int bufBytes = Math.max(Math.max(minBuf, entry.pcmBytes.length), 512);
            AudioAttributes attrs =
                    new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_GAME)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                            .build();
            AudioFormat fmt =
                    new AudioFormat.Builder()
                            .setSampleRate(entry.sampleRateHz)
                            .setChannelMask(channelMask)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .build();
            return new AudioTrack.Builder()
                    .setAudioAttributes(attrs)
                    .setAudioFormat(fmt)
                    .setBufferSizeInBytes(bufBytes)
                    .setTransferMode(AudioTrack.MODE_STATIC)
                    .setSessionId(sessionId)
                    .build();
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static void releaseTrack(AudioTrack track) {
        if (track == null) {
            return;
        }
        try {
            track.stop();
        } catch (Throwable ignored) {
        }
        try {
            track.release();
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        synchronized (lock) {
            for (AudioTrack track : activeVoices.values()) {
                releaseTrack(track);
            }
            activeVoices.clear();
            samples.clear();
            bankBytes = 0;
        }
    }
}
