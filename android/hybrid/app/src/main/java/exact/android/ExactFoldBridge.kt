package exact.android

import android.app.Activity
import android.graphics.Rect
import java.lang.reflect.Proxy
import kotlin.math.roundToInt

/**
 * Zero-AAR reflective bridge over Android 12L+ bootclasspath
 * `androidx.window.extensions.WindowExtensionsProvider` / `WindowLayoutComponent`
 * (`LLP 1212.003` D3).
 *
 * Emits `(dualScreen, hingeXDp, hingeWDp)` relative to the Activity window whenever a
 * vertical separating or half-opened `FoldingFeature` is reported; clean no-op on phones
 * and devices without Window Extensions (0 B external Jetpack AARs).
 */
class ExactFoldBridge(
    private val activity: Activity,
    private val onFoldChanged: (dualScreen: Boolean, hingeXDp: Int, hingeWDp: Int) -> Unit,
) {
    private var layoutComponent: Any? = null
    private var listenerProxy: Any? = null
    private var removeMethod: java.lang.reflect.Method? = null

    fun start() {
        try {
            val providerCls = Class.forName("androidx.window.extensions.WindowExtensionsProvider")
            val getExt = providerCls.getMethod("getWindowExtensions")
            val extensions = getExt.invoke(null) ?: return
            val getLayout = extensions.javaClass.getMethod("getWindowLayoutComponent")
            val component = getLayout.invoke(extensions) ?: return

            // Prefer Extensions v2+ `androidx.window.extensions.core.util.function.Consumer`
            // (Android 13+), falling back to `java.util.function.Consumer` (Android 12L).
            val consumerCls = try {
                Class.forName("androidx.window.extensions.core.util.function.Consumer")
            } catch (_: ClassNotFoundException) {
                Class.forName("java.util.function.Consumer")
            }
            val addMethod = try {
                component.javaClass.getMethod(
                    "addWindowLayoutInfoListener",
                    android.content.Context::class.java,
                    consumerCls,
                )
            } catch (_: NoSuchMethodException) {
                component.javaClass.getMethod(
                    "addWindowLayoutInfoListener",
                    Activity::class.java,
                    consumerCls,
                )
            }
            val remMethod = component.javaClass.getMethod(
                "removeWindowLayoutInfoListener",
                consumerCls,
            )
            val proxy = Proxy.newProxyInstance(
                consumerCls.classLoader,
                arrayOf(consumerCls),
            ) { _, method, args ->
                if (method.name == "accept" && args != null && args.isNotEmpty()) {
                    handleLayoutInfo(args[0])
                }
                null
            }
            addMethod.invoke(component, activity, proxy)
            layoutComponent = component
            listenerProxy = proxy
            removeMethod = remMethod
        } catch (_: Throwable) {
            // Non-foldable or platform without bootclasspath WindowExtensions: clean no-op.
        }
    }

    fun stop() {
        val component = layoutComponent ?: return
        val proxy = listenerProxy ?: return
        val rem = removeMethod ?: return
        layoutComponent = null
        listenerProxy = null
        removeMethod = null
        try {
            rem.invoke(component, proxy)
        } catch (_: Throwable) {
        }
    }

    private fun handleLayoutInfo(info: Any?) {
        if (info == null) return
        try {
            val features = info.javaClass.getMethod("getDisplayFeatures").invoke(info) as? List<*>
                ?: return
            val density = activity.resources.displayMetrics.density.coerceAtLeast(1f)
            var dual = false
            var hingeX = 0
            var hingeW = 0
            for (feature in features) {
                if (feature == null) continue
                val cls = feature.javaClass
                val bounds = runCatching { cls.getMethod("getBounds").invoke(feature) as? Rect }
                    .getOrNull() ?: continue
                // Only vertical folds (height > width) split horizontal side-by-side columns.
                if (bounds.height() <= bounds.width()) continue
                // `FoldingFeature.STATE_HALF_OPENED == 2` or physical hinge (`TYPE_HINGE == 2`).
                val type = runCatching { cls.getMethod("getType").invoke(feature) as? Int }
                    .getOrNull() ?: 0
                val state = runCatching { cls.getMethod("getState").invoke(feature) as? Int }
                    .getOrNull() ?: 0
                if (type == 2 || state == 2) {
                    dual = true
                    hingeX = (bounds.left / density).roundToInt().coerceAtLeast(0)
                    hingeW = (bounds.width() / density).roundToInt().coerceAtLeast(0)
                    break
                }
            }
            onFoldChanged(dual, hingeX, hingeW)
        } catch (_: Throwable) {
        }
    }
}
