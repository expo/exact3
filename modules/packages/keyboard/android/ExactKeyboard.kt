// Native Android session adapter for `@exact/keyboard`
// (LLP 1172.008 E2/E3/E7/E12, LLP 1209.003 D1).
// Implements the generated `ExactKeyboardCoreSlice`. The host owns one inset dispatcher per
// root view, installed once as that view's inset listener and animation callback; sessions
// join and leave it and never replace or clear the view's callbacks (zero globals, P12).
package exact.modules.exact_keyboard

import android.view.View
import android.view.Window
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import exact.runtime.CallContext
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine

/** Keyboard geometry in density-independent pixels, as a session receives it. */
fun interface KeyboardInsetsListener {
    fun onKeyboard(visible: Boolean, heightDp: Long, durationMs: Long)
}

/**
 * Host-owned fan-out of one root view's IME insets to every session bound to that view.
 * The host calls [install] once on the UI thread; it is the view's only inset listener and
 * animation callback, so sessions on the same view never overwrite each other.
 */
class KeyboardInsetsDispatcher(private val rootView: View) {
    private val listeners = CopyOnWriteArrayList<KeyboardInsetsListener>()

    fun install() {
        ViewCompat.setOnApplyWindowInsetsListener(rootView) { view, insets ->
            val visible = insets.isVisible(WindowInsetsCompat.Type.ime())
            dispatch(if (visible) imeDp(insets) else 0L, 0L)
            ViewCompat.onApplyWindowInsets(view, insets)
        }
        ViewCompat.setWindowInsetsAnimationCallback(
            rootView,
            object : WindowInsetsAnimationCompat.Callback(
                WindowInsetsAnimationCompat.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE,
            ) {
                override fun onProgress(
                    insets: WindowInsetsCompat,
                    runningAnimations: MutableList<WindowInsetsAnimationCompat>,
                ): WindowInsetsCompat {
                    val durationMs = runningAnimations
                        .firstOrNull { (it.typeMask and WindowInsetsCompat.Type.ime()) != 0 }
                        ?.durationMillis
                        ?.coerceIn(0L, 2000L)
                        ?: 0L
                    dispatch(imeDp(insets), durationMs)
                    return insets
                }
            },
        )
    }

    fun add(listener: KeyboardInsetsListener) {
        listeners.addIfAbsent(listener)
    }

    fun remove(listener: KeyboardInsetsListener) {
        listeners.remove(listener)
    }

    /** `ime.bottom` is in physical pixels; sessions receive dp. */
    private fun imeDp(insets: WindowInsetsCompat): Long {
        val density = rootView.resources.displayMetrics.density.takeIf { it > 0f } ?: 1f
        val px = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
        return (px / density).toLong().coerceIn(0L, 4096L)
    }

    private fun dispatch(heightDp: Long, durationMs: Long) {
        for (listener in listeners) {
            listener.onKeyboard(heightDp > 0L, heightDp, durationMs)
        }
    }
}

/**
 * Session-scoped Android IME keyboard adapter for `@exact/keyboard`, bound to one window's
 * root view through the host's [KeyboardInsetsDispatcher].
 */
