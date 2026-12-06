package dev.exact.core;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.res.Configuration;
import android.content.res.TypedArray;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.RenderNode;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.EdgeEffect;
import android.widget.FrameLayout;
import android.widget.OverScroller;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Greenfield Java-8 Android HWUI {@link RenderNode} applier running directly on {@code engine/core}
 * scene revisions (LLP 1210.000 D3/D4, {@code scene/tables/scene.json} {@code "android"} host).
 *
 * <p>Key invariants:
 * <ul>
 *   <li>Zero Kotlin runtime tax (Java 8 bytecode compiled with {@code javac --release 8}).</li>
 *   <li>Zero mutable static state (P12): every retained node, {@link RenderNode} pool, scroller,
 *       and control registry hangs off the per-session {@code ExactApplier} instance.</li>
 *   <li>Honors {@code layout.positioned-paint-order} ({@code PaintOrder} rank/isolation) and
 *       {@code host.shadow-scene} ordered shadow layers directly from scene buffers.</li>
 *   <li>Quiet fling physics via {@link OverScroller} + {@link EdgeEffect} advance strictly on the
 *       UI/HWUI thread with zero {@link ExactJni#sessionPostInput} wake.</li>
 * </ul>
 */
public final class ExactApplier {
    // Generated scene array ids (exact_scene::Array).
    public static final int ARRAY_HEADER = -1;
    public static final int ARRAY_NODES = 0;
    public static final int ARRAY_TEXTS = 1;
    public static final int ARRAY_LABELS = 2;
    public static final int ARRAY_ROLES = 3;
    public static final int ARRAY_FONTS = 4;
    public static final int ARRAY_ENTRIES = 6;
    public static final int ARRAY_PAINTS = 8;
    public static final int ARRAY_STACKING = 9;
    public static final int ARRAY_COLOURS = 10;
    public static final int ARRAY_CLIPS = 11;
    public static final int ARRAY_CHILDREN = 14;
    public static final int ARRAY_REMOVALS = 15;
    public static final int ARRAY_UTF8 = 16;

    // exact_scene::Table id for Node removals.
    public static final int TABLE_NODE = 0;

    // exact_scene::Kind ids matching scene/tables/scene.json.
    public static final int KIND_BOX = 0;
    public static final int KIND_TEXT = 1;
    public static final int KIND_PRESSABLE = 2;
    public static final int KIND_BUTTON = 3;
    public static final int KIND_FIELD = 4;
    public static final int KIND_SCROLL = 5;
    public static final int KIND_WEBVIEW = 20;

    // exact_scene::Tier for the "android" host in scene/tables/scene.json.
    public static final int TIER_NOTHING = 0;
    public static final int TIER_LAYER = 1;
    public static final int TIER_VIEW = 2;

    // exact_scene::flag bits.
    public static final int FLAG_PRESSABLE = 1 << 0;
    public static final int FLAG_EDITABLE = 1 << 1;
    public static final int FLAG_FOCUSABLE = 1 << 2;
    public static final int FLAG_SCROLLS = 1 << 3;
    public static final int FLAG_DISABLED = 1 << 4;
    public static final int FLAG_FIELD_READONLY = 1 << 9;

    // #[repr(C)] record sizes matching exact_scene generated structs.
    public static final int HEADER_BYTES = 44;
    public static final int NODE_BYTES = 40;
    public static final int TEXT_BYTES = 12;
    public static final int LABEL_BYTES = 12;
    public static final int AUTHORED_BYTES = 16;
    public static final int FONT_BYTES = 8;
    public static final int ENTRY_BYTES = 40;
    public static final int PAINT_BYTES = 92;
    public static final int PAINT_ORDER_BYTES = 24;
    public static final int TEXT_COLOUR_BYTES = 12;
    public static final int CLIP_RECT_BYTES = 20;
    public static final int REMOVAL_BYTES = 16;
    public static final int SHADOW_BYTES = 36;

    private static final int MAX_POOLED_RENDER_NODES = 64;
    private static final int PALETTE_LENGTH = 24;

    /** Ordered box-shadow layer matching {@code host.shadow-scene}. */
    public static final class ShadowLayer {
        public final int layer;
        public final float offsetX;
        public final float offsetY;
        public final float blur;
        public final float spread;
        public final int lightArgb;
        public final int darkArgb;
        public final boolean inset;

        public ShadowLayer(
                int layer,
                float offsetX,
                float offsetY,
                float blur,
                float spread,
                int lightArgb,
                int darkArgb,
                boolean inset) {
            this.layer = layer;
            this.offsetX = offsetX;
            this.offsetY = offsetY;
            this.blur = blur;
            this.spread = spread;
            this.lightArgb = lightArgb;
            this.darkArgb = darkArgb;
            this.inset = inset;
        }
    }

    /** Per-node retained scene state and HWUI {@link RenderNode} backing. */
    public static final class SceneNode {
        public final int nodeId;
        public int generation;
        public int kind;
        public int flags;
        public float x;
        public float y;
        public float width;
        public float height;
        public final List<Integer> children = new ArrayList<Integer>();
        public String text = "";
        public String label = "";
        public int role = ExactControls.ROLE_NONE;
        public int stateBits;
        public int valueMillionths;
        public float fontSize = 16.0f;
        public int backgroundLight;
        public int backgroundDark;
        public float borderTop;
        public int borderTopLight;
        public int borderTopDark;
        public float radiusTopLeft;
        public int textColorLight;
        public int textColorDark;
        public boolean hasClip;
        public float clipX;
        public float clipY;
        public float clipWidth;
        public float clipHeight;
        public long paintRank;
        public boolean isolatedStacking;
        public int paintOrderIndex;
        public final List<ShadowLayer> shadows = new ArrayList<ShadowLayer>();
        public RenderNode renderNode;

        SceneNode(int nodeId) {
            this.nodeId = nodeId;
        }
    }

    /**
     * Per-scroll-container native physics ({@link OverScroller} + {@link EdgeEffect}).
     * Quiet fling frames update HWUI {@link RenderNode} translation directly without waking
     * {@code engine/core}.
     */
    public static final class ScrollController {
        public final OverScroller scroller;
        public final EdgeEffect topEdge;
        public final EdgeEffect bottomEdge;
        public int scrollX;
        public int scrollY;
        public int maxScrollY;
        public long quietFramesAdvanced;

        ScrollController(Context context) {
            this.scroller = new OverScroller(context);
            this.topEdge = new EdgeEffect(context);
            this.bottomEdge = new EdgeEffect(context);
        }

        public void startFling(int velocityX, int velocityY, int maxY) {
            this.maxScrollY = Math.max(0, maxY);
            scroller.fling(scrollX, scrollY, velocityX, velocityY, 0, 0, 0, this.maxScrollY);
        }

        public boolean advanceQuietFrame(RenderNode contentNode) {
            if (!scroller.computeScrollOffset()) {
                return false;
            }
            int nextX = scroller.getCurrX();
            int nextY = scroller.getCurrY();
            if (nextY <= 0 && scrollY > 0) {
                topEdge.onAbsorb((int) scroller.getCurrVelocity());
            } else if (nextY >= maxScrollY && scrollY < maxScrollY) {
                bottomEdge.onAbsorb((int) scroller.getCurrVelocity());
            }
            scrollX = nextX;
            scrollY = Math.max(0, Math.min(maxScrollY, nextY));
            quietFramesAdvanced++;
            if (contentNode != null) {
                contentNode.setTranslationX(-scrollX);
                contentNode.setTranslationY(-scrollY);
            }
            return true;
        }
    }

    /** Host view compositing the session's root HWUI {@link RenderNode} tree and native controls. */
    public static final class ExactHostView extends FrameLayout {
        private final ExactApplier applier;

        ExactHostView(Context context, ExactApplier applier) {
            super(context);
            this.applier = applier;
            setWillNotDraw(false);
        }

        @Override
        protected void dispatchDraw(Canvas canvas) {
            applier.drawTree(canvas);
            super.dispatchDraw(canvas);
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                int hit = applier.hitTestPressable(event.getX(), event.getY());
                if (hit != 0) {
                    applier.postPress(hit);
                    return true;
                }
            }
            return super.onTouchEvent(event);
        }
    }

    private final Context context;
    private final long sessionHandle;
    private final float density;
    private final ExactHostView hostView;
    private final ExactControls controls;
    private final Map<Integer, SceneNode> nodes = new HashMap<Integer, SceneNode>();
    private final List<Integer> roots = new ArrayList<Integer>();
    private final ArrayDeque<RenderNode> rowRenderNodePool =
            new ArrayDeque<RenderNode>(MAX_POOLED_RENDER_NODES);
    private final Map<Integer, ScrollController> scrollers =
            new HashMap<Integer, ScrollController>();
    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint shadowPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF scratchRect = new RectF();
    private long appliedRevision;
    private int appliedGeneration;
    private long engineWakeCount;
    private int pooledRecycles;
    private boolean darkMode;
    private final int defaultTextColor;

    public ExactApplier(Context context, long sessionHandle, float density) {
        this.context = context;
        this.sessionHandle = sessionHandle;
        this.density = density > 0.0f ? density : 1.0f;
        this.darkMode = isNightMode(context);
        this.defaultTextColor = resolveDefaultTextColor(context, this.darkMode);
        this.hostView = new ExactHostView(context, this);
        this.controls = new ExactControls(context, hostView);
        this.strokePaint.setStyle(Paint.Style.STROKE);
        this.hostView.setAccessibilityDelegate(
                controls.createAccessibilityDelegate(
                        new ExactControls.AccessibilityActionListener() {
                            @Override
                            public boolean onVirtualAction(
                                    int nodeId, int action, Bundle arguments) {
                                if (action == AccessibilityNodeInfo.ACTION_CLICK) {
                                    postPress(nodeId);
                                    return true;
                                }
                                return false;
                            }
                        }));
    }

    /**
     * Load the product's native library, boot a session from its bundled plan asset, attach the
     * HWUI {@link ExactHostView} to {@code activity}, and tear down native handles on destroy.
     */
    public static ExactApplier attach(
            final Activity activity, String libraryName, String planAsset) {
        System.loadLibrary(libraryName);
        byte[] planBytes = readAsset(activity, planAsset);
        final long appHandle =
                ExactJni.appCreate(
                        planBytes,
                        activity.getFilesDir().getAbsolutePath(),
                        activity.getCacheDir().getAbsolutePath());
        DisplayMetrics metrics = activity.getResources().getDisplayMetrics();
        float density = metrics.density > 0.0f ? metrics.density : 1.0f;
        float widthPx = metrics.widthPixels > 0 ? (float) metrics.widthPixels : 390.0f * density;
        float heightPx = metrics.heightPixels > 0 ? (float) metrics.heightPixels : 844.0f * density;
        float fontScale = activity.getResources().getConfiguration().fontScale;
        if (!(fontScale > 0.0f) || Float.isNaN(fontScale) || Float.isInfinite(fontScale)) {
            fontScale = 1.0f;
        }
        int[] palette = resolveDynamicPalette(activity);
        final Handler mainHandler = new Handler(Looper.getMainLooper());
        final ExactApplier[] holder = new ExactApplier[1];
        final boolean[] closed = new boolean[1];
        Runnable wake =
                new Runnable() {
                    @Override
                    public void run() {
                        mainHandler.post(
                                new Runnable() {
                                    @Override
                                    public void run() {
                                        if (!closed[0] && holder[0] != null) {
                                            holder[0].drainAndApply();
                                        }
                                    }
                                });
                    }
                };
        final long sessionHandle =
                ExactJni.sessionCreate(
                        appHandle, 1L, widthPx, heightPx, density, fontScale, palette, wake);
        final ExactApplier applier = new ExactApplier(activity, sessionHandle, density);
        holder[0] = applier;
        activity.setContentView(applier.getHostView());
        activity.registerActivityLifecycleCallbacks(
                new Application.ActivityLifecycleCallbacks() {
                    @Override
                    public void onActivityCreated(Activity a, Bundle savedInstanceState) {}

                    @Override
                    public void onActivityStarted(Activity a) {}

                    @Override
                    public void onActivityResumed(Activity a) {}

                    @Override
                    public void onActivityPaused(Activity a) {}

                    @Override
                    public void onActivityStopped(Activity a) {}

                    @Override
                    public void onActivitySaveInstanceState(Activity a, Bundle outState) {}

                    @Override
                    public void onActivityDestroyed(Activity a) {
                        if (a != activity || closed[0]) {
                            return;
                        }
                        closed[0] = true;
                        activity.unregisterActivityLifecycleCallbacks(this);
                        applier.destroy();
                        ExactJni.sessionDestroy(sessionHandle);
                        ExactJni.appDestroy(appHandle);
                    }
                });
        applier.drainAndApply();
        return applier;
    }

    private static byte[] readAsset(Context context, String assetName) {
        try {
            InputStream input = context.getAssets().open(assetName);
            try {
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                byte[] chunk = new byte[4096];
                int read;
                while ((read = input.read(chunk)) != -1) {
                    out.write(chunk, 0, read);
                }
                return out.toByteArray();
            } finally {
                input.close();
            }
        } catch (IOException ex) {
            throw new IllegalStateException("read bundled plan asset " + assetName, ex);
        }
    }

    public View getHostView() {
        return hostView;
    }

    public ExactControls getControls() {
        return controls;
    }

    public long getAppliedRevision() {
        return appliedRevision;
    }

    public long getEngineWakeCount() {
        return engineWakeCount;
    }

    public int getPooledRecycles() {
        return pooledRecycles;
    }

    /** Map an {@code exact_scene::Kind} to its Android host tier from {@code scene.json}. */
    public static int androidTierForKind(int kind) {
        switch (kind) {
            case KIND_BOX:
            case KIND_PRESSABLE:
            case 7: // SvgPart
            case 22: // Head
                return TIER_NOTHING;
            case KIND_FIELD:
            case 8: // Checkbox
            case 9: // Switch
            case 10: // Radio
            case 11: // Select
            case 12: // Range
            case 13: // File
            case 14: // Date
            case 15: // Time
            case 16: // DateTimeLocal
            case 18: // NativeView
            case KIND_WEBVIEW:
                return TIER_VIEW;
            default:
                return TIER_LAYER;
        }
    }

    /**
     * Resolve the 24-entry dynamic Material/system ARGB palette (API 31+ Material You tokens)
     * passed into {@link ExactJni#sessionCreate}.
     */
    public static int[] resolveDynamicPalette(Context context) {
        int[] palette = new int[PALETTE_LENGTH];
        int[] tokenIds =
                new int[] {
                    android.R.color.system_accent1_500,
                    android.R.color.system_accent1_100,
                    android.R.color.system_accent1_700,
                    android.R.color.system_accent2_500,
                    android.R.color.system_accent2_100,
                    android.R.color.system_accent2_700,
                    android.R.color.system_accent3_500,
                    android.R.color.system_accent3_100,
                    android.R.color.system_accent3_700,
                    android.R.color.system_neutral1_0,
                    android.R.color.system_neutral1_10,
                    android.R.color.system_neutral1_50,
                    android.R.color.system_neutral1_100,
                    android.R.color.system_neutral1_200,
                    android.R.color.system_neutral1_500,
                    android.R.color.system_neutral1_700,
                    android.R.color.system_neutral1_800,
                    android.R.color.system_neutral1_900,
                    android.R.color.system_neutral1_1000,
                    android.R.color.system_neutral2_50,
                    android.R.color.system_neutral2_100,
                    android.R.color.system_neutral2_200,
                    android.R.color.system_neutral2_700,
                    android.R.color.system_neutral2_900
                };
        for (int i = 0; i < PALETTE_LENGTH; i++) {
            palette[i] = context.getColor(tokenIds[i]);
        }
        return palette;
    }

    private static boolean isNightMode(Context context) {
        Configuration cfg = context.getResources().getConfiguration();
        return (cfg.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
    }

    private static int resolveDefaultTextColor(Context context, boolean darkMode) {
        int fallback = darkMode ? Color.WHITE : Color.BLACK;
        TypedArray attrs = context.obtainStyledAttributes(new int[] {android.R.attr.textColorPrimary});
        try {
            return attrs.getColor(0, fallback);
        } finally {
            attrs.recycle();
        }
    }

    /**
     * Drain one control record from {@code engine/core} and apply any lent scene revision.
     */
    public boolean drainAndApply() {
        ByteBuffer control = ExactJni.sessionDrain(sessionHandle);
        if (control == null || control.remaining() < 1) {
            return false;
        }
        control.order(ByteOrder.nativeOrder());
        byte hasLoan = control.get(0);
        if (hasLoan == 0) {
            return false;
        }
        long ticketLow = control.getLong(1);
        long ticketHigh = control.getLong(9);
        return applyRevision(ticketLow, ticketHigh);
    }

    /** Borrow direct scene tables for a lent revision, apply diffs to HWUI, and settle the loan. */
    public boolean applyRevision(long ticketLow, long ticketHigh) {
        long startNanos = System.nanoTime();
        ByteBuffer header =
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_HEADER);
        if (header == null || header.capacity() < HEADER_BYTES) {
            return false;
        }
        header.order(ByteOrder.nativeOrder());
        long revision = header.getLong(8);
        int generation = header.getInt(28);
        int whole = header.getInt(32);
        int rootCount = header.getInt(40);

        boolean ok = true;
        try {
            applyTables(ticketLow, ticketHigh, whole != 0, rootCount);
            appliedRevision = revision;
            appliedGeneration = generation;
            rebuildAccessibilitySnapshot();
            hostView.invalidate();
        } catch (RuntimeException ex) {
            ok = false;
        }
        long applyMicros = Math.max(0L, (System.nanoTime() - startNanos) / 1000L);
        ExactJni.sessionAcknowledge(
                sessionHandle, ticketLow, ticketHigh, revision, generation, applyMicros, ok);
        return ok;
    }

    private void applyTables(long ticketLow, long ticketHigh, boolean whole, int rootCount) {
        if (whole) {
            recycleAllNodes();
        } else {
            ByteBuffer removals =
                    ExactJni.sessionRevisionRange(
                            sessionHandle, ticketLow, ticketHigh, ARRAY_REMOVALS);
            applyRemovals(removals);
        }

        ByteBuffer childrenBuf =
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_CHILDREN);
        ByteBuffer utf8Buf =
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_UTF8);
        byte[] utf8 = copyBytes(utf8Buf);

        roots.clear();
        if (childrenBuf != null && rootCount > 0) {
            childrenBuf.order(ByteOrder.nativeOrder());
            for (int i = 0; i < rootCount && (i + 1) * 4 <= childrenBuf.capacity(); i++) {
                roots.add(childrenBuf.getInt(i * 4));
            }
        }

        ByteBuffer nodesBuf =
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_NODES);
        List<SceneNode> touched = applyNodes(nodesBuf, childrenBuf);
        applyTexts(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_TEXTS),
                utf8);
        applyLabels(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_LABELS),
                utf8);
        applyRoles(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_ROLES));
        applyFonts(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_FONTS));
        applyPaints(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_PAINTS));
        applyPaintOrder(
                ExactJni.sessionRevisionRange(
                        sessionHandle, ticketLow, ticketHigh, ARRAY_STACKING));
        applyTextColours(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_COLOURS));
        applyClips(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_CLIPS));
        applyEntries(
                ExactJni.sessionRevisionRange(sessionHandle, ticketLow, ticketHigh, ARRAY_ENTRIES),
                utf8);

        for (int i = 0; i < touched.size(); i++) {
            SceneNode node = touched.get(i);
            updatePresentationForNode(node);
        }
    }

    private void applyRemovals(ByteBuffer removals) {
        if (removals == null) {
            return;
        }
        removals.order(ByteOrder.nativeOrder());
        int count = removals.capacity() / REMOVAL_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * REMOVAL_BYTES;
            long key = removals.getLong(base);
            int table = removals.getInt(base + 8);
            if (table == TABLE_NODE) {
                int nodeId = (int) (key & 0xffffffffL);
                removeNode(nodeId);
            }
        }
    }

    private void removeNode(int nodeId) {
        SceneNode removed = nodes.remove(nodeId);
        if (removed != null && removed.renderNode != null) {
            recycleRenderNode(removed.renderNode);
            removed.renderNode = null;
        }
        scrollers.remove(nodeId);
        controls.removeNodeControl(nodeId);
    }

    private void recycleAllNodes() {
        for (SceneNode node : nodes.values()) {
            if (node.renderNode != null) {
                recycleRenderNode(node.renderNode);
                node.renderNode = null;
            }
            controls.removeNodeControl(node.nodeId);
        }
        nodes.clear();
        scrollers.clear();
        roots.clear();
    }

    private RenderNode acquireRenderNode(int nodeId) {
        RenderNode recycled = rowRenderNodePool.pollFirst();
        if (recycled != null) {
            pooledRecycles++;
            recycled.setTranslationX(0.0f);
            recycled.setTranslationY(0.0f);
            recycled.setAlpha(1.0f);
            return recycled;
        }
        return new RenderNode("exact-node-" + nodeId);
    }

    private void recycleRenderNode(RenderNode renderNode) {
        renderNode.discardDisplayList();
        if (rowRenderNodePool.size() < MAX_POOLED_RENDER_NODES) {
            rowRenderNodePool.addLast(renderNode);
        }
    }

    private List<SceneNode> applyNodes(ByteBuffer nodesBuf, ByteBuffer childrenBuf) {
        List<SceneNode> touched = new ArrayList<SceneNode>();
        if (nodesBuf == null) {
            return touched;
        }
        nodesBuf.order(ByteOrder.nativeOrder());
        if (childrenBuf != null) {
            childrenBuf.order(ByteOrder.nativeOrder());
        }
        int count = nodesBuf.capacity() / NODE_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * NODE_BYTES;
            int nodeId = nodesBuf.getInt(base);
            SceneNode node = nodes.get(nodeId);
            if (node == null) {
                node = new SceneNode(nodeId);
                nodes.put(nodeId, node);
            }
            node.generation = nodesBuf.getInt(base + 4);
            node.kind = nodesBuf.getInt(base + 8);
            node.flags = nodesBuf.getInt(base + 12);
            node.x = nodesBuf.getFloat(base + 16);
            node.y = nodesBuf.getFloat(base + 20);
            node.width = nodesBuf.getFloat(base + 24);
            node.height = nodesBuf.getFloat(base + 28);
            int childOffset = nodesBuf.getInt(base + 32);
            int childCount = nodesBuf.getInt(base + 36);
            node.children.clear();
            if (childrenBuf != null) {
                for (int c = 0; c < childCount; c++) {
                    int pos = (childOffset + c) * 4;
                    if (pos + 4 <= childrenBuf.capacity()) {
                        node.children.add(childrenBuf.getInt(pos));
                    }
                }
            }
            touched.add(node);
        }
        return touched;
    }

    private void applyTexts(ByteBuffer buf, byte[] utf8) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / TEXT_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * TEXT_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.text = sliceUtf8(utf8, buf.getInt(base + 4), buf.getInt(base + 8));
            }
        }
    }

    private void applyLabels(ByteBuffer buf, byte[] utf8) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / LABEL_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * LABEL_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.label = sliceUtf8(utf8, buf.getInt(base + 4), buf.getInt(base + 8));
            }
        }
    }

    private void applyRoles(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / AUTHORED_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * AUTHORED_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.role = buf.getInt(base + 4);
                node.stateBits = buf.getInt(base + 8);
                node.valueMillionths = buf.getInt(base + 12);
            }
        }
    }

    private void applyFonts(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / FONT_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * FONT_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.fontSize = buf.getFloat(base + 4);
            }
        }
    }

    private void applyPaints(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / PAINT_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * PAINT_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.backgroundLight = buf.getInt(base + 4);
                node.backgroundDark = buf.getInt(base + 8);
                node.borderTop = buf.getFloat(base + 12);
                node.borderTopLight = buf.getInt(base + 16);
                node.borderTopDark = buf.getInt(base + 20);
                node.radiusTopLeft = buf.getFloat(base + 60);
            }
        }
    }

    private void applyPaintOrder(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / PAINT_ORDER_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * PAINT_ORDER_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.paintRank = buf.getLong(base + 8);
                node.isolatedStacking = buf.getInt(base + 16) != 0;
                node.paintOrderIndex = i;
            }
        }
    }

    /** Apply ordered {@code host.shadow-scene} layers to a retained node. */
    public void applyShadowLayers(ByteBuffer shadowBuf) {
        if (shadowBuf == null) {
            return;
        }
        shadowBuf.order(ByteOrder.nativeOrder());
        int count = shadowBuf.capacity() / SHADOW_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * SHADOW_BYTES;
            SceneNode node = nodes.get(shadowBuf.getInt(base));
            if (node == null) {
                continue;
            }
            ShadowLayer layer =
                    new ShadowLayer(
                            shadowBuf.getInt(base + 4),
                            shadowBuf.getFloat(base + 8),
                            shadowBuf.getFloat(base + 12),
                            shadowBuf.getFloat(base + 16),
                            shadowBuf.getFloat(base + 20),
                            shadowBuf.getInt(base + 24),
                            shadowBuf.getInt(base + 28),
                            shadowBuf.getInt(base + 32) != 0);
            if (layer.layer == 0) {
                node.shadows.clear();
            }
            node.shadows.add(layer);
        }
    }

    private void applyTextColours(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / TEXT_COLOUR_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * TEXT_COLOUR_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.textColorLight = buf.getInt(base + 4);
                node.textColorDark = buf.getInt(base + 8);
            }
        }
    }

    private void applyClips(ByteBuffer buf) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / CLIP_RECT_BYTES;
        for (int i = 0; i < count; i++) {
            int base = i * CLIP_RECT_BYTES;
            SceneNode node = nodes.get(buf.getInt(base));
            if (node != null) {
                node.hasClip = true;
                node.clipX = buf.getFloat(base + 4);
                node.clipY = buf.getFloat(base + 8);
                node.clipWidth = buf.getFloat(base + 12);
                node.clipHeight = buf.getFloat(base + 16);
            }
        }
    }

    private void applyEntries(ByteBuffer buf, byte[] utf8) {
        if (buf == null) {
            return;
        }
        buf.order(ByteOrder.nativeOrder());
        int count = buf.capacity() / ENTRY_BYTES;
        List<ExactControls.ModalEntry> entries = new ArrayList<ExactControls.ModalEntry>(count);
        for (int i = 0; i < count; i++) {
            int base = i * ENTRY_BYTES;
            long visit = buf.getLong(base);
            int nodeId = buf.getInt(base + 8);
            int order = buf.getInt(base + 16);
            int presentation = buf.getInt(base + 20);
            String url = sliceUtf8(utf8, buf.getInt(base + 24), buf.getInt(base + 28));
            int modalGroup = buf.getInt(base + 36);
            entries.add(
                    new ExactControls.ModalEntry(visit, nodeId, order, presentation, modalGroup, url));
        }
        controls.reconcileModalEntries(
                entries,
                new Runnable() {
                    @Override
                    public void run() {
                        postBack();
                    }
                });
    }

    private void updatePresentationForNode(SceneNode node) {
        int tier = androidTierForKind(node.kind);
        int left = Math.round(node.x * density);
        int top = Math.round(node.y * density);
        int width = Math.max(0, Math.round(node.width * density));
        int height = Math.max(0, Math.round(node.height * density));

        if (tier == TIER_VIEW) {
            if (node.kind == KIND_FIELD) {
                controls.mountOrUpdateField(
                        node.nodeId,
                        node.generation,
                        node.text,
                        node.label,
                        (node.flags & FLAG_DISABLED) != 0,
                        (node.flags & FLAG_FIELD_READONLY) != 0,
                        left,
                        top,
                        width,
                        height,
                        null);
            } else if (node.kind == KIND_WEBVIEW) {
                controls.mountOrUpdateWebView(node.nodeId, node.text, left, top, width, height);
            }
            return;
        }
        if ((node.flags & FLAG_SCROLLS) != 0 && !scrollers.containsKey(node.nodeId)) {
            scrollers.put(node.nodeId, new ScrollController(context));
        }
        if (tier == TIER_LAYER || node.backgroundLight != 0 || !node.shadows.isEmpty()) {
            if (node.renderNode == null) {
                node.renderNode = acquireRenderNode(node.nodeId);
            }
            recordRenderNode(node, left, top, width, height);
        }
    }

    private void recordRenderNode(SceneNode node, int left, int top, int width, int height) {
        RenderNode rn = node.renderNode;
        rn.setPosition(left, top, left + Math.max(1, width), top + Math.max(1, height));
        rn.setClipToBounds(node.hasClip || (node.flags & FLAG_SCROLLS) != 0);
        Canvas canvas = rn.beginRecording(Math.max(1, width), Math.max(1, height));
        try {
            paintNodeContent(node, canvas, width, height);
        } finally {
            rn.endRecording();
        }
    }

    private void paintNodeContent(SceneNode node, Canvas canvas, float width, float height) {
        float radius = node.radiusTopLeft * density;
        // 1. Ordered host.shadow-scene layers.
        for (int i = 0; i < node.shadows.size(); i++) {
            ShadowLayer shadow = node.shadows.get(i);
            int color = darkMode ? shadow.darkArgb : shadow.lightArgb;
            if (color == 0) {
                continue;
            }
            shadowPaint.setColor(color);
            shadowPaint.setShadowLayer(
                    Math.max(0.0f, shadow.blur * density),
                    shadow.offsetX * density,
                    shadow.offsetY * density,
                    color);
            float spread = shadow.spread * density;
            scratchRect.set(-spread, -spread, width + spread, height + spread);
            canvas.drawRoundRect(scratchRect, radius, radius, shadowPaint);
        }

        // 2. Background & border.
        int bg = darkMode ? node.backgroundDark : node.backgroundLight;
        if (bg != 0) {
            fillPaint.setColor(bg);
            scratchRect.set(0.0f, 0.0f, width, height);
            canvas.drawRoundRect(scratchRect, radius, radius, fillPaint);
        }
        if (node.borderTop > 0.0f) {
            int borderColor = darkMode ? node.borderTopDark : node.borderTopLight;
            strokePaint.setColor(borderColor);
            strokePaint.setStrokeWidth(node.borderTop * density);
            scratchRect.set(0.0f, 0.0f, width, height);
            canvas.drawRoundRect(scratchRect, radius, radius, strokePaint);
        }

        // 3. Text run drawing.
        if (!node.text.isEmpty() && node.kind != KIND_FIELD) {
            int tc = darkMode ? node.textColorDark : node.textColorLight;
            textPaint.setColor(tc == 0 ? defaultTextColor : tc);
            textPaint.setTextSize(node.fontSize * density);
            canvas.drawText(node.text, 0.0f, -textPaint.ascent(), textPaint);
        }
    }

    /** Draw retained scene in {@code layout.positioned-paint-order} rank order. */
    void drawTree(Canvas canvas) {
        List<SceneNode> orderedRoots = sortByPaintOrder(roots);
        for (int i = 0; i < orderedRoots.size(); i++) {
            drawSubtree(canvas, orderedRoots.get(i));
        }
    }

    private void drawSubtree(Canvas canvas, SceneNode node) {
        if (node.renderNode != null && canvas.isHardwareAccelerated()) {
            canvas.drawRenderNode(node.renderNode);
        } else if (node.renderNode != null) {
            canvas.save();
            canvas.translate(node.x * density, node.y * density);
            paintNodeContent(node, canvas, node.width * density, node.height * density);
            canvas.restore();
        }
        if (!node.children.isEmpty()) {
            List<SceneNode> orderedChildren = sortByPaintOrder(node.children);
            for (int i = 0; i < orderedChildren.size(); i++) {
                drawSubtree(canvas, orderedChildren.get(i));
            }
        }
    }

    private List<SceneNode> sortByPaintOrder(List<Integer> ids) {
        List<SceneNode> list = new ArrayList<SceneNode>(ids.size());
        for (int i = 0; i < ids.size(); i++) {
            SceneNode node = nodes.get(ids.get(i));
            if (node != null) {
                list.add(node);
            }
        }
        Collections.sort(
                list,
                new Comparator<SceneNode>() {
                    @Override
                    public int compare(SceneNode a, SceneNode b) {
                        int cmp = Long.compare(a.paintRank, b.paintRank);
                        if (cmp != 0) {
                            return cmp;
                        }
                        return Integer.compare(a.paintOrderIndex, b.paintOrderIndex);
                    }
                });
        return list;
    }

    /** Start a native {@link OverScroller} fling on a scrollable container. */
    public void flingScrollContainer(int nodeId, int velocityX, int velocityY, int maxScrollY) {
        ScrollController controller = scrollers.get(nodeId);
        if (controller == null) {
            controller = new ScrollController(context);
            scrollers.put(nodeId, controller);
        }
        controller.startFling(velocityX, velocityY, maxScrollY);
    }

    /**
     * Advance one quiet fling frame strictly on the HWUI thread (zero {@link ExactJni} wake).
     */
    public boolean advanceQuietScrollFrame(int nodeId) {
        ScrollController controller = scrollers.get(nodeId);
        SceneNode node = nodes.get(nodeId);
        if (controller == null) {
            return false;
        }
        boolean active = controller.advanceQuietFrame(node != null ? node.renderNode : null);
        if (active) {
            hostView.postInvalidateOnAnimation();
        }
        return active;
    }

    public long postPress(int nodeId) {
        engineWakeCount++;
        return ExactJni.sessionPostInput(sessionHandle, ExactJni.encodePress(nodeId));
    }

    public long postBack() {
        engineWakeCount++;
        return ExactJni.sessionPostInput(sessionHandle, ExactJni.encodeBack());
    }

    private int hitTestPressable(float xPx, float yPx) {
        float xPt = xPx / density;
        float yPt = yPx / density;
        List<SceneNode> ordered = sortByPaintOrder(roots);
        for (int i = ordered.size() - 1; i >= 0; i--) {
            int hit = hitTestSubtree(ordered.get(i), xPt, yPt);
            if (hit != 0) {
                return hit;
            }
        }
        return 0;
    }

    private int hitTestSubtree(SceneNode node, float xPt, float yPt) {
        List<SceneNode> children = sortByPaintOrder(node.children);
        for (int i = children.size() - 1; i >= 0; i--) {
            int hit = hitTestSubtree(children.get(i), xPt, yPt);
            if (hit != 0) {
                return hit;
            }
        }
        boolean inside =
                xPt >= node.x
                        && xPt <= node.x + node.width
                        && yPt >= node.y
                        && yPt <= node.y + node.height;
        if (inside && (node.flags & FLAG_PRESSABLE) != 0 && (node.flags & FLAG_DISABLED) == 0) {
            return node.nodeId;
        }
        return 0;
    }

    private void rebuildAccessibilitySnapshot() {
        Map<Integer, Integer> parents = new HashMap<Integer, Integer>();
        for (SceneNode node : nodes.values()) {
            for (int i = 0; i < node.children.size(); i++) {
                parents.put(node.children.get(i), node.nodeId);
            }
        }
        Map<Integer, ExactControls.AccessibleNode> snapshot =
                new HashMap<Integer, ExactControls.AccessibleNode>(nodes.size());
        for (SceneNode node : nodes.values()) {
            Integer parent = parents.get(node.nodeId);
            int role = node.role != ExactControls.ROLE_NONE ? node.role : defaultRoleForKind(node.kind);
            Rect bounds =
                    new Rect(
                            Math.round(node.x * density),
                            Math.round(node.y * density),
                            Math.round((node.x + node.width) * density),
                            Math.round((node.y + node.height) * density));
            snapshot.put(
                    node.nodeId,
                    new ExactControls.AccessibleNode(
                            node.nodeId,
                            parent == null ? 0 : parent.intValue(),
                            role,
                            node.stateBits,
                            node.valueMillionths,
                            (node.flags & FLAG_PRESSABLE) != 0,
                            (node.flags & FLAG_FOCUSABLE) != 0,
                            (node.flags & FLAG_DISABLED) != 0,
                            node.label,
                            node.text,
                            bounds,
                            new ArrayList<Integer>(node.children)));
        }
        controls.updateAccessibilityTree(roots, snapshot);
    }

    private static int defaultRoleForKind(int kind) {
        switch (kind) {
            case KIND_TEXT:
                return ExactControls.ROLE_TEXT;
            case KIND_PRESSABLE:
            case KIND_BUTTON:
                return ExactControls.ROLE_BUTTON;
            case KIND_FIELD:
                return ExactControls.ROLE_TEXTBOX;
            default:
                return ExactControls.ROLE_NONE;
        }
    }

    private static byte[] copyBytes(ByteBuffer buf) {
        if (buf == null || buf.capacity() == 0) {
            return new byte[0];
        }
        byte[] out = new byte[buf.capacity()];
        ByteBuffer dup = buf.duplicate();
        dup.clear();
        dup.get(out);
        return out;
    }

    private static String sliceUtf8(byte[] utf8, int offset, int count) {
        if (count <= 0 || offset < 0 || offset + count > utf8.length) {
            return "";
        }
        return new String(utf8, offset, count, StandardCharsets.UTF_8);
    }

    /** Release all HWUI {@link RenderNode}s, controls, and scrollers owned by this session. */
    public void destroy() {
        recycleAllNodes();
        rowRenderNodePool.clear();
        controls.destroy();
    }
}
