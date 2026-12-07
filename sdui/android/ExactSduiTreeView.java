// Single canonical profile-split, keyed, 120 Hz Android View renderer for Exact SDUI
// (`LLP 1219.002` D2, `LLP 1220.000` D1 & D5).
//
// Consumes compact binary `PRJ1` full and changed-node delta payloads directly from
// `ExactSduiBridge.copyArenaProjectedSceneBin` with zero JSON parsing on the hot path.
// Callable natively from both Kotlin and Java Android hosts with zero Kotlin stdlib dependency.
package dev.exact.sdui;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.Editable;
import android.text.TextWatcher;
import android.util.SparseArray;
import android.util.SparseBooleanArray;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.Switch;
import android.widget.TextView;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

public final class ExactSduiTreeView extends LinearLayout {
    public static final int MAX_NODES = 512;

    public enum Profile {
        FIRST_PARTY("first_party", 1, 32),
        SANDBOXED("sandboxed", 2, 16);

        public final String wireName;
        public final int prj1Code;
        public final int maxDepth;

        Profile(String wireName, int prj1Code, int maxDepth) {
            this.wireName = wireName;
            this.prj1Code = prj1Code;
            this.maxDepth = maxDepth;
        }
    }

    public static final class IslandHost {
        public final View rootView;
        public final LinearLayout slotContainer;

        public IslandHost(View rootView, LinearLayout slotContainer) {
            this.rootView = rootView;
            this.slotContainer = slotContainer;
        }
    }

    public interface IslandBuilder {
        IslandHost build();
    }

    public interface ChartHost {
        View getView();

        void setVectorWire(byte[] wire);
    }

    public interface ChartHostFactory {
        ChartHost create(Context context);
    }

    public interface ServerActionListener {
        void onServerAction(String name, Button button);
    }

    public interface ArtifactListener {
        void onOpenArtifact(int nodeIdx);
    }

    private interface ButtonAction {
        void run(Button button);
    }

    private interface IntConsumer {
        void accept(int value);
    }

    private interface BoolConsumer {
        void accept(boolean value);
    }

    private interface StringConsumer {
        void accept(String value);
    }

    private static final class ProjectedNode {
        int nodeIdx;
        int parentIdx; // -1 = root
        String tag;
        int style;
        String text;
        String label;
        String value;
        boolean hasNumberValue;
        double numberValue;
        boolean hasBoolValue;
        boolean boolValue;
        String placeholder;
        boolean hasBoundCell;
        int boundCell;
        boolean hasRange;
        double min;
        double max;
        double step;
        String islandComponent;
        String islandSlot;
        boolean hasChart;
        int chartIndex;
        boolean isServerAction;
        String serverActionName;
    }

    private static final class DecodedPrj1 {
        boolean isDelta;
        String profile;
        String skeletonId;
        int revision;
        List<ProjectedNode> nodes;
    }

    private final Profile profile;
    private final ExactSduiBridge bridge;
    private final int arenaId;

    private final SparseArray<View> viewsByNode = new SparseArray<>();
    private final SparseArray<String> tagsByNode = new SparseArray<>();
    private final SparseArray<int[]> childOrderByParent = new SparseArray<>();
    private final SparseBooleanArray trackingSliders = new SparseBooleanArray();
    private final Map<String, IslandBuilder> islandBuilders = new HashMap<>();
    private final Map<String, IslandHost> islandInstances = new HashMap<>();
    private final SparseArray<ButtonAction> buttonHandlers = new SparseArray<>();
    private final SparseArray<IntConsumer> sliderHandlers = new SparseArray<>();
    private final SparseArray<BoolConsumer> switchHandlers = new SparseArray<>();
    private final SparseArray<StringConsumer> inputHandlers = new SparseArray<>();
    private boolean updatingControl = false;
    private String skeletonId = "";
    private int lastRevision = 0;
    private ServerActionListener serverActionListener;
    private ArtifactListener artifactListener;
    private ChartHostFactory chartHostFactory;

