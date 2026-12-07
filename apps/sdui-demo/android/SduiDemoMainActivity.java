// Standalone Android showcase Activity loading `libsdui_android.so` via JNI and rendering
// 100% server-driven `X3RS` and `X3WD` trees through `ExactSduiTreeView` (`LLP 1210.000`, `LLP 1219.002`).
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
import java.util.Collections;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

public final class SduiDemoMainActivity extends Activity {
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
        tabs.addView(makeButton("X3WD Widgets", this::loadWidgetsTab));
        tabs.addView(makeButton("Tier 2b Jail", this::showArtifactPreview));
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
        super.onDestroy();
        io.shutdownNow();
        if (bridge != null) {
            bridge.close();
            bridge = null;
        }
    }

    private void bootstrapSession() {
        fetchBytes(baseUrl + "/api/meta", "GET", Collections.emptyMap(), bytes -> {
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

            remoteTreeView = new ExactSduiTreeView(this, ExactSduiTreeView.Profile.FIRST_PARTY, bridge, 1);
            remoteTreeView.registerIsland("NoteScratchpad", "scratch", this::buildNoteScratchpadIsland);
            remoteTreeView.setServerActionListener(this::triggerServerAction);

            mortgageTreeView = new ExactSduiTreeView(this, ExactSduiTreeView.Profile.SANDBOXED, bridge, 2);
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
        bodyContainer.addView(remoteTreeView);
        loadRemoteFeed(currentSection);
    }

    private void loadRemoteFeed(String section) {
        statusView.setText("Streaming FirstParty X3RS (" + section + ")...");
        Map<String, String> headers = Collections.singletonMap("Accept", "application/vnd.exact.x3rs+stream");
        fetchBytes(baseUrl + "/api/screen?section=" + section, "GET", headers, bytes -> {
            streamId += 1L;
            int rc = bridge.deliverRemoteStream(1, streamId, bytes);
            statusView.setText("X3RS stream delivered via JNI (" + bytes.length + " B, rc=" + rc + ")");
            remoteTreeView.refreshFromBridge();
        });
    }

    private void triggerServerAction(String action, Button btn) {
        if (bridge == null || remoteTreeView == null) return;
        btn.setEnabled(false);
        Map<String, String> headers = new HashMap<>();
        headers.put("Accept", "application/vnd.exact.x3rs+stream");
        String skel = remoteTreeView.getSkeletonId();
        if (skel != null && !skel.isEmpty()) {
            headers.put("X-Exact-Skeleton-Id", skel);
        }
        fetchBytes(
            baseUrl + "/api/action?name=" + action + "&section=" + currentSection,
            "POST",
            headers,
            bytes -> {
                btn.setEnabled(true);
                streamId += 1L;
                int rc = bridge.deliverRemoteStream(1, streamId, bytes);
                statusView.setText(
                    "Server Action '" + action + "' -> X3RS stream (" + bytes.length + " B, rc=" + rc + ")"
                );
                remoteTreeView.refreshFromBridge();
            }
        );
    }

    private void loadWidgetsTab() {
        if (bridge == null || mortgageTreeView == null || quizTreeView == null) return;
        bodyContainer.removeAllViews();
        statusView.setText("Fetching Sandboxed X3WD Mortgage + Quiz frames...");
        fetchBytes(baseUrl + "/api/widget/mortgage", "GET", Collections.emptyMap(), mortgageBytes -> {
            int rc1 = bridge.mountSandboxedWidget(
                2, 1L, 0x1210L, mortgageBytes, "Mortgage unavailable"
            );
            fetchBytes(baseUrl + "/api/widget/quiz", "GET", Collections.emptyMap(), quizBytes -> {
                int rc2 = bridge.mountSandboxedWidget(
                    3, 2L, 0x1211L, quizBytes, "Quiz unavailable"
                );
                statusView.setText(
                    "X3WD mounted via ExactSduiTreeView: Mortgage (" + mortgageBytes.length + " B, rc=" + rc1
                        + ") + Quiz (" + quizBytes.length + " B, rc=" + rc2 + ")"
                );
                bodyContainer.removeAllViews();
                LinearLayout mortgageCard = makeCard("Mortgage Calculator + 120 Hz Chart (Server-Driven X3WD)");
                mortgageCard.addView(mortgageTreeView);
                bodyContainer.addView(mortgageCard);
                mortgageTreeView.refreshFromBridge();

                LinearLayout quizCard = makeCard("Interactive SDUI Quiz (Server-Driven X3WD)");
                quizCard.addView(quizTreeView);
                bodyContainer.addView(quizCard);
                quizTreeView.refreshFromBridge();
            });
        });
    }

    private void showArtifactPreview() {
        if (bridge == null) return;
        bodyContainer.removeAllViews();
        statusView.setText("Tier 2b Artifact Preview Card (0 live WebViews in hierarchy).");
        bodyContainer.addView(makeButton("Open Jailed Android WebView Sheet", () ->
            fetchBytes(baseUrl + "/api/artifact/html", "GET", Collections.emptyMap(), bytes -> {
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
                    runOnUiThread(() -> cb.onReady(result));
                }
            } catch (final Exception e) {
                runOnUiThread(() -> statusView.setText("Network error: " + e.getMessage()));
            } finally {
                if (conn != null) conn.disconnect();
            }
        });
    }
}
