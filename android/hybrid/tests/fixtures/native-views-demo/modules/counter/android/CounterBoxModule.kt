package exact.local.counter

import android.widget.Button
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance
import exact.android.ExactNativeView

class CounterBoxInstance(
    module: CounterBoxModule,
    props: Map<String, String>,
    events: ExactNativeEvents,
) : ExactNativeInstance(events) {
    private val button = Button(module.androidContext)
    private var current = props["count"] ?: "0"

    override val view: ExactNativeView = button

    init {
        button.text = "Count $current"
        button.setOnClickListener { events.event("changed", "tap:$current") }
        events.intrinsicSize(260f,120f)
        events.load()
    }

    override fun setProps(props: Map<String, String>) {
        current = props["count"] ?: current
        events.intrinsicSize(260f, 100f + current.toFloat() * 20f)
        button.text = "Count $current"
    }
}

class CounterBoxModule(context: ExactModuleContext) : ExactModule(context) {
    override val views: Map<String, ExactNativeFactory> = mapOf(
        "counter-box" to ExactNativeFactory.of<CounterBoxModule> { mod, props, events ->
            CounterBoxInstance(mod, props, events)
        },
    )
}

fun exactModule(context: ExactModuleContext): ExactModule = CounterBoxModule(context)

suspend fun read(context: ExactModuleContext, label: String): String = "Hello $label"

suspend fun samples(context: ExactModuleContext, emit: suspend (String) -> Unit): String {
    emit("First")
    emit("Second")
    return "Finished"
}

suspend fun openPicker(context: ExactModuleContext): String {
    val request = android.content.Intent(android.content.Intent.ACTION_OPEN_DOCUMENT).apply {
        type = "image/*"
        addCategory(android.content.Intent.CATEGORY_OPENABLE)
    }
    val result = context.present(request)
    return if (result.resultCode == android.app.Activity.RESULT_OK) "Selected" else "Cancelled"
}
