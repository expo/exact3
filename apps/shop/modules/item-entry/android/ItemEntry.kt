package exact.local.item_entry

import android.text.InputType
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance

fun exactModule(context: ExactModuleContext): ExactModule = object : ExactModule(context) {
    override val views = mapOf(
        "item-entry" to ExactNativeFactory { module, props, events -> ItemEntry(module, props, events) },
    )
}

private class ItemEntry(module: ExactModule, props: Map<String, String>, events: ExactNativeEvents) :
    ExactNativeInstance(events) {
    private val field = EditText(module.androidContext).apply {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        isSingleLine = true
        imeOptions = EditorInfo.IME_ACTION_SEARCH
        setOnEditorActionListener { _, action, key ->
            val search = action == EditorInfo.IME_ACTION_SEARCH
            val enter = key?.keyCode == KeyEvent.KEYCODE_ENTER
            if ((search && key == null) || (enter && key.action == KeyEvent.ACTION_UP)) submit()
            search || enter
        }
    }

    override val view = LinearLayout(module.androidContext).apply {
        addView(field, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f))
        addView(Button(context).apply {
            text = "Search"
            setOnClickListener { submit() }
        })
    }

    init {
        setProps(props)
    }

    private fun submit() {
        events.event("entered", field.text.toString())
    }

    override fun setProps(props: Map<String, String>) {
        field.hint = props.getValue("prompt")
    }

    override fun destroy() {
        field.setOnEditorActionListener(null)
    }
}
