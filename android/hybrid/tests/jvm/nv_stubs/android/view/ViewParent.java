package android.view;

import android.view.accessibility.AccessibilityEvent;

public interface ViewParent {
    boolean requestSendAccessibilityEvent(View child, AccessibilityEvent event);
    void requestDisallowInterceptTouchEvent(boolean disallowIntercept);
    void notifySubtreeAccessibilityStateChanged(View child, View source, int changeType);
}
