// Behavioral Android View reconciliation tests for `ExactSduiTreeView` + `ExactSduiBridge`
// (`LLP 1219.002`, `LLP 1222.000`–`1222.002`).
//
// Compiled into a test APK and launched on Android Emulator by `native_bridge_contract.rs`
// using real binary `X3WD`, `X3RS`, `PRJ1`, and `SDV1` fixtures bundled in `assets/fixtures/`.
package dev.exact.sduidemo;

import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import dev.exact.sdui.ExactSduiBridge;
import dev.exact.sdui.ExactSduiTreeView;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

public final class ExactSduiTreeViewTests extends Activity {
    private static final String TAG = "ExactSduiUiTest";

    private static void expect(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError("ANDROID_UI_TEST_FAIL: " + msg);
        }
    }

    private byte[] loadFixture(String name) throws Exception {
        try (InputStream in = getAssets().open("fixtures/" + name)) {
            ByteArrayOutputStream bos = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = in.read(buf)) >= 0) {
                bos.write(buf, 0, n);
            }
            return bos.toByteArray();
        }
    }

    private static List<View> collectViews(View root) {
        List<View> out = new ArrayList<>();
        out.add(root);
        if (root instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) root;
            for (int i = 0; i < vg.getChildCount(); i++) {
                out.addAll(collectViews(vg.getChildAt(i)));
            }
        }
        return out;
    }

    private static List<String> collectTexts(View root) {
        List<String> out = new ArrayList<>();
        for (View v : collectViews(root)) {
            if (v instanceof TextView) {
                CharSequence cs = ((TextView) v).getText();
                if (cs != null && cs.length() > 0) out.add(cs.toString());
            }
        }
        return out;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        try {
            runAllTests();
            Log.i(TAG, "ANDROID_SDUI_TREE_VIEW_TESTS_PASSED");
        } catch (Throwable t) {
            Log.e(TAG, "ANDROID_SDUI_TREE_VIEW_TESTS_FAILED: " + t.getMessage(), t);
        } finally {
            finish();
        }
    }

    private void runAllTests() throws Exception {
        ExactSduiBridge.loadLibrary("sdui_android");
        long digest = 0x1222_BEEF_CAFEL;
        ExactSduiBridge bridge = new ExactSduiBridge(4242L, digest, 844f);
        try {
            expect(bridge.registerComponent("IslandA") == ExactSduiBridge.OK, "register IslandA");
            expect(bridge.registerComponent("IslandB") == ExactSduiBridge.OK, "register IslandB");
            expect(bridge.registerAction("act_ok") == ExactSduiBridge.OK, "register act_ok");

            ExactSduiTreeView.ChartHostFactory leafFactory = ctx -> {
                final VectorChartView vec = new VectorChartView(ctx);
                vec.setScrubEnabled(false);
                return new ExactSduiTreeView.ChartHost() {
                    @Override
                    public View getView() {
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

            // 1. 10x identical widget remounts without false quarantine (-6) + live cell update.
            byte[] widgetA = loadFixture("widget_text.x3wd");
            for (int i = 0; i < 10; i++) {
                int rc = bridge.mountSandboxedWidget(10, 100L, 0xAA01L, widgetA, "fb");
                expect(rc == ExactSduiBridge.OK, "healthy remount #" + i + " returned " + rc);
            }
            ExactSduiTreeView widgetTree = new ExactSduiTreeView(
                this, ExactSduiTreeView.Profile.SANDBOXED, bridge, 10
            );
            expect(widgetTree.refreshFromBridge(), "initial widget render");
            expect(collectTexts(widgetTree).contains("PlainText"), "expected PlainText");
            expect(
                bridge.setWidgetNumberCell(10, 0, 42.0) == ExactSduiBridge.OK,
                "setWidgetNumberCell"
            );
            expect(widgetTree.refreshFromBridge(), "refresh after cell update");
            expect(collectTexts(widgetTree).contains("42"), "expected updated value 42");

            // 2. Kind-swap reconciliation (`column -> row` and `text -> button` at same nodeIdx).
            byte[] widgetSwap = loadFixture("widget_button_row.x3wd");
            expect(
                bridge.mountSandboxedWidget(10, 101L, 0xAA02L, widgetSwap, "fb") == ExactSduiBridge.OK,
                "mount kind-swap widget"
            );
            expect(widgetTree.refreshFromBridge(), "render kind-swap widget");
            List<View> swapViews = collectViews(widgetTree);
            boolean hasHorizontal = false;
            boolean hasTapBtn = false;
            for (View v : swapViews) {
                if (v instanceof LinearLayout && ((LinearLayout) v).getOrientation() == LinearLayout.HORIZONTAL) {
                    hasHorizontal = true;
                }
                if (v instanceof Button && "TapNow".equals(((Button) v).getText().toString())) {
                    hasTapBtn = true;
                }
            }
            expect(hasHorizontal, "expected HORIZONTAL LinearLayout after column->row swap");
            expect(hasTapBtn, "expected Button(TapNow) after text->button swap");

            // 3. Client Island identity preservation AND Island A -> Island B swap at same nodeIdx.
            ExactSduiTreeView remoteTree = new ExactSduiTreeView(
                this, ExactSduiTreeView.Profile.FIRST_PARTY, bridge, 20
            );
            final TextView islandAView = new TextView(this);
            islandAView.setText("ISLAND_A_VIEW");
            final TextView islandBView = new TextView(this);
            islandBView.setText("ISLAND_B_VIEW");
            final int[] builds = new int[2];
            remoteTree.registerIsland("IslandA", "main", () -> {
                builds[0]++;
                return new ExactSduiTreeView.IslandHost(islandAView, null);
            });
            remoteTree.registerIsland("IslandB", "alt", () -> {
                builds[1]++;
                return new ExactSduiTreeView.IslandHost(islandBView, null);
            });
            byte[] remoteA = loadFixture("remote_island_a.x3rs");
            expect(bridge.deliverRemoteStream(20, 1L, remoteA) == ExactSduiBridge.OK, "deliver remote A");
            expect(remoteTree.refreshFromBridge(), "render remote A #1");
            expect(builds[0] == 1, "IslandA built once");
            expect(collectViews(remoteTree).contains(islandAView), "IslandA mounted");
            expect(bridge.deliverRemoteStream(20, 2L, remoteA) == ExactSduiBridge.OK, "re-deliver remote A");
            expect(remoteTree.refreshFromBridge(), "render remote A #2");
            expect(builds[0] == 1, "IslandA preserved across refresh");
            expect(collectViews(remoteTree).contains(islandAView), "IslandA exact instance preserved");

            byte[] remoteB = loadFixture("remote_island_b.x3rs");
            expect(bridge.deliverRemoteStream(20, 3L, remoteB) == ExactSduiBridge.OK, "deliver remote B");
            expect(remoteTree.refreshFromBridge(), "render remote B");
            expect(builds[1] == 1, "IslandB built once");
            List<View> remoteBViews = collectViews(remoteTree);
            expect(remoteBViews.contains(islandBView), "IslandB mounted after swap");
            expect(!remoteBViews.contains(islandAView), "IslandA detached after swap");

            // 4. Native SDV1 `<math>` and `<diagram>` vector + positioned TextView rendering!
            byte[] mathDiag = loadFixture("widget_math_diag.x3wd");
            expect(
                bridge.mountSandboxedWidget(30, 300L, 0x3300L, mathDiag, "fb") == ExactSduiBridge.OK,
                "mount math+diagram widget"
            );
            ExactSduiTreeView stemTree = new ExactSduiTreeView(
                this, ExactSduiTreeView.Profile.SANDBOXED, bridge, 30
            );
            stemTree.setLeafVectorHostFactory(leafFactory);
            expect(stemTree.refreshFromBridge(), "render math+diagram widget");
            stemTree.measure(
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1800, View.MeasureSpec.AT_MOST)
            );
            stemTree.layout(0, 0, stemTree.getMeasuredWidth(), stemTree.getMeasuredHeight());
            View mathLeaf = null;
            View diagLeaf = null;
            for (View v : collectViews(stemTree)) {
                CharSequence cd = v.getContentDescription();
                if ("sdui-leaf-math".equals(cd)) mathLeaf = v;
                if ("sdui-leaf-diagram".equals(cd)) diagLeaf = v;
            }
            expect(mathLeaf != null, "expected sdui-leaf-math view");
            expect(diagLeaf != null, "expected sdui-leaf-diagram view");
            boolean mathHasVec = false;
            for (View v : collectViews(mathLeaf)) {
                if (v instanceof VectorChartView) mathHasVec = true;
            }
            expect(mathHasVec, "math leaf must mount VectorChartView");
            List<String> mathTexts = collectTexts(mathLeaf);
            boolean hasB = false;
            boolean has4 = false;
            for (String s : mathTexts) {
                if (s.contains("b")) hasB = true;
                if (s.contains("4")) has4 = true;
            }
            expect(hasB && has4, "math leaf missing runs: " + mathTexts);

            boolean diagHasVec = false;
            for (View v : collectViews(diagLeaf)) {
                if (v instanceof VectorChartView) diagHasVec = true;
            }
            expect(diagHasVec, "diagram leaf must mount VectorChartView");
            List<String> diagTexts = collectTexts(diagLeaf);
            expect(diagTexts.contains("Start"), "diagram missing Start: " + diagTexts);
            expect(diagTexts.contains("End"), "diagram missing End: " + diagTexts);
            expect(diagTexts.contains("next"), "diagram missing next: " + diagTexts);

            // 5. Security & fail-closed guards: profile mismatch, reserved tag, >512 ceiling.
            byte[] widgetPrj1 = bridge.copyArenaProjectedSceneBin(10, 0);
            expect(widgetPrj1 != null, "widget PRJ1 available");
            expect(!remoteTree.renderProjectedSceneBin(widgetPrj1), "firstParty must refuse sandboxed PRJ1");
            boolean hasMismatchBanner = false;
            for (String s : collectTexts(remoteTree)) {
                if (s.contains("Profile mismatch refused")) hasMismatchBanner = true;
            }
            expect(hasMismatchBanner, "expected Profile mismatch refused banner");
            expect(!widgetTree.renderProjectedSceneBin(loadFixture("bad_reserved_tag.prj1")), "refuse tag 10");
            expect(!widgetTree.renderProjectedSceneBin(loadFixture("bad_513_nodes.prj1")), "refuse 513 nodes");

            // 6. Repeat detach + re-attach safety across parent cards (4 visits, zero IllegalStateException).
            for (int visit = 0; visit < 4; visit++) {
                LinearLayout card = new LinearLayout(this);
                if (widgetTree.getParent() instanceof ViewGroup) {
                    ((ViewGroup) widgetTree.getParent()).removeView(widgetTree);
                }
                card.addView(widgetTree);
                expect(widgetTree.refreshFromBridge(), "re-attach visit #" + visit);
            }

            expect(bridge.unmountArena(10) == ExactSduiBridge.OK, "unmount 10");
            expect(bridge.unmountArena(20) == ExactSduiBridge.OK, "unmount 20");
            expect(bridge.unmountArena(30) == ExactSduiBridge.OK, "unmount 30");
        } finally {
            bridge.close();
        }
    }
}
