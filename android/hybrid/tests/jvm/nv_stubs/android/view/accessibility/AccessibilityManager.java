package android.view.accessibility;

import java.util.ArrayList;
import java.util.List;

public class AccessibilityManager {
    public interface AccessibilityStateChangeListener {
        void onAccessibilityStateChanged(boolean enabled);
    }

    private boolean enabled = false;
    private boolean touchExplorationEnabled = false;
    private final List<AccessibilityStateChangeListener> listeners = new ArrayList<>();
    public final List<AccessibilityEvent> sentEvents = new ArrayList<>();

    public boolean isEnabled() { return enabled; }
    public boolean isTouchExplorationEnabled() { return touchExplorationEnabled; }

    public boolean addAccessibilityStateChangeListener(AccessibilityStateChangeListener l) {
        if (l != null && !listeners.contains(l)) listeners.add(l);
        return true;
    }

    public boolean removeAccessibilityStateChangeListener(AccessibilityStateChangeListener l) {
        return listeners.remove(l);
    }

    public int listenerCountForTest() { return listeners.size(); }

    public void setEnabledForTest(boolean on) {
        this.enabled = on;
        for (AccessibilityStateChangeListener l : new ArrayList<>(listeners)) {
            l.onAccessibilityStateChanged(on);
        }
    }

    public void setTouchExplorationEnabledForTest(boolean on) {
        this.touchExplorationEnabled = on;
    }

    public void sendAccessibilityEvent(AccessibilityEvent e) {
        if (e != null) sentEvents.add(e);
    }
}
