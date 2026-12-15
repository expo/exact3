package android.view;

import android.content.Context;
import android.graphics.Canvas;
import android.view.accessibility.AccessibilityEvent;
import java.util.ArrayList;
import java.util.List;

public class ViewGroup extends View implements ViewParent {
    public static final int FOCUS_BEFORE_DESCENDANTS = 131072;
    public static final int FOCUS_AFTER_DESCENDANTS = 262144;
    public static final int FOCUS_BLOCK_DESCENDANTS = 393216;

    public static class LayoutParams {
        public static final int MATCH_PARENT = -1;
        public static final int WRAP_CONTENT = -2;
        public int width;
        public int height;
        public LayoutParams(int w, int h) {
            this.width = w;
            this.height = h;
        }
    }

    public static class MarginLayoutParams extends LayoutParams {
        public int leftMargin;
        public int topMargin;
        public int rightMargin;
        public int bottomMargin;
        public MarginLayoutParams(int w, int h) { super(w, h); }
    }

    private final List<View> children = new ArrayList<>();
    private View firstTouchTarget = null;
    private boolean clipChildren = true;
    private boolean clipToPadding = true;
    private int descendantFocusability = FOCUS_BEFORE_DESCENDANTS;

    public ViewGroup(Context context) { super(context); }

    public void setClipChildren(boolean c) { clipChildren = c; }
    public boolean getClipChildren() { return clipChildren; }
    public void setClipToPadding(boolean c) { clipToPadding = c; }
    public int getDescendantFocusability() { return descendantFocusability; }
    public void setDescendantFocusability(int f) { descendantFocusability = f; }

    public int getChildCount() { return children.size(); }
    public View getChildAt(int idx) { return (idx >= 0 && idx < children.size()) ? children.get(idx) : null; }
    public int indexOfChild(View child) { return children.indexOf(child); }

    public void addView(View child) { addView(child, children.size(), child.getLayoutParams()); }
    public void addView(View child, LayoutParams lp) { addView(child, children.size(), lp); }
    public void addView(View child, int index, LayoutParams lp) {
        if (child.getParent() != null) throw new IllegalStateException("child already has a parent");
        if (lp != null) child.setLayoutParams(lp);
        children.add(Math.max(0, Math.min(index, children.size())), child);
        child.setParentInternal(this);
    }

    public void removeView(View child) {
        if (children.remove(child)) {
            if (child == firstTouchTarget) cancelTouchTarget(0, 0);
            child.setParentInternal(null);
        }
    }

    public void removeAllViews() {
        cancelTouchTarget(0, 0);
        for (View c : new ArrayList<>(children)) {
            c.setParentInternal(null);
        }
        children.clear();
    }

    @Override
    public void draw(Canvas canvas) {
        super.draw(canvas);
        dispatchDraw(canvas);
    }

    protected void dispatchDraw(Canvas canvas) {
        for (View c : children) {
            if (c.getVisibility() != GONE) c.draw(canvas);
        }
    }

    private void cancelTouchTarget(long down, long now) {
        View target = firstTouchTarget;
        firstTouchTarget = null;
        if (target == null) return;
        MotionEvent cancel = MotionEvent.obtain(down, now, MotionEvent.ACTION_CANCEL, 0f, 0f, 0);
        try {
            target.dispatchTouchEvent(cancel);
        } finally {
            cancel.recycle();
        }
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent ev) {
        int action = ev.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            cancelTouchTarget(ev.getDownTime(), ev.getEventTime());
            for (int i = children.size() - 1; i >= 0; i--) {
                View c = children.get(i);
                if (c.getVisibility() == VISIBLE && c.dispatchTouchEvent(ev)) {
                    firstTouchTarget = c;
                    return true;
                }
            }
            return onTouchEvent(ev);
        }
        View target = firstTouchTarget;
        if (target == null) return false;
        boolean handled = target.dispatchTouchEvent(ev);
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            firstTouchTarget = null;
        }
        return handled;
    }

    public boolean onInterceptHoverEvent(MotionEvent event) { return false; }

    @Override
    public boolean dispatchHoverEvent(MotionEvent ev) {
        if (!onInterceptHoverEvent(ev)) {
            for (int i = children.size() - 1; i >= 0; i--) {
                View c = children.get(i);
                if (c.getVisibility() == VISIBLE && c.dispatchHoverEvent(ev)) return true;
            }
        }
        return false;
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent ev) {
        for (int i = children.size() - 1; i >= 0; i--) {
            View c = children.get(i);
            if (c.getVisibility() == VISIBLE && c.dispatchGenericMotionEvent(ev)) return true;
        }
        return super.dispatchGenericMotionEvent(ev);
    }

    @Override
    public void addChildrenForAccessibility(ArrayList<View> outChildren) {
        if (getImportantForAccessibility() == IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS) return;
        for (View c : children) {
            if (c.getVisibility() != VISIBLE) continue;
            if (c.getImportantForAccessibility() != IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS) {
                outChildren.add(c);
                c.addChildrenForAccessibility(outChildren);
            }
        }
    }

    public boolean onRequestSendAccessibilityEvent(View child, AccessibilityEvent event) { return true; }
    public boolean requestSendAccessibilityEvent(View child, AccessibilityEvent event) {
        return onRequestSendAccessibilityEvent(child, event);
    }
    public void requestDisallowInterceptTouchEvent(boolean disallowIntercept) {}
    public void notifySubtreeAccessibilityStateChanged(View child, View source, int changeType) {}
}
