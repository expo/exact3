// Standalone Android showcase Activity loading `libsdui_android.so` via JNI, rendering
// 100% server-driven `X3RS` and `X3WD` trees through `ExactSduiTreeView`, and receiving live
// binary `/api/stream` push deltas (`LLP 1210.000`, `LLP 1219.002`, `LLP 1222.001`).
package dev.exact.sduidemo;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import dev.exact.sdui.ExactSduiBridge;
import dev.exact.sdui.ExactSduiTreeView;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;
import org.json.JSONObject;

public final class SduiDemoMainActivity extends Activity {
    private static final int PUSH_STALL_TIMEOUT_MS = 30_000;
    private static final int PUSH_BASE_BACKOFF_MS = 250;
    private static final int PUSH_MAX_BACKOFF_MS = 8_000;

    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private String baseUrl = "http://127.0.0.1:8787";
    private ExactSduiBridge bridge;
    private TextView statusView;
    private LinearLayout bodyContainer;
    private String currentSection = "overview";
    private long streamId = 0L;
    private double localIslandClicks = 0.0;

    private ExactSduiTreeView remoteTreeView;
    private ExactSduiTreeView mortgageTreeView;
    private ExactSduiTreeView quizTreeView;

    private volatile boolean destroyed = false;
    private int activeTab = 0;
    private volatile long pushGeneration = 0L;
    private volatile Thread pushThread;
    private volatile HttpURLConnection activePushConn;
    private long highestPushEpoch = 0L;
    private long highestPushSkelId = 0L;
    private long highestPushSeq = 0L;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        ExactSduiBridge.loadLibrary("sdui_android");
        String extra = getIntent().getStringExtra("sdui_base_url");
        if (extra != null && !extra.isEmpty()) {
            baseUrl = extra;
        }

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(40, 128, 40, 64);
        root.setBackgroundColor(Color.WHITE);

        TextView heading = new TextView(this);
        heading.setText("Exact SDUI Showcase (Android JNI)");
        heading.setTextSize(21f);
        heading.setTypeface(null, Typeface.BOLD);
        heading.setTextColor(Color.BLACK);
        heading.setPadding(0, 0, 0, 16);
        root.addView(heading);

        LinearLayout tabs = new LinearLayout(this);
        tabs.setOrientation(LinearLayout.HORIZONTAL);
        tabs.addView(makeButton("X3RS Feed", this::mountRemoteTab));
        tabs.addView(makeButton("X3WD Widgets", () -> {
            stopRemotePush();
            loadWidgetsTab();
        }));
        tabs.addView(makeButton("Tier 2b Jail", () -> {
            stopRemotePush();
            showArtifactPreview();
        }));
        root.addView(tabs);

        statusView = new TextView(this);
        statusView.setText("Connecting to " + baseUrl + "...");
        statusView.setTextColor(Color.DKGRAY);
        statusView.setPadding(0, 16, 0, 16);
        root.addView(statusView);

        bodyContainer = new LinearLayout(this);
        bodyContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(bodyContainer);

        ScrollView scroll = new ScrollView(this);
        scroll.setFitsSystemWindows(true);
        scroll.setBackgroundColor(Color.WHITE);
        scroll.addView(root);
        setContentView(scroll);

