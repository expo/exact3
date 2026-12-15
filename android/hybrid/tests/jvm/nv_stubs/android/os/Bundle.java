package android.os;

import java.util.HashMap;
import java.util.Map;

public final class Bundle {
    private final Map<String, Object> map = new HashMap<>();
    public Bundle() {}
    public void putInt(String k, int v) { map.put(k, v); }
    public int getInt(String k, int def) {
        Object v = map.get(k);
        return v instanceof Integer ? (Integer) v : def;
    }
    public void putString(String k, String v) { map.put(k, v); }
    public String getString(String k) {
        Object v = map.get(k);
        return v instanceof String ? (String) v : null;
    }
}
