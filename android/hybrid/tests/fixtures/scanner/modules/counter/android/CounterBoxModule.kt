package exact.local.counter

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.ImageButton
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.google.zxing.qrcode.QRCodeWriter

private class Scanner(context: ExactModuleContext) : ExactModule(context) {
    val image = makeImage()
    override val views = mapOf(
        "counter-box" to ExactNativeFactory.of<Scanner> { module, _, events ->
            ScannerWidget(module, false, events)
        },
        "preview-box" to ExactNativeFactory.of<Scanner>(separateSurface = true) { module, _, events ->
            ScannerWidget(module, true, events)
        },
    )
}

private fun makeImage(): Bitmap {
    val bits = QRCodeWriter().encode("SHOP-42", BarcodeFormat.QR_CODE, 132, 132)
    val pixels = IntArray(132 * 132) { pos -> if (bits[pos % 132, pos / 132]) Color.BLACK else Color.WHITE }
    return Bitmap.createBitmap(pixels, 132, 132, Bitmap.Config.ARGB_8888)
}

private class ScannerWidget(
    module: Scanner,
    private val separate: Boolean,
    events: ExactNativeEvents,
) : ExactNativeInstance(events) {
    private val image = module.image
    override val view: View = if (separate) {
        SurfaceView(module.androidContext).apply {
            holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {}
                override fun surfaceChanged(holder: SurfaceHolder, fmt: Int, width: Int, height: Int) {
                    val canvas = holder.lockCanvas() ?: return
                    try {
                        canvas.drawColor(Color.rgb(235, 215, 198))
                        val box = Rect(22, 10, height - 12, height - 24)
                        canvas.drawBitmap(image, null, box, null)
                    } finally {
                        holder.unlockCanvasAndPost(canvas)
                    }
                }
                override fun surfaceDestroyed(holder: SurfaceHolder) {}
            })
        }
    } else {
        ImageButton(module.androidContext).apply {
            setBackgroundColor(Color.rgb(211, 227, 223))
            setImageBitmap(image)
            scaleType = android.widget.ImageView.ScaleType.FIT_START
        }
    }

    init {
        view.contentDescription = if (separate) "Separate QR" else "Ordinary QR"
        view.setOnClickListener { events.event("changed", if (separate) "separate" else "ordinary") }
        view.setOnTouchListener { _, e ->
            if (e.actionMasked == MotionEvent.ACTION_CANCEL) android.util.Log.i("D5", "cancel")
            false
        }
    }

    override fun setProps(props: Map<String, String>) {}

    override fun command(name: String, arguments: Map<String, Any?>) {
        check(name == "highlight")
        events.event("changed", "highlighted")
        (view.context as android.app.Activity).requestedOrientation =
            android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
    }
}

fun exactModule(context: ExactModuleContext) : ExactModule = Scanner(context)

suspend fun read(context: ExactModuleContext, label: String): String {
    val image = makeImage()
    val pixels = IntArray(132 * 132)
    image.getPixels(pixels, 0, 132, 0, 0, 132, 132)
    val bitmap = BinaryBitmap(HybridBinarizer(RGBLuminanceSource(132, 132, pixels)))
    return label + " " + QRCodeReader().decode(bitmap).text
}

suspend fun samples(context: ExactModuleContext, emit: suspend (String) -> Unit): String {
    emit("First")
    emit("Second")
    return "Finished"
}
