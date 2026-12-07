// Standalone Android showcase Activity loading `libsdui_android.so` via JNI (`LLP 1210.000`, `LLP 1020`).
package dev.exact.sduidemo;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;
import dev.exact.sdui.ExactSduiBridge;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONArray;
import org.json.JSONObject;

public final class SduiDemoMainActivity extends Activity {
    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private String baseUrl = "http://127.0.0.1:8787";
    private ExactSduiBridge bridge;
    private TextView statusView;
    private LinearLayout bodyContainer;
    private double localIslandClicks = 0.0;
    private String localIslandDraft = "";
    private String currentSection = "overview";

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
        heading.setTextColor(Color.BLACK);
        heading.setPadding(0, 0, 0, 16);
        root.addView(heading);

        LinearLayout tabs = new LinearLayout(this);
        tabs.setOrientation(LinearLayout.HORIZONTAL);
        tabs.addView(makeButton("X3RS Feed", () -> loadRemoteFeed(currentSection)));
        tabs.addView(makeButton("X3WD Widgets", this::loadWidgets));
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
        fetchBytes(baseUrl + "/api/meta", "GET", bytes -> {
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
            loadRemoteFeed(currentSection);
        });
    }

    private void loadRemoteFeed(String section) {
        currentSection = section;
        if (bridge == null) return;
        statusView.setText("Fetching FirstParty X3RS frame (" + section + ")...");
        fetchBytes(baseUrl + "/api/screen?section=" + section, "GET", bytes -> {
            int rc = bridge.deliverRemoteFrame(1, 1L, bytes);
            statusView.setText("X3RS delivered via JNI (" + bytes.length + " B, rc=" + rc + ")");
            renderRemoteFeed(section);
        });
    }

    private void triggerServerAction(String action, String section) {
        if (bridge == null) return;
        fetchBytes(
            baseUrl + "/api/action?name=" + action + "&section=" + section,
            "POST",
            bytes -> {
                int rc = bridge.deliverRemoteFrame(1, 1L, bytes);
                statusView.setText(
                    "Server Action '" + action + "' -> X3RS (" + bytes.length + " B, rc=" + rc + ")"
                );
                renderRemoteFeed(section);
            }
        );
    }

    private void renderRemoteFeed(String section) {
        bodyContainer.removeAllViews();
        Double saved = bridge.getRemoteIslandNumber(1, "NoteScratchpad", "scratch", "clicks");
        if (saved != null) localIslandClicks = saved;

        TextView textsView = new TextView(this);
        textsView.setTextColor(Color.BLACK);
        textsView.setText(formatTextsJson(bridge.copyLastTextsJson()));
        textsView.setPadding(0, 8, 0, 16);
        bodyContainer.addView(textsView);

        EditText draft = new EditText(this);
        draft.setHint("Client Island draft (survives X3RS refresh)");
        draft.setText(localIslandDraft);
        bodyContainer.addView(draft);

        bodyContainer.addView(makeButton(
            "Client Island Local Clicks: " + (int) localIslandClicks,
            () -> {
                localIslandDraft = draft.getText().toString();
                localIslandClicks += 1.0;
                bridge.setRemoteIslandNumber(
                    1, "NoteScratchpad", "scratch", "clicks", localIslandClicks
                );
                renderRemoteFeed(section);
            }
        ));
        bodyContainer.addView(makeButton(
            "Dispatch Server Action (+1)",
            () -> {
                localIslandDraft = draft.getText().toString();
                triggerServerAction("bump_counter", section);
            }
        ));
        bodyContainer.addView(makeButton(
            "Toggle Unknown Component Fallback",
            () -> {
                localIslandDraft = draft.getText().toString();
                triggerServerAction("toggle_unknown", section);
            }
        ));
    }

    private void loadWidgets() {
        if (bridge == null) return;
        bodyContainer.removeAllViews();
        statusView.setText("Fetching Sandboxed X3WD Mortgage + Quiz frames...");
        fetchBytes(baseUrl + "/api/widget/mortgage", "GET", mortgageBytes -> {
            int rc1 = bridge.mountSandboxedWidget(
                2, 1L, 0x1210L, mortgageBytes, "Mortgage unavailable"
            );
            fetchBytes(baseUrl + "/api/widget/quiz", "GET", quizBytes -> {
                int rc2 = bridge.mountSandboxedWidget(
                    3, 2L, 0x1211L, quizBytes, "Quiz unavailable"
                );
                statusView.setText(
                    "X3WD mounted via JNI: Mortgage (" + mortgageBytes.length + " B, rc=" + rc1
                        + ") + Quiz (" + quizBytes.length + " B, rc=" + rc2 + ")"
                );
                renderWidgets();
            });
        });
    }

    private void renderWidgets() {
        bodyContainer.removeAllViews();
        TextView output = new TextView(this);
        output.setTextColor(Color.BLACK);

        final TextView scrubView = new TextView(this);
        scrubView.setTextColor(Color.DKGRAY);
        scrubView.setText("Touch & drag chart below for 120 Hz Canvas scrub reticle.");

        final VectorChartView chartView = new VectorChartView(this);
        int chartHeightPx = (int) (210 * getResources().getDisplayMetrics().density);
        LinearLayout.LayoutParams chartParams = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            chartHeightPx
        );
        chartParams.setMargins(0, 12, 0, 12);
        chartView.setLayoutParams(chartParams);
        chartView.setScrubListener(nx -> {
            int year = Math.max(1, Math.min(30, Math.round(nx * 29f) + 1));
            scrubView.setText("Scrubbing year " + year + " of 30 (0 engine wakes)");
        });

        SeekBar slider = new SeekBar(this);
        slider.setMax(95);
        slider.setProgress(35);
        Runnable refreshCalc = () -> {
            double loan = 50_000.0 + slider.getProgress() * 10_000.0;
            bridge.setWidgetNumberCell(2, 0, loan);
            byte[] vec = bridge.lowerChartVectorWire(2, 0, 360f, 200f);
            chartView.setVectorWire(vec);
            output.setText(
                formatTextsJson(bridge.copyLastTextsJson())
                    + "\nLive Canvas VectorScene chart: " + (vec != null ? vec.length : 0) + " B"
            );
        };
        slider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar sb, int progress, boolean fromUser) {
                refreshCalc.run();
            }

            @Override
            public void onStartTrackingTouch(SeekBar sb) {}

            @Override
            public void onStopTrackingTouch(SeekBar sb) {}
        });
        bodyContainer.addView(slider);
        bodyContainer.addView(output);
        bodyContainer.addView(scrubView);
        bodyContainer.addView(chartView);
        refreshCalc.run();

        TextView quizOut = new TextView(this);
        quizOut.setTextColor(Color.BLACK);
        quizOut.setPadding(0, 24, 0, 8);
        quizOut.setText("Interactive X3WD Quiz (tap Choice A or B):");
        bodyContainer.addView(quizOut);

        LinearLayout quizRow = new LinearLayout(this);
        quizRow.setOrientation(LinearLayout.HORIZONTAL);
        quizRow.addView(makeButton("Choose A", () -> {
            bridge.pressWidgetNode(3, 2, true);
            quizOut.setText(formatTextsJson(bridge.copyLastTextsJson()));
        }));
        quizRow.addView(makeButton("Choose B", () -> {
            bridge.pressWidgetNode(3, 3, true);
            quizOut.setText(formatTextsJson(bridge.copyLastTextsJson()));
        }));
        quizRow.addView(makeButton("Reset", () -> {
            bridge.pressWidgetNode(3, 6, true);
            quizOut.setText(formatTextsJson(bridge.copyLastTextsJson()));
        }));
        bodyContainer.addView(quizRow);
    }

    private void showArtifactPreview() {
        if (bridge == null) return;
        bodyContainer.removeAllViews();
        statusView.setText("Tier 2b Artifact Preview Card (0 live WebViews in hierarchy).");
        bodyContainer.addView(makeButton("Open Jailed Android WebView Sheet", () ->
            fetchBytes(baseUrl + "/api/artifact/html", "GET", bytes -> {
                String html = new String(bytes, StandardCharsets.UTF_8);
                bridge.openArtifactSheet(this, "pendulum", html);
            })
        ));
    }

    private String formatTextsJson(byte[] bytes) {
        if (bytes == null) return "";
        try {
            JSONArray arr = new JSONArray(new String(bytes, StandardCharsets.UTF_8));
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < arr.length(); i++) {
                if (i > 0) sb.append('\n');
                sb.append(arr.optString(i, ""));
            }
            return sb.toString();
        } catch (Exception e) {
            return new String(bytes, StandardCharsets.UTF_8);
        }
    }

    private Button makeButton(String label, Runnable action) {
        Button b = new Button(this);
        b.setText(label);
        b.setOnClickListener(v -> action.run());
        return b;
    }

    private interface BytesCallback {
        void onReady(byte[] bytes);
    }

    private void fetchBytes(String urlStr, String method, BytesCallback cb) {
        io.execute(() -> {
            HttpURLConnection conn = null;
            try {
                conn = (HttpURLConnection) new URL(urlStr).openConnection();
                conn.setRequestMethod(method);
                conn.setConnectTimeout(5000);
                conn.setReadTimeout(5000);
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
