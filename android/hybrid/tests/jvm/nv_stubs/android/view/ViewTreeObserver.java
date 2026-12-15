package android.view;

import java.util.ArrayList;
import java.util.List;

public final class ViewTreeObserver {
    public interface OnGlobalLayoutListener {
        void onGlobalLayout();
    }

    private final List<OnGlobalLayoutListener> listeners = new ArrayList<>();
    private boolean alive = true;

    public boolean isAlive() { return alive; }
    public void addOnGlobalLayoutListener(OnGlobalLayoutListener l) {
        if (l != null && !listeners.contains(l)) listeners.add(l);
    }
    public void removeOnGlobalLayoutListener(OnGlobalLayoutListener l) {
        listeners.remove(l);
    }
    public int listenerCountForTest() { return listeners.size(); }
    public void dispatchOnGlobalLayout() {
        for (OnGlobalLayoutListener l : new ArrayList<>(listeners)) {
            l.onGlobalLayout();
        }
    }
}
