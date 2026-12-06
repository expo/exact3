package dev.exact.core;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.DatePickerDialog;
import android.app.Dialog;
import android.app.TimePickerDialog;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.webkit.WebView;
import android.widget.DatePicker;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TimePicker;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Unconditionally native Android controls, TalkBack role/state projection, modal
 * presentation reconciliation, predictive back, and haptics (LLP 1210.000 D3/D4, P12).
 *
 * <p>Every piece of mutable state is instance-scoped to a single session (zero mutable statics).
 */
public final class ExactControls {
    // Scene Presentation values matching scene/tables/scene.json.
    public static final int PRESENTATION_PUSH = 0;
    public static final int PRESENTATION_SHEET = 1;
    public static final int PRESENTATION_FULL_SCREEN = 2;
    public static final int PRESENTATION_MODAL_ON_COMPACT = 3;

    // Scene Role ids matching exact_scene::Role generated from scene/tables/scene.json.
    public static final int ROLE_NONE = 0;
    public static final int ROLE_TEXT = 1;
    public static final int ROLE_HEADING = 2;
    public static final int ROLE_BUTTON = 3;
    public static final int ROLE_TEXTBOX = 4;
    public static final int ROLE_LIST = 5;
    public static final int ROLE_ALERTDIALOG = 7;
    public static final int ROLE_GROUP = 36;
    public static final int ROLE_LINK = 38;
    public static final int ROLE_LISTITEM = 40;
    public static final int ROLE_PROGRESSBAR = 56;
    public static final int ROLE_RADIO = 57;
    public static final int ROLE_RADIOGROUP = 58;
    public static final int ROLE_REGION = 59;
    public static final int ROLE_STATUS = 71;
    public static final int ROLE_TAB = 77;
    public static final int ROLE_TABLIST = 79;
    public static final int ROLE_TABPANEL = 80;

    // Scene authored state bitmask matching exact_scene::state.
    public static final int STATE_SELECTED = 1 << 0;
    public static final int STATE_CHECKED = 1 << 1;
    public static final int STATE_PRESSED = 1 << 2;
    public static final int STATE_BUSY = 1 << 3;
    public static final int STATE_HIDDEN = 1 << 4;
    public static final int STATE_VALUED = 1 << 5;

    /** Callback for native field text and IME composition observations. */
    public interface FieldListener {
        void onTextCommitted(int nodeId, int generation, String text);

        void onCompositionChanged(int nodeId, int generation, String markedText, boolean active);
    }

    /** Callback for virtual TalkBack actions on drawn nodes. */
    public interface AccessibilityActionListener {
        boolean onVirtualAction(int nodeId, int action, Bundle arguments);
    }

    /** Navigation entry projection carrying modal_group and presentation from scene.json. */
    public static final class ModalEntry {
        public final long visit;
        public final int nodeId;
        public final int order;
        public final int presentation;
        public final int modalGroup;
        public final String url;

        public ModalEntry(
                long visit, int nodeId, int order, int presentation, int modalGroup, String url) {
            this.visit = visit;
            this.nodeId = nodeId;
            this.order = order;
            this.presentation = presentation;
            this.modalGroup = modalGroup;
            this.url = url == null ? "" : url;
        }
    }

    /** Snapshot of a drawn or native node exposed to TalkBack via AccessibilityNodeProvider. */
    public static final class AccessibleNode {
        public final int nodeId;
        public final int parentId;
        public final int role;
        public final int stateBits;
        public final int valueMillionths;
        public final boolean pressable;
        public final boolean focusable;
        public final boolean disabled;
        public final String label;
        public final String text;
        public final Rect screenBounds;
        public final List<Integer> children;

        public AccessibleNode(
                int nodeId,
                int parentId,
                int role,
                int stateBits,
                int valueMillionths,
                boolean pressable,
                boolean focusable,
                boolean disabled,
                String label,
                String text,
                Rect screenBounds,
                List<Integer> children) {
            this.nodeId = nodeId;
            this.parentId = parentId;
            this.role = role;
            this.stateBits = stateBits;
            this.valueMillionths = valueMillionths;
            this.pressable = pressable;
            this.focusable = focusable;
            this.disabled = disabled;
            this.label = label == null ? "" : label;
            this.text = text == null ? "" : text;
            this.screenBounds = screenBounds;
            this.children = children == null ? Collections.<Integer>emptyList() : children;
        }
    }