    public ExactSduiTreeView(Context context, Profile profile, ExactSduiBridge bridge, int arenaId) {
        super(context);
        this.profile = profile;
        this.bridge = bridge;
        this.arenaId = arenaId;
        setOrientation(VERTICAL);
    }

    public String getSkeletonId() {
        return skeletonId;
    }

    public int getLastRevision() {
        return lastRevision;
    }

    public void setServerActionListener(ServerActionListener listener) {
        this.serverActionListener = listener;
    }

    public void setArtifactListener(ArtifactListener listener) {
        this.artifactListener = listener;
    }

    public void setChartHostFactory(ChartHostFactory factory) {
        this.chartHostFactory = factory;
    }

    public void registerIsland(String component, String slot, IslandBuilder builder) {
        if (profile != Profile.FIRST_PARTY) return;
        islandBuilders.put(component + ":" + slot, builder);
    }

    /** Pull the latest compact binary PRJ1 full/delta projection for `arenaId` (0 JSON parsing). */
    public boolean refreshFromBridge() {
        int since = skeletonId.isEmpty() ? 0 : lastRevision;
        byte[] bin = bridge.copyArenaProjectedSceneBin(arenaId, since);
        return bin != null && renderProjectedSceneBin(bin);
    }

    /** Decode and reconcile a compact binary PRJ1 payload (`Full` or `Delta`). */
    public boolean renderProjectedSceneBin(byte[] bytes) {
        DecodedPrj1 decoded = decodePrj1(bytes);
        if (decoded == null) {
            showFallback("Malformed PRJ1 binary scene payload refused.");
            return false;
        }
        if (!profile.wireName.equals(decoded.profile)) {
            showFallback(
                "Profile mismatch refused: expected " + profile.wireName + ", got " + decoded.profile
            );
            return false;
        }
        if (decoded.nodes.size() > MAX_NODES) {
            showFallback("Node budget exceeded (" + decoded.nodes.size() + " > " + MAX_NODES + ").");
            return false;
        }

        if (decoded.isDelta) {
            if (skeletonId.isEmpty() || !skeletonId.equals(decoded.skeletonId)) {
                lastRevision = 0;
                byte[] full = bridge.copyArenaProjectedSceneBin(arenaId, 0);
                return full != null && renderProjectedSceneBin(full);
            }
            for (ProjectedNode n : decoded.nodes) {
                if (profile == Profile.SANDBOXED
                    && (n.isServerAction || n.islandComponent != null || "component-island".equals(n.tag))) {
                    showFallback("Sandboxed widget attempted privileged FirstParty construct (" + n.tag + ").");
                    return false;
                }
                View existing = viewsByNode.get(n.nodeIdx);
                if (existing == null || !n.tag.equals(tagsByNode.get(n.nodeIdx))) {
                    lastRevision = 0;
                    byte[] full = bridge.copyArenaProjectedSceneBin(arenaId, 0);
                    return full != null && renderProjectedSceneBin(full);
                }
                updateView(existing, n);
            }
            lastRevision = decoded.revision;
            return true;
        }

        SparseArray<ProjectedNode> byIdx = new SparseArray<>(decoded.nodes.size());
        for (ProjectedNode n : decoded.nodes) {
            if (profile == Profile.SANDBOXED
                && (n.isServerAction || n.islandComponent != null || "component-island".equals(n.tag))) {
                showFallback("Sandboxed widget attempted privileged FirstParty construct (" + n.tag + ").");
                return false;
            }
            byIdx.put(n.nodeIdx, n);
        }
        for (ProjectedNode n : decoded.nodes) {
            int depth = 0;
            Set<Integer> visited = new HashSet<>();
            visited.add(n.nodeIdx);
            int cur = n.parentIdx;
            while (cur >= 0) {
                depth += 1;
                if (depth > profile.maxDepth || !visited.add(cur)) {
                    showFallback("Tree depth/cycle limit exceeded (max " + profile.maxDepth + ").");
                    return false;
                }
                ProjectedNode p = byIdx.get(cur);
                if (p == null) break;
                cur = p.parentIdx;
            }
        }

        skeletonId = decoded.skeletonId;
        lastRevision = decoded.revision;

        Set<Integer> live = new HashSet<>(decoded.nodes.size());
        for (ProjectedNode n : decoded.nodes) live.add(n.nodeIdx);
        for (int i = viewsByNode.size() - 1; i >= 0; i--) {
            int id = viewsByNode.keyAt(i);
            if (!live.contains(id)) {
                View old = viewsByNode.valueAt(i);
                if (old.getParent() instanceof ViewGroup) {
                    ((ViewGroup) old.getParent()).removeView(old);
                }
                viewsByNode.removeAt(i);
                tagsByNode.remove(id);
                buttonHandlers.remove(id);
                sliderHandlers.remove(id);
                switchHandlers.remove(id);
                inputHandlers.remove(id);
            }
        }

        SparseArray<List<Integer>> childrenByParent = new SparseArray<>();
        for (ProjectedNode n : decoded.nodes) {
            View v = obtainView(n);
            updateView(v, n);
            List<Integer> list = childrenByParent.get(n.parentIdx);
            if (list == null) {
                list = new ArrayList<>();
                childrenByParent.put(n.parentIdx, list);
            }
            list.add(n.nodeIdx);
        }

        reconcileChildren(-1, this, childrenByParent.get(-1));
        for (ProjectedNode n : decoded.nodes) {
            LinearLayout container = childContainer(n);
            if (container != null) {
                reconcileChildren(n.nodeIdx, container, childrenByParent.get(n.nodeIdx));
            }
        }
        return true;
    }

