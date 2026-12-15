package android.content;

import android.content.res.Resources;
import android.view.accessibility.AccessibilityManager;

public class Context {
    public static final String ACCESSIBILITY_SERVICE = "accessibility";
    private final Resources resources = new Resources();
    private final AccessibilityManager accessibilityManager = new AccessibilityManager();
    private String pkg = "dev.exact.test";

    public Resources getResources() { return resources; }
    public String getPackageName() { return pkg; }
    public void setPackageNameForTest(String name) { pkg = name; }
    public AccessibilityManager getAccessibilityManagerForTest() { return accessibilityManager; }

    public Object getSystemService(String name) {
        if (ACCESSIBILITY_SERVICE.equals(name)) return accessibilityManager;
        return null;
    }

    @SuppressWarnings("unchecked")
    public <T> T getSystemService(Class<T> serviceClass) {
        if (AccessibilityManager.class.equals(serviceClass)) return (T) accessibilityManager;
        return null;
    }
}