    /**
     * Native EditText preserving IME composition / marked-text state across scene revisions.
     */
    public static final class ExactEditText extends EditText {
        private final int nodeId;
        private int generation;
        private final FieldListener listener;
        private boolean composing;
        private boolean suppressingWatcher;

        public ExactEditText(Context context, int nodeId, int generation, FieldListener listener) {
            super(context);
            this.nodeId = nodeId;
            this.generation = generation;
            this.listener = listener;
            setBackgroundColor(Color.TRANSPARENT);
            setSingleLine(true);
            setInputType(InputType.TYPE_CLASS_TEXT);
            addTextChangedListener(
                    new TextWatcher() {
                        @Override
                        public void beforeTextChanged(
                                CharSequence s, int start, int count, int after) {}

                        @Override
                        public void onTextChanged(
                                CharSequence s, int start, int before, int count) {}

                        @Override
                        public void afterTextChanged(Editable editable) {
                            if (suppressingWatcher || listener == null) {
                                return;
                            }
                            int compStart = BaseInputConnection.getComposingSpanStart(editable);
                            int compEnd = BaseInputConnection.getComposingSpanEnd(editable);
                            boolean active = compStart >= 0 && compEnd > compStart;
                            composing = active;
                            if (active) {
                                String marked = editable.subSequence(compStart, compEnd).toString();
                                listener.onCompositionChanged(
                                        ExactEditText.this.nodeId,
                                        ExactEditText.this.generation,
                                        marked,
                                        true);
                            } else {
                                listener.onTextCommitted(
                                        ExactEditText.this.nodeId,
                                        ExactEditText.this.generation,
                                        editable.toString());
                            }
                        }
                    });
        }

        public boolean isImeComposing() {
            return composing;
        }

        public void updateFromScene(
                int nextGeneration, String nextText, String hint, boolean disabled, boolean readOnly) {
            this.generation = nextGeneration;
            setEnabled(!disabled);
            setFocusable(!disabled);
            setFocusableInTouchMode(!disabled && !readOnly);
            if (hint != null && !hint.equals(getHint() == null ? "" : getHint().toString())) {
                setHint(hint);
            }
            if (!composing && nextText != null) {
                CharSequence current = getText();
                if (current == null || !nextText.contentEquals(current)) {
                    suppressingWatcher = true;
                    try {
                        setText(nextText);
                        setSelection(nextText.length());
                    } finally {
                        suppressingWatcher = false;
                    }
                }
            }
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            InputConnection base = super.onCreateInputConnection(outAttrs);
            if (base == null) {
                return null;
            }
            return new InputConnectionWrapper(base, true) {
                @Override
                public boolean setComposingText(CharSequence text, int newCursorPosition) {
                    composing = text != null && text.length() > 0;
                    if (listener != null) {
                        listener.onCompositionChanged(
                                nodeId, generation, text == null ? "" : text.toString(), composing);
                    }
                    return super.setComposingText(text, newCursorPosition);
                }

                @Override
                public boolean finishComposingText() {
                    boolean wasComposing = composing;
                    composing = false;
                    boolean result = super.finishComposingText();
                    if (wasComposing && listener != null) {
                        Editable editable = getText();
                        listener.onCompositionChanged(nodeId, generation, "", false);
                        listener.onTextCommitted(
                                nodeId, generation, editable == null ? "" : editable.toString());
                    }
                    return result;
                }
            };
        }
    }