class ExactKeyboardSession(
    private val window: Window,
    private val rootView: View,
    private val dispatcher: KeyboardInsetsDispatcher,
) : ExactKeyboardCoreSlice, AutoCloseable {
    companion object {
        const val PACKAGE_ID: String = "@exact/keyboard"
        const val SLICE_NAME: String = "core"
    }

    private val destroyed = AtomicBoolean(false)
    private val latestMetrics = AtomicReference(
        KeyboardMetrics(visible = false, heightPx = 0L, durationMs = 0L),
    )
    private val subscribers = CopyOnWriteArrayList<(KeyboardMetrics) -> Unit>()
    private val accessoryItems = AtomicReference<List<String>>(emptyList())
    private val insetsListener = KeyboardInsetsListener { visible, heightDp, durationMs ->
        publish(KeyboardMetrics(visible = visible, heightPx = heightDp, durationMs = durationMs))
    }

    init {
        dispatcher.add(insetsListener)
    }

    override suspend fun dismiss(context: CallContext, args: ExactKeyboard_DismissArgs) {
        ensureAlive()
        require(context.foreground) {
            "FOREGROUND_REQUIRED: dismiss requires foreground session state"
        }
        suspendCancellableCoroutine { cont ->
            val settled = AtomicBoolean(false)
            val action = Runnable {
                if (!settled.compareAndSet(false, true)) return@Runnable
                if (!cont.isActive) return@Runnable
                if (destroyed.get()) {
                    cont.resumeWithException(IllegalStateException("$PACKAGE_ID session is destroyed"))
                    return@Runnable
                }
                try {
                    // Focus may move between the call and this frame, and sessions can
                    // share a window: hide the keyboard only for a view this session owns.
                    if (ownsFocus(window.currentFocus, rootView)) {
                        WindowInsetsControllerCompat(window, rootView)
                            .hide(WindowInsetsCompat.Type.ime())
                        publish(KeyboardMetrics(visible = false, heightPx = 0L, durationMs = 0L))
                    }
                    cont.resume(Unit)
                } catch (e: RuntimeException) {
                    cont.resumeWithException(e)
                }
            }
            var detachListener: View.OnAttachStateChangeListener? = null
            val wrappedAction = Runnable {
                detachListener?.let { rootView.removeOnAttachStateChangeListener(it) }
                action.run()
            }
            val listener = object : View.OnAttachStateChangeListener {
                override fun onViewAttachedToWindow(v: View) {}
                override fun onViewDetachedFromWindow(v: View) {
                    rootView.removeOnAttachStateChangeListener(this)
                    rootView.removeCallbacks(wrappedAction)
                    if (settled.compareAndSet(false, true) && cont.isActive) {
                        cont.resumeWithException(
                            IllegalStateException("$PACKAGE_ID root view detached before dismiss ran"),
                        )
                    }
                }
            }
            detachListener = listener
            cont.invokeOnCancellation {
                settled.set(true)
                rootView.removeOnAttachStateChangeListener(listener)
                rootView.removeCallbacks(wrappedAction)
            }
            rootView.addOnAttachStateChangeListener(listener)
            val posted = rootView.post(wrappedAction)
            if (!posted) {
                rootView.removeOnAttachStateChangeListener(listener)
                if (settled.compareAndSet(false, true) && cont.isActive) {
                    cont.resumeWithException(
                        IllegalStateException("$PACKAGE_ID root view is detached"),
                    )
                }
            }
        }
    }

    fun setAccessoryItems(items: List<String>) {
        ensureAlive()
        accessoryItems.set(items.toList())
    }

    fun currentMetrics(): KeyboardMetrics {
        ensureAlive()
        return latestMetrics.get()
    }

    fun subscribeMetrics(listener: (KeyboardMetrics) -> Unit) {
        ensureAlive()
        subscribers.add(listener)
    }

    override fun destroy(sessionId: Long) {
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        subscribers.clear()
        accessoryItems.set(emptyList())
        // The dispatcher fans out on the UI thread; leave it there, or at once when the
        // view is detached and its queue will never run.
        if (!rootView.post { dispatcher.remove(insetsListener) }) {
            dispatcher.remove(insetsListener)
        }
    }

    override fun close() = destroy(0L)

    private fun publish(metrics: KeyboardMetrics) {
        if (destroyed.get()) return
        latestMetrics.set(metrics)
        for (listener in subscribers) {
            listener(metrics)
        }
    }

    private fun ensureAlive() {
        check(!destroyed.get()) { "$PACKAGE_ID session is destroyed" }
    }
}

/** True when [focused] is [root] or lies inside it. */
internal fun ownsFocus(focused: View?, root: View): Boolean {
    var at: View? = focused
    while (at != null) {
        if (at === root) return true
        at = at.parent as? View
    }
    return false
}