        bootstrapSession();
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        stopRemotePush();
        super.onDestroy();
        io.shutdownNow();
        if (bridge != null) {
            bridge.unmountArena(1);
            bridge.unmountArena(2);
            bridge.unmountArena(3);
            bridge.close();
            bridge = null;
        }
    }

    private static void detachFromParent(android.view.View v) {
        if (v != null && v.getParent() instanceof android.view.ViewGroup) {
            ((android.view.ViewGroup) v.getParent()).removeView(v);
        }
    }

    private void bootstrapSession() {
        fetchBytes(baseUrl + "/api/meta", "GET", Collections.emptyMap(), bytes -> {
            if (destroyed) return;
            long digest = 0L;
            try {
                JSONObject meta = new JSONObject(new String(bytes, StandardCharsets.UTF_8));
                digest = Long.parseUnsignedLong(meta.optString("envelopeDigest", "0"));
            } catch (Exception ignored) {
            }
            float height = getResources().getDisplayMetrics().heightPixels;
            bridge = new ExactSduiBridge(1L, digest, height);
            bridge.registerComponent("NoteScratchpad");
            bridge.registerAction("bump_counter");
            bridge.registerAction("refresh_feed");
            bridge.registerAction("toggle_unknown");

            ExactSduiTreeView.ChartHostFactory leafVectorFactory = ctx -> {
                final VectorChartView vec = new VectorChartView(ctx);
                vec.setScrubEnabled(false);
                return new ExactSduiTreeView.ChartHost() {
                    @Override
                    public android.view.View getView() {
                        return vec;
                    }

                    @Override
                    public void setVectorWire(byte[] wire) {
                        vec.setVectorWire(wire);
                    }

                    @Override
                    public void setScrubEnabled(boolean enabled) {
                        vec.setScrubEnabled(enabled);
                    }
                };
            };

            remoteTreeView = new ExactSduiTreeView(this, ExactSduiTreeView.Profile.FIRST_PARTY, bridge, 1);
            remoteTreeView.setLeafVectorHostFactory(leafVectorFactory);
            remoteTreeView.registerIsland("NoteScratchpad", "scratch", this::buildNoteScratchpadIsland);
            remoteTreeView.setServerActionListener(this::triggerServerAction);

            mortgageTreeView = new ExactSduiTreeView(this, ExactSduiTreeView.Profile.SANDBOXED, bridge, 2);
            mortgageTreeView.setLeafVectorHostFactory(leafVectorFactory);
            mortgageTreeView.setChartHostFactory(ctx -> {
                LinearLayout box = new LinearLayout(ctx);
                box.setOrientation(LinearLayout.VERTICAL);
                final TextView scrub = new TextView(ctx);
                scrub.setTextSize(11f);
                scrub.setTextColor(0xFF64748B);
                scrub.setText("Touch & drag chart for 120 Hz scrub reticle (0 engine wakes)");
                final VectorChartView chart = new VectorChartView(ctx);
                chart.setScrubListener(nx -> {
                    int step = Math.max(1, Math.min(30, Math.round(nx * 29f) + 1));
                    scrub.setText("Scrubbing point " + step + " (0 engine wakes)");
                });
                int chartHeight = Math.round(200f * ctx.getResources().getDisplayMetrics().density);
                box.addView(chart, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, chartHeight));
                box.addView(scrub);
                return new ExactSduiTreeView.ChartHost() {
                    @Override
                    public android.view.View getView() {
                        return box;
                    }

                    @Override
                    public void setVectorWire(byte[] wire) {
                        chart.setVectorWire(wire);
                    }
                };
            });
            quizTreeView = new ExactSduiTreeView(this, ExactSduiTreeView.Profile.SANDBOXED, bridge, 3);
            quizTreeView.setLeafVectorHostFactory(leafVectorFactory);
            quizTreeView.setWidgetEventListener((action, payloadJson) ->
                statusView.setText("Verified WidgetEvent: " + action + " " + payloadJson)
            );

            mountRemoteTab();
        });
    }

    private ExactSduiTreeView.IslandHost buildNoteScratchpadIsland() {
        LinearLayout card = makeCard("Client Island: NoteScratchpad (survives X3RS refreshes)");
        LinearLayout slotBox = new LinearLayout(this);
        slotBox.setOrientation(LinearLayout.VERTICAL);
        EditText draft = new EditText(this);
        draft.setHint("Type local note — survives server refresh...");
        final Button counterBtn = new Button(this);
        counterBtn.setAllCaps(false);
        counterBtn.setText("Local Island Clicks: 0");
        counterBtn.setOnClickListener(v -> {
            localIslandClicks += 1.0;
            bridge.setRemoteIslandNumber(1, "NoteScratchpad", "scratch", "clicks", localIslandClicks);
            counterBtn.setText("Local Island Clicks: " + (int) localIslandClicks);
        });
        card.addView(slotBox);
        card.addView(draft);
        card.addView(counterBtn);
        return new ExactSduiTreeView.IslandHost(card, slotBox);
    }

    private void mountRemoteTab() {
        if (bridge == null || remoteTreeView == null) return;
        activeTab = 0;
        bodyContainer.removeAllViews();
        LinearLayout sectionRow = new LinearLayout(this);
        sectionRow.setOrientation(LinearLayout.HORIZONTAL);
        for (final String sec : new String[] { "overview", "finance", "study" }) {
            sectionRow.addView(makeButton(sec, () -> {
                currentSection = sec;
                loadRemoteFeed(sec);
            }));
        }
        bodyContainer.addView(sectionRow);
        detachFromParent(remoteTreeView);
        bodyContainer.addView(remoteTreeView);
        loadRemoteFeed(currentSection);
    }

    private void loadRemoteFeed(final String section) {
        stopRemotePush();
        statusView.setText("Streaming FirstParty X3RS (" + section + ")...");
        final long reqStreamId = ++streamId;
        Map<String, String> headers = Collections.singletonMap("Accept", "application/vnd.exact.x3rs+stream");
        fetchBytes(baseUrl + "/api/screen?section=" + section, "GET", headers, bytes -> {
            if (destroyed || bridge == null || activeTab != 0 || !section.equals(currentSection)) return;
            int rc = bridge.deliverRemoteStream(1, reqStreamId, bytes);
            statusView.setText("X3RS stream delivered via JNI (" + bytes.length + " B, rc=" + rc + "); push live");
            remoteTreeView.refreshFromBridge();
            startRemotePush(section);
        });
    }

    private void stopRemotePush() {
        pushGeneration += 1L;
        HttpURLConnection conn = activePushConn;
        activePushConn = null;
        if (conn != null) {
            try { conn.disconnect(); } catch (Exception ignored) {}
        }
        Thread t = pushThread;
        pushThread = null;
        if (t != null) {
            t.interrupt();
        }
    }

    /**
     * Persistent binary `[u32_le len][frame]` `/api/stream` push loop on a dedicated daemon thread
     * (`LLP 1222.001` D3). All JNI bridge & UI calls execute serially on the UI thread via
     * bounded `CountDownLatch` handoffs with `Long.toUnsignedString` cursor headers, 30s stall
     * timeouts, and progress-gated exponential reconnect backoff.
     */
    private void startRemotePush(final String section) {
        stopRemotePush();
        final long myGen = pushGeneration;
        Thread worker = new Thread(() -> runRemotePushLoop(section, myGen), "exact-sdui-push-" + myGen);
        worker.setDaemon(true);
        pushThread = worker;
        worker.start();
    }

    private boolean runOnUiSync(Runnable task) throws InterruptedException {
        if (destroyed) return false;
        final CountDownLatch latch = new CountDownLatch(1);
        runOnUiThread(() -> {
            try {
                if (!destroyed) task.run();
            } finally {
                latch.countDown();
            }
        });
        latch.await();
        return !destroyed;
    }

    private void runRemotePushLoop(final String section, final long myGen) {
        int backoffMs = PUSH_BASE_BACKOFF_MS;
        while (!destroyed && pushGeneration == myGen) {
            HttpURLConnection conn = null;
            try {
                final long[] cursor = new long[4];
                final long[] streamIdOut = new long[1];
                final AtomicInteger curRc = new AtomicInteger(ExactSduiBridge.ERR_INVALID_ARG);
                if (!runOnUiSync(() -> {
                    if (bridge == null || pushGeneration != myGen) return;
                    curRc.set(bridge.remoteResumeCursor(1, cursor));
                    if (curRc.get() == ExactSduiBridge.OK && cursor[0] != 0L) {
                        highestPushEpoch = cursor[1];
                        highestPushSkelId = cursor[2];
                        highestPushSeq = cursor[3];
                    }
                    streamId += 1L;
                    streamIdOut[0] = streamId;
                })) {
                    return;
                }
                if (pushGeneration != myGen || curRc.get() != ExactSduiBridge.OK) return;
                final long myStreamId = streamIdOut[0];

                conn = (HttpURLConnection) new URL(baseUrl + "/api/stream?section=" + section).openConnection();
                activePushConn = conn;
                conn.setRequestMethod("GET");
                conn.setConnectTimeout(5_000);
                conn.setReadTimeout(PUSH_STALL_TIMEOUT_MS);
                conn.setRequestProperty("Accept", "application/vnd.exact.x3rs+stream");
                if (cursor[0] != 0L) {
                    if (cursor[1] != 0L) {
                        conn.setRequestProperty("X-Exact-Push-Epoch", Long.toUnsignedString(cursor[1]));
                    }
                    conn.setRequestProperty("X-Exact-Skeleton-Id", Long.toUnsignedString(cursor[2]));
                    conn.setRequestProperty("X-Exact-Last-Seq", Long.toUnsignedString(cursor[3]));
                }
                int httpStatus = conn.getResponseCode();
                if (httpStatus != 200) {
                    throw new IllegalStateException("Push HTTP status " + httpStatus);
                }
                String rawEpoch = conn.getHeaderField("X-Exact-Push-Epoch");
                long parsedEpoch = 0L;
                if (rawEpoch != null && !rawEpoch.trim().isEmpty()) {
                    parsedEpoch = Long.parseUnsignedLong(rawEpoch.trim());
                }
                final long effectiveEpoch = parsedEpoch != 0L ? parsedEpoch : (highestPushEpoch != 0L ? highestPushEpoch : 1L);
                final AtomicInteger beginRc = new AtomicInteger(ExactSduiBridge.ERR_INVALID_ARG);
                if (!runOnUiSync(() -> {
                    if (bridge == null || pushGeneration != myGen) return;
                    beginRc.set(bridge.remotePushBegin(1, myStreamId, effectiveEpoch));
                })) {
                    return;
                }
                if (beginRc.get() != ExactSduiBridge.OK) {
                    throw new IllegalStateException("remotePushBegin rc=" + beginRc.get());
                }

                long lastProgressMs = System.currentTimeMillis();
                try (InputStream in = conn.getInputStream()) {
                    byte[] buf = new byte[4096];
                    int n;
                    while (!destroyed && pushGeneration == myGen && (n = in.read(buf)) >= 0) {
                        if (n == 0) continue;
                        final byte[] chunk = Arrays.copyOf(buf, n);
                        final int[] counts = new int[2];
                        final AtomicInteger feedRc = new AtomicInteger(ExactSduiBridge.ERR_INVALID_ARG);
                        final boolean[] progressed = new boolean[1];
                        if (!runOnUiSync(() -> {
                            if (bridge == null || pushGeneration != myGen) return;
                            int rc = bridge.remotePushFeed(1, myStreamId, chunk, counts);
                            feedRc.set(rc);
                            if (rc != ExactSduiBridge.OK) return;
                            if (counts[1] > 0) {
                                progressed[0] = true;
                            }
                            if (counts[0] > 0) {
                                long[] curNow = new long[4];
                                if (bridge.remoteResumeCursor(1, curNow) == ExactSduiBridge.OK && curNow[0] != 0L) {
                                    if (curNow[1] != highestPushEpoch
                                        || curNow[2] != highestPushSkelId
                                        || Long.compareUnsigned(curNow[3], highestPushSeq) > 0) {
                                        highestPushEpoch = curNow[1];
                                        highestPushSkelId = curNow[2];
                                        highestPushSeq = curNow[3];
                                        progressed[0] = true;
                                    }
                                }
                                remoteTreeView.refreshFromBridge();
                                statusView.setText(
                                    "Live X3RS push (" + section + "): " + counts[0] + " update(s) applied"
                                );
                            }
                        })) {
                            return;
                        }
                        if (feedRc.get() != ExactSduiBridge.OK) {
                            throw new IllegalStateException("remotePushFeed rc=" + feedRc.get());
                        }
                        if (counts[0] > 0 || counts[1] > 0) {
                            lastProgressMs = System.currentTimeMillis();
                        } else if (System.currentTimeMillis() - lastProgressMs > PUSH_STALL_TIMEOUT_MS) {
                            throw new IllegalStateException("Push stream stalled without complete record");
                        }
                        if (progressed[0]) {
                            backoffMs = PUSH_BASE_BACKOFF_MS;
                        }
                    }
                }
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
                return;
            } catch (Exception ignored) {
                // Reconnect with bounded exponential backoff below.
            } finally {
                if (activePushConn == conn) activePushConn = null;
                if (conn != null) {
                    try { conn.disconnect(); } catch (Exception ignored) {}
                }
            }
            if (destroyed || pushGeneration != myGen) return;
            try {
                Thread.sleep(backoffMs);
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
                return;
            }
            backoffMs = Math.min(backoffMs * 2, PUSH_MAX_BACKOFF_MS);
        }
    }

    private void triggerServerAction(String action, Button btn) {
        if (bridge == null || remoteTreeView == null) return;
        btn.setEnabled(false);
        final String reqSection = currentSection;
        final long reqStreamId = ++streamId;
        Map<String, String> headers = new HashMap<>();
        headers.put("Accept", "application/vnd.exact.x3rs+stream");
        long[] cur = new long[4];
        if (bridge.remoteResumeCursor(1, cur) == ExactSduiBridge.OK && cur[0] != 0L) {
            if (cur[1] != 0L) headers.put("X-Exact-Push-Epoch", Long.toUnsignedString(cur[1]));
            headers.put("X-Exact-Skeleton-Id", Long.toUnsignedString(cur[2]));
            headers.put("X-Exact-Last-Seq", Long.toUnsignedString(cur[3]));
        } else {
            String skel = remoteTreeView.getSkeletonId();
            if (skel != null && !skel.isEmpty()) {
                headers.put("X-Exact-Skeleton-Id", skel);
            }
        }
        fetchBytes(
            baseUrl + "/api/action?name=" + action + "&section=" + reqSection,
            "POST",
            headers,
            bytes -> {
                btn.setEnabled(true);
                if (destroyed || bridge == null || activeTab != 0 || !reqSection.equals(currentSection)) return;
                int rc = bridge.deliverRemoteStream(1, reqStreamId, bytes);
                statusView.setText(
                    "Server Action '" + action + "' -> X3RS stream (" + bytes.length + " B, rc=" + rc + ")"
                );
                remoteTreeView.refreshFromBridge();
                startRemotePush(reqSection);
            }
        );
    }

    private void loadWidgetsTab() {
        if (bridge == null || mortgageTreeView == null || quizTreeView == null) return;
        activeTab = 1;
        bodyContainer.removeAllViews();
        statusView.setText("Fetching Sandboxed X3WD Mortgage + Quiz frames...");
        fetchBytes(baseUrl + "/api/widget/mortgage", "GET", Collections.emptyMap(), mortgageBytes -> {
            if (destroyed || bridge == null || activeTab != 1) return;
            int rc1 = bridge.mountSandboxedWidget(
                2, 1L, 0x1210L, mortgageBytes, "Mortgage unavailable"
            );
            fetchBytes(baseUrl + "/api/widget/quiz", "GET", Collections.emptyMap(), quizBytes -> {
                if (destroyed || bridge == null || activeTab != 1) return;
                int rc2 = bridge.mountSandboxedWidget(
                    3, 2L, 0x1211L, quizBytes, "Quiz unavailable"
                );
                statusView.setText(
                    "X3WD mounted via ExactSduiTreeView: Mortgage (" + mortgageBytes.length + " B, rc=" + rc1
                        + ") + Quiz (" + quizBytes.length + " B, rc=" + rc2 + ")"
                );
                bodyContainer.removeAllViews();
                LinearLayout mortgageCard = makeCard("Mortgage Calculator + 120 Hz Chart (Server-Driven X3WD)");
                detachFromParent(mortgageTreeView);
                mortgageCard.addView(mortgageTreeView);
                bodyContainer.addView(mortgageCard);
                mortgageTreeView.refreshFromBridge();

                LinearLayout quizCard = makeCard("Interactive SDUI Quiz (Server-Driven X3WD)");
                detachFromParent(quizTreeView);
                quizCard.addView(quizTreeView);
                bodyContainer.addView(quizCard);
                quizTreeView.refreshFromBridge();
            });
        });
    }

    private void showArtifactPreview() {
        if (bridge == null) return;
        activeTab = 2;
        bodyContainer.removeAllViews();
        statusView.setText("Tier 2b Artifact Preview Card (0 live WebViews in hierarchy).");
        bodyContainer.addView(makeButton("Open Jailed Android WebView Sheet", () ->
            fetchBytes(baseUrl + "/api/artifact/html", "GET", Collections.emptyMap(), bytes -> {
                if (destroyed || bridge == null) return;
                String html = new String(bytes, StandardCharsets.UTF_8);
                bridge.openArtifactSheet(this, "pendulum", html);
            })
        ));
    }

    private LinearLayout makeCard(String title) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(12f * getResources().getDisplayMetrics().density);
        card.setPadding(pad, pad, pad, pad);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xFFF8FAFC);
        bg.setCornerRadius(12f * getResources().getDisplayMetrics().density);
        bg.setStroke(2, 0xFFCBD5E1);
        card.setBackground(bg);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        );
        lp.setMargins(0, pad / 2, 0, pad);
        card.setLayoutParams(lp);
        TextView heading = new TextView(this);
        heading.setText(title);
        heading.setTextSize(15f);
        heading.setTypeface(null, Typeface.BOLD);
        heading.setTextColor(0xFF0F172A);
        heading.setPadding(0, 0, 0, pad / 2);
        card.addView(heading);
        return card;
    }

    private Button makeButton(String label, Runnable action) {
        Button b = new Button(this);
        b.setAllCaps(false);
        b.setText(label);
        b.setOnClickListener(v -> action.run());
        return b;
    }

    private interface BytesCallback {
        void onReady(byte[] bytes);
    }

    private void fetchBytes(String urlStr, String method, Map<String, String> headers, BytesCallback cb) {
        io.execute(() -> {
            HttpURLConnection conn = null;
            try {
                conn = (HttpURLConnection) new URL(urlStr).openConnection();
                conn.setRequestMethod(method);
                conn.setConnectTimeout(5000);
                conn.setReadTimeout(5000);
                for (Map.Entry<String, String> e : headers.entrySet()) {
                    conn.setRequestProperty(e.getKey(), e.getValue());
                }
                try (InputStream in = conn.getInputStream()) {
                    ByteArrayOutputStream buf = new ByteArrayOutputStream();
                    byte[] tmp = new byte[4096];
                    int n;
                    while ((n = in.read(tmp)) >= 0) {
                        buf.write(tmp, 0, n);
                    }
                    final byte[] result = buf.toByteArray();
                    runOnUiThread(() -> {
                        if (!destroyed) cb.onReady(result);
                    });
                }
            } catch (final Exception e) {
                runOnUiThread(() -> {
                    if (!destroyed) statusView.setText("Network error: " + e.getMessage());
                });
            } finally {
                if (conn != null) conn.disconnect();
            }
        });
    }
}
