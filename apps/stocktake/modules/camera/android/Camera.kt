package exact.local.camera

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.media.Image
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.MultiFormatReader
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance

suspend fun requestCamera(context: ExactModuleContext): Boolean =
    context.requestPermission(android.Manifest.permission.CAMERA)

private class Scanner(context: ExactModuleContext) : ExactModule(context) {
    override val views = mapOf(
        "camera-box" to ExactNativeFactory.of<Scanner>(separateSurface = true) { module, _, events ->
            CameraBox(module.androidContext, events)
        },
    )
}

fun exactModule(context: ExactModuleContext): ExactModule = Scanner(context)

private class CameraBox(context: Context, events: ExactNativeEvents) :
    ExactNativeInstance(events), SurfaceHolder.Callback {
    private val manager = context.getSystemService(CameraManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private var capture: Capture? = null
    override val view = SurfaceView(context).apply {
        contentDescription = "Product scanner"
    }

    init {
        view.holder.setFixedSize(640, 480)
        view.holder.addCallback(this)
    }

    override fun setProps(props: Map<String, String>) {}

    override fun surfaceCreated(holder: SurfaceHolder) {
        val camera = try {
            manager?.cameraIdList?.firstOrNull { id ->
                manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING) ==
                    CameraCharacteristics.LENS_FACING_BACK
            }
        } catch (_: Exception) {
            null
        }
        if (camera == null) {
            events.event("unavailable", "No camera")
            return
        }
        val current = Capture(holder.surface)
        capture = current
        try {
            checkNotNull(manager).openCamera(camera, current, main)
        } catch (_: Exception) {
            current.fail()
        }
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        capture?.close()
    }

    override fun destroy() {
        view.holder.removeCallback(this)
        capture?.close()
    }

    // Camera callbacks and retirement share the owner thread. Only frame decoding
    // happens off-thread. A late result must still refer to the same surface.
    private inner class Capture(val surface: Surface) : CameraDevice.StateCallback() {
        private val decoder = HandlerThread("QR").apply { start() }
        private val frames = Handler(decoder.looper)
        private val reader = ImageReader.newInstance(640, 480, ImageFormat.YUV_420_888, 2)
        private var camera: CameraDevice? = null
        @Volatile var scanned = false

        override fun onOpened(device: CameraDevice) {
            if (capture !== this) return device.close()
            camera = device
            reader.setOnImageAvailableListener({ source ->
                source.acquireLatestImage()?.use { image ->
                    if (!scanned) decode(image)
                }
            }, frames)
            val targets = listOf(surface, reader.surface)
            try {
                val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                    targets.forEach { addTarget(it) }
                }.build()
                device.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) {
                        if (capture !== this@Capture) return session.close()
                        try {
                            session.setRepeatingRequest(request, null, main)
                        } catch (_: Exception) {
                            fail()
                        }
                    }

                    override fun onConfigureFailed(session: CameraCaptureSession) = fail()
                }, main)
            } catch (_: Exception) {
                fail()
            }
        }

        private fun decode(image: Image) {
            val y = image.planes[0]
            val width = image.width
            val height = image.height
            val pixels = ByteArray(width * height)
            val bytes = y.buffer
            for (row in 0 until height) {
                bytes.position(row * y.rowStride)
                bytes.get(pixels, row * width, width)
            }
            val plane = PlanarYUVLuminanceSource(pixels, width, height, 0, 0, width, height, false)
            val bitmap = BinaryBitmap(HybridBinarizer(plane))
            val result = try {
                MultiFormatReader().decode(bitmap, mapOf(DecodeHintType.TRY_HARDER to true)).text
            } catch (_: ReaderException) {
                // Synthetic fixed-focus cameras can return a perfectly isolated symbol.
                try {
                    MultiFormatReader().decode(bitmap, mapOf(DecodeHintType.PURE_BARCODE to true)).text
                } catch (_: ReaderException) {
                    return
                }
            }
            scanned = true
            main.post { if (capture === this) events.event("scanned", result) }
        }

        override fun onDisconnected(device: CameraDevice) {
            device.close()
            fail()
        }

        override fun onError(device: CameraDevice, error: Int) = onDisconnected(device)

        fun fail() {
            if (capture === this) {
                close()
                events.event("unavailable", "Camera unavailable")
            }
        }

        fun close() {
            capture = null
            camera?.close()
            reader.setOnImageAvailableListener(null, null)
            frames.post {
                reader.close()
                decoder.quitSafely()
            }
        }
    }
}