    private final Context context;
    private final ViewGroup hostContainer;
    private final Map<Integer, ExactEditText> fields = new HashMap<Integer, ExactEditText>();
    private final Map<Integer, WebView> webViews = new HashMap<Integer, WebView>();
    private final Map<Integer, Dialog> modalDialogs = new HashMap<Integer, Dialog>();
    private final Map<Integer, AccessibleNode> accessibleNodes =
            new HashMap<Integer, AccessibleNode>();
    private final List<Integer> accessibleRoots = new ArrayList<Integer>();
    private Activity backActivity;
    private Object predictiveBackCallback;

    public ExactControls(Context context, ViewGroup hostContainer) {
        this.context = context;
        this.hostContainer = hostContainer;
    }

    /** Mount or update an unconditionally native EditText control for a Field scene node. */
    public ExactEditText mountOrUpdateField(
            int nodeId,
            int generation,
            String text,
            String hint,
            boolean disabled,
            boolean readOnly,
            int xPx,
            int yPx,
            int widthPx,
            int heightPx,
            FieldListener listener) {
        ExactEditText field = fields.get(nodeId);
        if (field == null) {
            field = new ExactEditText(context, nodeId, generation, listener);
            fields.put(nodeId, field);
            hostContainer.addView(field);
        }
        field.updateFromScene(generation, text, hint, disabled, readOnly);
        FrameLayout.LayoutParams params =
                new FrameLayout.LayoutParams(Math.max(1, widthPx), Math.max(1, heightPx));
        params.leftMargin = xPx;
        params.topMargin = yPx;
        field.setLayoutParams(params);
        return field;
    }

    /** Mount or update a native WebView control. */
    public WebView mountOrUpdateWebView(
            int nodeId, String url, int xPx, int yPx, int widthPx, int heightPx) {
        WebView webView = webViews.get(nodeId);
        if (webView == null) {
            webView = new WebView(context);
            webViews.put(nodeId, webView);
            hostContainer.addView(webView);
        }
        FrameLayout.LayoutParams params =
                new FrameLayout.LayoutParams(Math.max(1, widthPx), Math.max(1, heightPx));
        params.leftMargin = xPx;
        params.topMargin = yPx;
        webView.setLayoutParams(params);
        if (url != null && !url.isEmpty() && !url.equals(webView.getUrl())) {
            webView.loadUrl(url);
        }
        return webView;
    }

    /** Remove any native control bound to a removed scene node. */
    public void removeNodeControl(int nodeId) {
        ExactEditText field = fields.remove(nodeId);
        if (field != null) {
            hostContainer.removeView(field);
        }
        WebView webView = webViews.remove(nodeId);
        if (webView != null) {
            hostContainer.removeView(webView);
            webView.destroy();
        }
        accessibleNodes.remove(nodeId);
    }

    public int mountedFieldCount() {
        return fields.size();
    }

    /**
     * Reconcile native modal dialogs and bottom sheets from scene Entry rows.
     *
     * <p>Honors {@code scene/tables/scene.json}: {@code modal_group == 0} belongs to the non-modal
     * stack, while nonzero {@code modal_group} exclusively owns modal dialog/sheet presentation.
     */
    public void reconcileModalEntries(List<ModalEntry> entries, final Runnable onModalDismiss) {
        Set<Integer> activeGroups = new HashSet<Integer>();
        for (int i = 0; i < entries.size(); i++) {
            ModalEntry entry = entries.get(i);
            if (entry.modalGroup == 0) {
                continue;
            }
            activeGroups.add(entry.modalGroup);
            if (!modalDialogs.containsKey(entry.modalGroup)) {
                Dialog dialog = buildModalDialog(entry, onModalDismiss);
                modalDialogs.put(entry.modalGroup, dialog);
                if (context instanceof Activity && !((Activity) context).isFinishing()) {
                    dialog.show();
                }
            }
        }
        List<Integer> dismissed = new ArrayList<Integer>();
        for (Integer group : modalDialogs.keySet()) {
            if (!activeGroups.contains(group)) {
                dismissed.add(group);
            }
        }
        for (int i = 0; i < dismissed.size(); i++) {
            Dialog dialog = modalDialogs.remove(dismissed.get(i));
            if (dialog != null && dialog.isShowing()) {
                dialog.dismiss();
            }
        }
    }