    private void showFallback(String message) {
        lastRevision = 0;
        removeAllViews();
        viewsByNode.clear();
        tagsByNode.clear();
        childOrderByParent.clear();
        TextView tv = new TextView(getContext());
        tv.setTextColor(0xFFDC2626);
        tv.setText(message);
        addView(tv);
    }

    private LinearLayout childContainer(ProjectedNode node) {
        if ("component-island".equals(node.tag) && node.islandComponent != null) {
            IslandHost host = islandInstances.get(node.islandComponent + ":" + node.islandSlot);
            return host != null ? host.slotContainer : null;
        }
        View v = viewsByNode.get(node.nodeIdx);
        return (v instanceof LinearLayout) ? (LinearLayout) v : null;
    }

    private void reconcileChildren(int parentKey, LinearLayout container, List<Integer> childIds) {
        int n = childIds == null ? 0 : childIds.size();
        int[] next = new int[n];
        for (int i = 0; i < n; i++) next[i] = childIds.get(i);
        int[] prev = childOrderByParent.get(parentKey);
        if (prev != null && Arrays.equals(prev, next)) return;
        childOrderByParent.put(parentKey, next);
        container.removeAllViews();
        int marginPx = dp(6);
        for (int cid : next) {
            View child = viewsByNode.get(cid);
            if (child == null) continue;
            if (child.getParent() instanceof ViewGroup) {
                ((ViewGroup) child.getParent()).removeView(child);
            }
            LayoutParams lp = container.getOrientation() == HORIZONTAL
                ? new LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f)
                : new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
            lp.setMargins(0, marginPx, marginPx, marginPx);
            container.addView(child, lp);
        }
    }

    private View obtainView(ProjectedNode node) {
        final int idx = node.nodeIdx;
        String tag = node.tag;
        View existing = viewsByNode.get(idx);
        if (existing != null && tag.equals(tagsByNode.get(idx))) return existing;
        if (existing != null && existing.getParent() instanceof ViewGroup) {
            ((ViewGroup) existing.getParent()).removeView(existing);
        }

        View v;
        if ("column".equals(tag) || "card".equals(tag) || "grid".equals(tag)) {
            LinearLayout col = new LinearLayout(getContext());
            col.setOrientation(VERTICAL);
            v = col;
        } else if ("row".equals(tag)) {
            LinearLayout row = new LinearLayout(getContext());
            row.setOrientation(HORIZONTAL);
            v = row;
        } else if ("button".equals(tag)) {
            final Button btn = new Button(getContext());
            btn.setAllCaps(false);
            btn.setOnClickListener(view -> {
                ButtonAction act = buttonHandlers.get(idx);
                if (act != null) act.run(btn);
            });
            v = btn;
        } else if ("slider".equals(tag)) {
            SeekBar sb = new SeekBar(getContext());
            sb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                @Override
                public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                    if (fromUser && !updatingControl) {
                        IntConsumer fn = sliderHandlers.get(idx);
                        if (fn != null) fn.accept(progress);
                    }
                }

                @Override
                public void onStartTrackingTouch(SeekBar seekBar) {
                    trackingSliders.put(idx, true);
                }

                @Override
                public void onStopTrackingTouch(SeekBar seekBar) {
                    trackingSliders.put(idx, false);
                }
            });
            v = sb;
        } else if ("switch".equals(tag)) {
            Switch sw = new Switch(getContext());
            sw.setOnCheckedChangeListener((btn, checked) -> {
                if (!updatingControl) {
                    BoolConsumer fn = switchHandlers.get(idx);
                    if (fn != null) fn.accept(checked);
                }
            });
            v = sw;
        } else if ("input".equals(tag)) {
            EditText et = new EditText(getContext());
            et.addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int st, int c, int a) {}
                @Override public void onTextChanged(CharSequence s, int st, int b, int c) {}
                @Override
                public void afterTextChanged(Editable s) {
                    if (!updatingControl) {
                        StringConsumer fn = inputHandlers.get(idx);
                        if (fn != null) fn.accept(s == null ? "" : s.toString());
                    }
                }
            });
            v = et;
        } else if ("chart".equals(tag)) {
            if (chartHostFactory != null) {
                ChartHost chartHost = chartHostFactory.create(getContext());
                View chartView = chartHost.getView();
                chartView.setTag(chartHost);
                v = chartView;
            } else {
                TextView fallback = new TextView(getContext());
                fallback.setText("Chart");
                v = fallback;
            }
        } else if ("preview-card".equals(tag)) {
            Button btn = new Button(getContext());
            btn.setOnClickListener(view -> {
                if (artifactListener != null) artifactListener.onOpenArtifact(idx);
            });
            v = btn;
        } else if ("component-island".equals(tag)) {
            if (profile == Profile.FIRST_PARTY && node.islandComponent != null) {
                String key = node.islandComponent + ":" + node.islandSlot;
                IslandHost inst = islandInstances.get(key);
                if (inst == null) {
                    IslandBuilder builder = islandBuilders.get(key);
                    if (builder != null) {
                        inst = builder.build();
                        islandInstances.put(key, inst);
                    }
                }
                if (inst != null) {
                    v = inst.rootView;
                } else {
                    LinearLayout fallback = new LinearLayout(getContext());
                    fallback.setOrientation(VERTICAL);
                    v = fallback;
                }
            } else {
                v = new View(getContext());
            }
        } else {
            TextView tv = new TextView(getContext());
            tv.setTextColor(0xFF0F172A);
            v = tv;
        }
        viewsByNode.put(idx, v);
        tagsByNode.put(idx, tag);
        return v;
    }

    private void updateView(View v, ProjectedNode node) {
        final int idx = node.nodeIdx;
        String tag = node.tag;
        if ("text".equals(tag) || "kpi".equals(tag) || "deferred-slot".equals(tag)) {
            if (!(v instanceof TextView)) return;
            TextView tv = (TextView) v;
            String lbl = node.label != null ? node.label : "";
            String body = node.text != null ? node.text : (node.value != null ? node.value : "");
            String full = ("kpi".equals(tag) && !lbl.isEmpty() && !body.isEmpty())
                ? (lbl + ": " + body)
                : (!body.isEmpty() ? body : lbl);
            if (!full.equals(tv.getText().toString())) tv.setText(full);
            applyStyle(node.style, tv, tv);
        } else if ("button".equals(tag)) {
            if (!(v instanceof Button)) return;
            Button btn = (Button) v;
            String label = node.label != null ? node.label : (node.text != null ? node.text : "Action");
            if (!label.equals(btn.getText().toString())) btn.setText(label);
            if (profile == Profile.FIRST_PARTY && node.isServerAction && node.serverActionName != null) {
                final String actName = node.serverActionName;
                buttonHandlers.put(idx, b -> {
                    if (serverActionListener != null) serverActionListener.onServerAction(actName, b);
                });
            } else if (profile == Profile.SANDBOXED) {
                buttonHandlers.put(idx, b -> {
                    bridge.pressWidgetNode(arenaId, idx, true);
                    refreshFromBridge();
                });
            }
        } else if ("slider".equals(tag)) {
            if (!(v instanceof SeekBar)) return;
            SeekBar sb = (SeekBar) v;
            final double minV = node.hasRange ? node.min : 0.0;
            final double maxV = node.hasRange ? node.max : 100.0;
            final double step = (node.hasRange && node.step > 0.0) ? node.step : 1.0;
            int steps = Math.max(1, (int) Math.round((maxV - minV) / step));
            updatingControl = true;
            if (sb.getMax() != steps) sb.setMax(steps);
            if (!trackingSliders.get(idx, false) && node.hasNumberValue) {
                int prog = (int) Math.round((node.numberValue - minV) / step);
                sb.setProgress(Math.max(0, Math.min(steps, prog)));
            }
            updatingControl = false;
            if (profile == Profile.SANDBOXED && node.hasBoundCell) {
                final int cell = node.boundCell;
                sliderHandlers.put(idx, prog -> {
                    bridge.setWidgetNumberCell(arenaId, cell, minV + prog * step);
                    refreshFromBridge();
                });
            }
        } else if ("switch".equals(tag)) {
            if (!(v instanceof Switch)) return;
            Switch sw = (Switch) v;
            sw.setText(node.label != null ? node.label : (node.text != null ? node.text : ""));
            if (node.hasBoolValue) {
                updatingControl = true;
                sw.setChecked(node.boolValue);
                updatingControl = false;
            }
            if (profile == Profile.SANDBOXED && node.hasBoundCell) {
                final int cell = node.boundCell;
                switchHandlers.put(idx, checked -> {
                    bridge.setWidgetBoolCell(arenaId, cell, checked);
                    refreshFromBridge();
                });
            }
        } else if ("input".equals(tag)) {
            if (!(v instanceof EditText)) return;
            EditText et = (EditText) v;
            et.setHint(node.placeholder != null ? node.placeholder : (node.label != null ? node.label : ""));
            if (!et.hasFocus() && node.value != null) {
                if (!node.value.equals(et.getText().toString())) {
                    updatingControl = true;
                    et.setText(node.value);
                    updatingControl = false;
                }
            }
            if (profile == Profile.SANDBOXED && node.hasBoundCell) {
                final int cell = node.boundCell;
                inputHandlers.put(idx, txt -> {
                    bridge.setWidgetStringCell(arenaId, cell, txt);
                    refreshFromBridge();
                });
            }
        } else if ("chart".equals(tag)) {
            if (v.getTag() instanceof ChartHost) {
                ChartHost chart = (ChartHost) v.getTag();
                byte[] wire = bridge.lowerChartVectorWire(arenaId, node.hasChart ? node.chartIndex : 0, 360f, 200f);
                chart.setVectorWire(wire);
            }
        } else {
            applyStyle(node.style, v, null);
        }
    }

    private void applyStyle(int word, View view, TextView tv) {
        if (word == 0) return;
        int surface = word & 0xF;
        int tone = (word >>> 4) & 0xF;
        int emphasis = (word >>> 8) & 0xF;
        int padding = (word >>> 12) & 0xF;
        int[] spaces = new int[] { 0, 4, 8, 12, 16, 24 };
        if (surface > 0) {
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(dp(10));
            int fill;
            switch (surface) {
                case 1: case 7: fill = 0xFFF8FAFC; break;
                case 2: fill = 0xFFF1F5F9; break;
                case 3: fill = 0xFFEFF6FF; break;
                case 4: fill = 0xFFFEF2F2; break;
                case 5: fill = 0xFFF0FDF4; break;
                default: fill = Color.TRANSPARENT; break;
            }
            bg.setColor(fill);
            if (surface == 1 || surface == 6 || surface == 7) {
                bg.setStroke(Math.max(1, dp(1)), 0xFFCBD5E1);
            }
            view.setBackground(bg);
        }
        if (padding > 0 && padding < spaces.length) {
            int px = dp(spaces[padding]);
            view.setPadding(px, px, px, px);
        }
        if (tv != null) {
            switch (tone) {
                case 1: tv.setTextColor(0xFF64748B); break;
                case 2: tv.setTextColor(0xFF2563EB); break;
                case 3: tv.setTextColor(0xFF15803D); break;
                case 4: tv.setTextColor(0xFFB45309); break;
                case 5: tv.setTextColor(0xFFDC2626); break;
                case 6: tv.setTextColor(Color.WHITE); break;
                default: tv.setTextColor(0xFF0F172A); break;
            }
            switch (emphasis) {
                case 1: tv.setTextSize(19f); tv.setTypeface(null, Typeface.BOLD); break;
                case 2: tv.setTextSize(15f); tv.setTypeface(null, Typeface.BOLD); break;
                case 3: tv.setTextSize(12f); tv.setTypeface(null, Typeface.NORMAL); break;
                case 4: tv.setTextSize(22f); tv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD); break;
                case 5: tv.setTextSize(13f); tv.setTypeface(Typeface.MONOSPACE, Typeface.NORMAL); break;
                case 6: tv.setTextSize(14f); tv.setTypeface(null, Typeface.BOLD); break;
                default: tv.setTextSize(14f); tv.setTypeface(null, Typeface.NORMAL); break;
            }
        }
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private static DecodedPrj1 decodePrj1(byte[] bytes) {
        if (bytes == null || bytes.length < 25) return null;
        if (bytes[0] != 'P' || bytes[1] != 'R' || bytes[2] != 'J' || bytes[3] != '1') return null;
        if ((bytes[4] & 0xFF) != 1) return null;
        int kind = bytes[5] & 0xFF;
        if (kind != 1 && kind != 2) return null;
        int prof = bytes[6] & 0xFF;
        String profileStr = prof == 1 ? "first_party" : (prof == 2 ? "sandboxed" : null);
        if (profileStr == null) return null;

        ByteBuffer bb = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);
        bb.position(7);
        bb.getInt(); // arena_id
        long skelId = bb.getLong();
        int revision = bb.getInt();
        int count = bb.getShort() & 0xFFFF;
        if (count > MAX_NODES) return null;

        List<ProjectedNode> nodes = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            if (bb.remaining() < 17) return null;
            ProjectedNode n = new ProjectedNode();
            n.nodeIdx = bb.getShort() & 0xFFFF;
            int rawParent = bb.getShort() & 0xFFFF;
            n.parentIdx = rawParent == 0xFFFF ? -1 : rawParent;
            bb.getInt(); // slot_id
            int kindTag = bb.get() & 0xFF;
            n.tag = tagForKind(kindTag);
            if (n.tag == null) return null;
            n.style = bb.getInt();
            int flags = bb.getInt();
            if ((flags & ~((1 << 13) - 1)) != 0) return null;

            if ((flags & (1 << 0)) != 0) {
                n.text = readStr(bb);
                if (n.text == null) return null;
            }
            if ((flags & (1 << 1)) != 0) {
                n.label = readStr(bb);
                if (n.label == null) return null;
            }
            if ((flags & (1 << 2)) != 0) {
                n.value = readStr(bb);
                if (n.value == null) return null;
            }
            if ((flags & (1 << 3)) != 0) {
                if (bb.remaining() < 8) return null;
                n.hasNumberValue = true;
                n.numberValue = bb.getDouble();
            }
            if ((flags & (1 << 4)) != 0) {
                if (bb.remaining() < 1) return null;
                n.hasBoolValue = true;
                n.boolValue = (bb.get() & 0xFF) != 0;
            }
            if ((flags & (1 << 5)) != 0) {
                n.placeholder = readStr(bb);
                if (n.placeholder == null) return null;
            }
            if ((flags & (1 << 6)) != 0) {
                if (readStr(bb) == null) return null; // ariaLabel
            }
            if ((flags & (1 << 7)) != 0) {
                if (bb.remaining() < 2) return null;
                n.hasBoundCell = true;
                n.boundCell = bb.getShort() & 0xFFFF;
            }
            if ((flags & (1 << 8)) != 0) {
                if (bb.remaining() < 24) return null;
                n.hasRange = true;
                n.min = bb.getDouble();
                n.max = bb.getDouble();
                n.step = bb.getDouble();
            }
            if ((flags & (1 << 9)) != 0) {
                n.islandComponent = readStr(bb);
                n.islandSlot = readStr(bb);
                if (n.islandComponent == null || n.islandSlot == null) return null;
            }
            if ((flags & (1 << 10)) != 0) {
                if (bb.remaining() < 7) return null;
                bb.get(); // mark
                bb.getShort(); // series_idx
                n.hasChart = true;
                n.chartIndex = bb.getInt();
            }
            if ((flags & (1 << 11)) != 0) {
                if (bb.remaining() < 2) return null;
                bb.getShort(); // assignments
                if (readStr(bb) == null) return null; // emit
            } else if ((flags & (1 << 12)) != 0) {
                n.isServerAction = true;
                n.serverActionName = readStr(bb);
                if (n.serverActionName == null) return null;
            }
            nodes.add(n);
        }
        if (bb.hasRemaining()) return null;

        DecodedPrj1 out = new DecodedPrj1();
        out.isDelta = kind == 2;
        out.profile = profileStr;
        out.skeletonId = Long.toUnsignedString(skelId);
        out.revision = revision;
        out.nodes = nodes;
        return out;
    }

    private static String readStr(ByteBuffer bb) {
        if (bb.remaining() < 2) return null;
        int len = bb.getShort() & 0xFFFF;
        if (bb.remaining() < len) return null;
        byte[] buf = new byte[len];
        bb.get(buf);
        return new String(buf, StandardCharsets.UTF_8);
    }

    private static String tagForKind(int kind) {
        switch (kind) {
            case 0: return "column";
            case 1: return "row";
            case 2: return "card";
            case 3: return "grid";
            case 4: return "text";
            case 5: return "kpi";
            case 6: return "button";
            case 7: return "slider";
            case 8: return "switch";
            case 9: return "input";
            case 10: return "select";
            case 11: return "tabs";
            case 12: return "table";
            case 13: return "each";
            case 14: return "chart";
            case 15: return "math";
            case 16: return "diagram";
            case 17: return "preview-card";
            case 128: return "component-island";
            case 129: return "deferred-slot";
            default: return null;
        }
    }
}
