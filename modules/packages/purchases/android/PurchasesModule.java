package dev.exact.modules.purchases;

import android.app.Activity;
import android.content.Intent;
import dev.exact.modules.ExactModules;

/**
 * Real Android Play Billing single-flight checkout bridge adapter for {@code @exact/purchases}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class PurchasesModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/purchases";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_pkg_purchases_core";

    public static final String ACTION_PLAY_BILLING_LAUNCH =
            "com.android.vending.billing.IN_APP_BILLING_PURCHASE";
    public static final String EXTRA_PRODUCT_ID = "productId";
    public static final String EXTRA_TRANSACTION_ID = "transactionId";

    private final Object lock = new Object();
    private boolean destroyed = false;
    private Long activeRequestId = null;
    private String activeProductId = null;
    private ExactModules.CompletionCallback activeCallback = null;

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

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (!"purchase".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown purchases operation: " + operation);
            return;
        }
        if (!context.foreground
                || (!context.userActivation
                        && context.origin != ExactModules.CallOrigin.USER_GESTURE)) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "purchase requires foreground user activation");
            return;
        }
        String productId = ExactModules.jsonStringField(argsJson, "productId");
        if (productId == null || productId.trim().isEmpty() || productId.length() > 256) {
            callback.onError("UnknownProduct", "productId must be 1..256 bytes");
            return;
        }

        final int requestCode;
        synchronized (lock) {
            if (destroyed) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED, "purchases destroyed");
                return;
            }
            if (activeRequestId != null) {
                callback.onError("Busy", "a purchase is already in flight");
                return;
            }
            activeRequestId = context.requestId;
            activeProductId = productId;
            activeCallback = callback;
            requestCode = registry.allocateRequestCode();
        }

        ExactModules.CallbackAuthority authority =
                new ExactModules.CallbackAuthority(
                        context.sessionId,
                        context.generation,
                        context.owner,
                        context.requestId,
                        context.parentLeaseId);
        registry.registerActivityResult(
                requestCode,
                authority,
                (auth, resultCode, data) -> finishPurchase(auth.requestId, resultCode, data));

        Intent billingIntent = new Intent(ACTION_PLAY_BILLING_LAUNCH);
        billingIntent.setPackage("com.android.vending");
        billingIntent.putExtra(EXTRA_PRODUCT_ID, productId);

        host.runOnUiThread(
                () -> {
                    try {
                        host.startActivityForResult(billingIntent, requestCode);
                    } catch (Throwable err) {
                        ExactModules.CompletionCallback failed = takeActive(context.requestId);
                        if (failed != null) {
                            failed.onError(
                                    "UnknownProduct",
                                    "Play Billing checkout unavailable: " + err.getMessage());
                        }
                    }
                });
    }

    private void finishPurchase(long requestId, int resultCode, Intent data) {
        String productId;
        ExactModules.CompletionCallback cb;
        synchronized (lock) {
            if (activeRequestId == null || activeRequestId != requestId) {
                return;
            }
            productId = activeProductId;
            cb = activeCallback;
            activeRequestId = null;
            activeProductId = null;
            activeCallback = null;
        }
        if (cb == null) {
            return;
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            cb.onError("UserCancelled", "Play Billing purchase cancelled");
            return;
        }
        String txId = data.getStringExtra(EXTRA_TRANSACTION_ID);
        if (txId == null || txId.isEmpty()) {
            cb.onError("UserCancelled", "Play Billing returned no transactionId");
            return;
        }
        String payload =
                "{\"transactionId\":"
                        + ExactModules.jsonEscape(txId)
                        + ",\"productId\":"
                        + ExactModules.jsonEscape(productId)
                        + "}";
        cb.onSuccess(payload);
    }

    private ExactModules.CompletionCallback takeActive(long requestId) {
        synchronized (lock) {
            if (activeRequestId != null && activeRequestId == requestId) {
                ExactModules.CompletionCallback cb = activeCallback;
                activeRequestId = null;
                activeProductId = null;
                activeCallback = null;
                return cb;
            }
            return null;
        }
    }

    @Override
    public void cancel(long requestId) {
        ExactModules.CompletionCallback cb = takeActive(requestId);
        if (cb != null) {
            cb.onError("UserCancelled", "purchase cancelled");
        }
    }

    @Override
    public void destroy(long sessionId) {
        ExactModules.CompletionCallback cb;
        synchronized (lock) {
            destroyed = true;
            cb = activeCallback;
            activeRequestId = null;
            activeProductId = null;
            activeCallback = null;
        }
        if (cb != null) {
            cb.onError("UserCancelled", "purchases destroyed");
        }
    }
}