    private Dialog buildModalDialog(ModalEntry entry, final Runnable onModalDismiss) {
        int theme =
                (entry.presentation == PRESENTATION_FULL_SCREEN
                                || entry.presentation == PRESENTATION_MODAL_ON_COMPACT)
                        ? android.R.style.Theme_DeviceDefault_NoActionBar_Fullscreen
                        : android.R.style.Theme_DeviceDefault_Dialog;
        Dialog dialog = new Dialog(context, theme);
        FrameLayout content = new FrameLayout(context);
        content.setContentDescription(entry.url);
        dialog.setContentView(content);
        Window window = dialog.getWindow();
        if (window != null && entry.presentation == PRESENTATION_SHEET) {
            window.setGravity(Gravity.BOTTOM);
            window.setLayout(
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.WRAP_CONTENT);
        }
        dialog.setOnCancelListener(
                new android.content.DialogInterface.OnCancelListener() {
                    @Override
                    public void onCancel(android.content.DialogInterface d) {
                        if (onModalDismiss != null) {
                            onModalDismiss.run();
                        }
                    }
                });
        return dialog;
    }

    /** Show a native Android AlertDialog matching TalkBack role alertdialog. */
    public AlertDialog showAlertDialog(
            String title,
            String message,
            String positiveLabel,
            final Runnable onPositive,
            String negativeLabel,
            final Runnable onNegative) {
        AlertDialog.Builder builder = new AlertDialog.Builder(context);
        if (title != null) {
            builder.setTitle(title);
        }
        if (message != null) {
            builder.setMessage(message);
        }
        if (positiveLabel != null) {
            builder.setPositiveButton(
                    positiveLabel,
                    new android.content.DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(android.content.DialogInterface d, int which) {
                            if (onPositive != null) {
                                onPositive.run();
                            }
                        }
                    });
        }
        if (negativeLabel != null) {
            builder.setNegativeButton(
                    negativeLabel,
                    new android.content.DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(android.content.DialogInterface d, int which) {
                            if (onNegative != null) {
                                onNegative.run();
                            }
                        }
                    });
        }
        AlertDialog dialog = builder.create();
        if (context instanceof Activity && !((Activity) context).isFinishing()) {
            dialog.show();
        }
        return dialog;
    }

    /** Show a native Android DatePickerDialog. */
    public DatePickerDialog showDatePicker(
            int year,
            int monthZeroBased,
            int dayOfMonth,
            final DatePickerDialog.OnDateSetListener listener) {
        DatePickerDialog dialog =
                new DatePickerDialog(
                        context,
                        new DatePickerDialog.OnDateSetListener() {
                            @Override
                            public void onDateSet(DatePicker view, int y, int m, int d) {
                                if (listener != null) {
                                    listener.onDateSet(view, y, m, d);
                                }
                            }
                        },
                        year,
                        monthZeroBased,
                        dayOfMonth);
        if (context instanceof Activity && !((Activity) context).isFinishing()) {
            dialog.show();
        }
        return dialog;
    }

    /** Show a native Android TimePickerDialog. */
    public TimePickerDialog showTimePicker(
            int hourOfDay,
            int minute,
            boolean is24HourView,
            final TimePickerDialog.OnTimeSetListener listener) {
        TimePickerDialog dialog =
                new TimePickerDialog(
                        context,
                        new TimePickerDialog.OnTimeSetListener() {
                            @Override
                            public void onTimeSet(TimePicker view, int h, int m) {
                                if (listener != null) {
                                    listener.onTimeSet(view, h, m);
                                }
                            }
                        },
                        hourOfDay,
                        minute,
                        is24HourView);
        if (context instanceof Activity && !((Activity) context).isFinishing()) {
            dialog.show();
        }
        return dialog;
    }

    /**
     * Register Android 13+ predictive back ({@link OnBackInvokedCallback}) posting Back to the
     * session.
     */
    public void registerPredictiveBack(Activity activity, final Runnable onBackInvoked) {
        unregisterPredictiveBack();
        if (activity == null || onBackInvoked == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= 33) {
            OnBackInvokedCallback callback =
                    new OnBackInvokedCallback() {
                        @Override
                        public void onBackInvoked() {
                            onBackInvoked.run();
                        }
                    };
            activity.getOnBackInvokedDispatcher()
                    .registerOnBackInvokedCallback(
                            OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            this.backActivity = activity;
            this.predictiveBackCallback = callback;
        }
    }

    public void unregisterPredictiveBack() {
        if (Build.VERSION.SDK_INT >= 33
                && backActivity != null
                && predictiveBackCallback instanceof OnBackInvokedCallback) {
            backActivity
                    .getOnBackInvokedDispatcher()
                    .unregisterOnBackInvokedCallback(
                            (OnBackInvokedCallback) predictiveBackCallback);
        }
        backActivity = null;
        predictiveBackCallback = null;
    }

    /** Trigger native platform haptic feedback on the host view (zero extra permissions). */
    public boolean performHaptic(View anchor, int feedbackConstant) {
        View target = anchor != null ? anchor : hostContainer;
        return target != null && target.performHapticFeedback(feedbackConstant);
    }

    public boolean performConfirmHaptic() {
        return performHaptic(hostContainer, HapticFeedbackConstants.CONFIRM);
    }

    /** Update the virtual TalkBack tree projected from the current engine/core scene snapshot. */
    public void updateAccessibilityTree(List<Integer> roots, Map<Integer, AccessibleNode> nodes) {
        accessibleRoots.clear();
        accessibleRoots.addAll(roots);
        accessibleNodes.clear();
        accessibleNodes.putAll(nodes);
    }

    /** Map an {@code exact_scene::Role} id to its TalkBack className from scene.json. */
    public static String talkBackClassName(int roleId) {
        switch (roleId) {
            case ROLE_TEXT:
            case ROLE_HEADING:
            case ROLE_STATUS:
                return "android.widget.TextView";
            case ROLE_BUTTON:
            case ROLE_LINK:
                return "android.widget.Button";
            case ROLE_TEXTBOX:
                return "android.widget.EditText";
            case ROLE_LIST:
                return "android.widget.ListView";
            case ROLE_ALERTDIALOG:
                return "android.app.AlertDialog";
            case ROLE_GROUP:
            case ROLE_REGION:
            case ROLE_TABPANEL:
                return "android.view.ViewGroup";
            case ROLE_LISTITEM:
                return "android.view.View";
            case ROLE_PROGRESSBAR:
                return "android.widget.ProgressBar";
            case ROLE_RADIO:
                return "android.widget.RadioButton";
            case ROLE_RADIOGROUP:
                return "android.widget.RadioGroup";
            case ROLE_TAB:
            case ROLE_TABLIST:
                return "android.widget.TabWidget";
            case ROLE_NONE:
            default:
                return "";
        }
    }

    /** Create an AccessibilityDelegate projecting the retained scene tree to TalkBack. */
    public View.AccessibilityDelegate createAccessibilityDelegate(
            final AccessibilityActionListener actionListener) {
        return new View.AccessibilityDelegate() {
            private final AccessibilityNodeProvider provider =
                    new AccessibilityNodeProvider() {
                        @Override
                        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualId) {
                            if (virtualId == View.NO_ID) {
                                AccessibilityNodeInfo rootInfo =
                                        new AccessibilityNodeInfo(hostContainer);
                                hostContainer.onInitializeAccessibilityNodeInfo(rootInfo);
                                for (int i = 0; i < accessibleRoots.size(); i++) {
                                    rootInfo.addChild(hostContainer, accessibleRoots.get(i));
                                }
                                return rootInfo;
                            }
                            AccessibleNode node = accessibleNodes.get(virtualId);
                            if (node == null) {
                                return null;
                            }
                            AccessibilityNodeInfo info =
                                    new AccessibilityNodeInfo(hostContainer, virtualId);
                            populateNodeInfo(info, node);
                            return info;
                        }

                        @Override
                        public boolean performAction(int virtualId, int action, Bundle arguments) {
                            if (virtualId == View.NO_ID) {
                                return hostContainer.performAccessibilityAction(action, arguments);
                            }
                            return actionListener != null
                                    && actionListener.onVirtualAction(virtualId, action, arguments);
                        }
                    };

            @Override
            public AccessibilityNodeProvider getAccessibilityNodeProvider(View host) {
                return provider;
            }
        };
    }

    @SuppressWarnings("deprecation")
    private void populateNodeInfo(AccessibilityNodeInfo info, AccessibleNode node) {
        info.setPackageName(context.getPackageName());
        info.setSource(hostContainer, node.nodeId);
        if (node.parentId != 0) {
            info.setParent(hostContainer, node.parentId);
        } else {
            info.setParent(hostContainer);
        }
        int[] hostLoc = new int[2];
        hostContainer.getLocationOnScreen(hostLoc);
        Rect screenBounds = new Rect(node.screenBounds);
        screenBounds.offset(hostLoc[0], hostLoc[1]);
        info.setBoundsInScreen(screenBounds);

        String className = talkBackClassName(node.role);
        if (!className.isEmpty()) {
            info.setClassName(className);
        }
        if (!node.label.isEmpty()) {
            info.setContentDescription(node.label);
        }
        if (!node.text.isEmpty()) {
            info.setText(node.text);
        }
        info.setEnabled(!node.disabled);
        info.setFocusable(node.focusable);
        info.setClickable(node.pressable && !node.disabled);
        if (node.pressable && !node.disabled) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK);
        }
        if ((node.stateBits & STATE_HIDDEN) != 0) {
            info.setVisibleToUser(false);
        } else {
            info.setVisibleToUser(true);
        }
        if ((node.stateBits & (STATE_SELECTED | STATE_PRESSED)) != 0) {
            info.setSelected(true);
        }
        if ((node.stateBits & STATE_CHECKED) != 0) {
            info.setCheckable(true);
            info.setChecked(true);
        }
        if (node.role == ROLE_HEADING) {
            info.setHeading(true);
        } else if (node.role == ROLE_RADIO) {
            info.setCheckable(true);
        } else if (node.role == ROLE_STATUS) {
            info.setLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        } else if (node.role == ROLE_REGION || node.role == ROLE_ALERTDIALOG) {
            if (!node.label.isEmpty()) {
                info.setPaneTitle(node.label);
            }
        } else if (node.role == ROLE_LIST || node.role == ROLE_RADIOGROUP || node.role == ROLE_TABLIST) {
            info.setCollectionInfo(
                    new AccessibilityNodeInfo.CollectionInfo(node.children.size(), 1, false));
        } else if (node.role == ROLE_LISTITEM || node.role == ROLE_TAB) {
            info.setCollectionItemInfo(
                    new AccessibilityNodeInfo.CollectionItemInfo(
                            0, 1, 0, 1, false, (node.stateBits & STATE_SELECTED) != 0));
        } else if (node.role == ROLE_PROGRESSBAR && (node.stateBits & STATE_VALUED) != 0) {
            float percent = node.valueMillionths / 10000.0f;
            info.setRangeInfo(
                    new AccessibilityNodeInfo.RangeInfo(
                            AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_PERCENT,
                            0.0f,
                            100.0f,
                            percent));
        }
        for (int i = 0; i < node.children.size(); i++) {
            info.addChild(hostContainer, node.children.get(i));
        }
    }

    /** Release every control, dialog, WebView, and predictive-back callback owned by this session. */
    public void destroy() {
        unregisterPredictiveBack();
        for (Dialog dialog : modalDialogs.values()) {
            if (dialog.isShowing()) {
                dialog.dismiss();
            }
        }
        modalDialogs.clear();
        for (ExactEditText field : fields.values()) {
            hostContainer.removeView(field);
        }
        fields.clear();
        for (WebView webView : webViews.values()) {
            hostContainer.removeView(webView);
            webView.destroy();
        }
        webViews.clear();
        accessibleNodes.clear();
        accessibleRoots.clear();
    }
}
