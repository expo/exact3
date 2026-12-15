package android.view;

public class KeyEvent {
    public static final int ACTION_DOWN = 0;
    public static final int ACTION_UP = 1;
    private final int action;
    private final int keyCode;
    public KeyEvent(int action, int keyCode) {
        this.action = action;
        this.keyCode = keyCode;
    }
    public int getAction() { return action; }
    public int getKeyCode() { return keyCode; }
}
