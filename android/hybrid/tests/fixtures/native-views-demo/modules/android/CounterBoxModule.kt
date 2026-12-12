package demo.nativeviews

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
        button.setOnClickListener { events.message("tap:$current") }
        events.load()
    }

    override fun setProps(props: Map<String, String>) {
        current = props["count"] ?: current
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
