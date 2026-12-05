package dev.exact.modules.keyboard;

import android.app.Activity;
import android.content.Context;
import android.graphics.Insets;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.InputMethodManager;
import dev.exact.modules.ExactModules;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android WindowInsets.Type.ime() and InputMethodManager adapter for {@code @exact/keyboard}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class KeyboardModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/keyboard";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_pkg_keyboard_core";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);

    @Override
    public String packageId() {
        return PACKAGE_ID;
    }

    @Override
    public String sliceName() {
        return SLICE_NAME;
    }

    @Override
    public String linkSymbol() {
        return LINK_SYMBOL;
    }

    public int readImeHeightPx(Activity activity) {
        if (activity == null) {
            return 0;
        }
        Window window = activity.getWindow();
        View decor = window != null ? window.getDecorView() : null;
        WindowInsets insets = decor != null ? decor.getRootWindowInsets() : null;
        if (insets == null) {
            return 0;
        }
        Insets ime = insets.getInsets(WindowInsets.Type.ime());
        return Math.max(0, Math.min(4096, ime.bottom));
    }

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (destroyed.get()) {
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "keyboard adapter destroyed");
            return;
        }
        if (!"dismiss".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown keyboard operation: " + operation);
            return;
        }
        if (!context.foreground) {
            callback.onError("ForegroundRequired", "keyboard dismiss requires a foreground session");
            return;
        }
        host.runOnUiThread(
                () -> {
                    if (destroyed.get()) {
                        callback.onError(
                                ExactModules.ModuleCallException.CANCELLED, "keyboard destroyed");
                        return;
                    }
                    Activity activity = host.getActivity();
                    if (activity != null) {
                        Window window = activity.getWindow();
                        View decor = window != null ? window.getDecorView() : null;
                        WindowInsetsController controller =
                                decor != null ? decor.getWindowInsetsController() : null;
                        if (controller != null) {
                            controller.hide(WindowInsets.Type.ime());
                        }
                        InputMethodManager imm =
                                (InputMethodManager)
                                        activity.getSystemService(Context.INPUT_METHOD_SERVICE);
                        View focus = activity.getCurrentFocus();
                        View tokenHost = focus != null ? focus : decor;
                        if (imm != null && tokenHost != null && tokenHost.getWindowToken() != null) {
                            imm.hideSoftInputFromWindow(tokenHost.getWindowToken(), 0);
                        }
                    }
                    callback.onSuccess("null");
                });
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
    }
}
