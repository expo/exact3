package android.view.accessibility;

import android.view.View;

public final class AccessibilityEvent {
    public static final int TYPE_VIEW_HOVER_ENTER = 128;
    public static final int TYPE_VIEW_HOVER_EXIT = 256;
    public static final int TYPE_WINDOW_CONTENT_CHANGED = 2048;
    public static final int TYPE_VIEW_ACCESSIBILITY_FOCUSED = 32768;
    public static final int TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED = 65536;
    public static final int CONTENT_CHANGE_TYPE_SUBTREE = 1;
    public static final int CONTENT_CHANGE_TYPE_TEXT = 2;
    public static final int CONTENT_CHANGE_TYPE_CONTENT_DESCRIPTION = 4;

    private int eventType;
    private int contentChangeTypes;
    private String packageName;
    private String className;
    private View sourceView;
    private int sourceVirtualId = View.NO_ID;
    private final java.util.List<CharSequence> text = new java.util.ArrayList<>();

    public AccessibilityEvent() {}
    public AccessibilityEvent(int eventType) { this.eventType = eventType; }

    public static AccessibilityEvent obtain(int eventType) { return new AccessibilityEvent(eventType); }
    public int getEventType() { return eventType; }
    public void setEventType(int t) { eventType = t; }
    public int getContentChangeTypes() { return contentChangeTypes; }
    public void setContentChangeTypes(int c) { contentChangeTypes = c; }
    public String getPackageName() { return packageName; }
    public void setPackageName(CharSequence p) { packageName = p != null ? p.toString() : null; }
    public CharSequence getClassName() { return className; }
    public void setClassName(CharSequence c) { className = c != null ? c.toString() : null; }
    public void setSource(View root, int virtualDescendantId) {
        sourceView = root;
        sourceVirtualId = virtualDescendantId;
    }
    public View getSourceViewForTest() { return sourceView; }
    public int getSourceVirtualIdForTest() { return sourceVirtualId; }
    public java.util.List<CharSequence> getText() { return text; }
}
