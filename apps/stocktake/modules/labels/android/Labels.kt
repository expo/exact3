package exact.local.labels

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Color
import android.widget.ImageView
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance

private class Labels(context: ExactModuleContext) : ExactModule(context) {
    override val views = mapOf(
        "item-label" to ExactNativeFactory.of<Labels> { module, props, events ->
            ItemLabel(module.androidContext, events).apply { setProps(props) }
        },
    )
}

fun exactModule(context: ExactModuleContext): ExactModule = Labels(context)

private class ItemLabel(context: Context, events: ExactNativeEvents) : ExactNativeInstance(events) {
    override val view = ImageView(context)
    private var last: String? = null

    override fun setProps(props: Map<String, String>) {
        val code = props["code"] ?: return
        if (code == last || code.isEmpty()) return
        val size = 384
        val bits = QRCodeWriter().encode(code, BarcodeFormat.QR_CODE, size, size)
        val pixels = IntArray(size * size) { i ->
            if (bits[i % size, i / size]) Color.BLACK else Color.WHITE
        }
        view.setImageBitmap(Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888))
        view.contentDescription = "Product code $code"
        last = code
    }

    override fun destroy() {
        view.setImageDrawable(null)
    }
}
