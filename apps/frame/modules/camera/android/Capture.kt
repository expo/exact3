package exact.local.camera

import android.graphics.Matrix
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.MeteringRectangle
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.util.Size
import android.view.Surface
import android.view.TextureView
import kotlin.math.max
import kotlin.math.min

/** A single preview session. The camera thread owns the device, session and output surface. */
internal class Capture(private val preview: TextureView) : TextureView.SurfaceTextureListener {
    private val main = Handler(Looper.getMainLooper())
    private val manager = preview.context.getSystemService(CameraManager::class.java)
    private val thread = HandlerThread("Frame.camera").apply { start() }
    private val worker = Handler(thread.looper)
    private var opened = false
    private var camera: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var surface: Surface? = null
    private lateinit var lens: CameraCharacteristics
    private lateinit var size: Size
    private var angle = 0
    private var active = true
    private var configured = false
    private var ready = false
    private var notify: ((Boolean) -> Unit)? = null
    private val timeout = Runnable { notify?.invoke(false) }

    fun start(result: (Boolean) -> Unit) {
        notify = result
        main.postDelayed(timeout, 10_000)
        preview.surfaceTextureListener = this
        preview.surfaceTexture?.let { onSurfaceTextureAvailable(it, preview.width, preview.height) }
    }

    override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
        worker.post {
            attempt {
                val id = manager.cameraIdList.first {
                    manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] ==
                        CameraCharacteristics.LENS_FACING_BACK
                }
                lens = manager.getCameraCharacteristics(id)
                angle = lens[CameraCharacteristics.SENSOR_ORIENTATION] ?: 0
                val sizes = checkNotNull(lens[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP])
                    .getOutputSizes(SurfaceTexture::class.java)
                size = sizes.filter { it.width <= 1920 && it.height <= 1080 }
                    .maxByOrNull { it.width * it.height } ?: sizes.minBy { it.width * it.height }
                texture.setDefaultBufferSize(size.width, size.height)
                surface = Surface(texture)
                main.post {
                    if (notify != null) {
                        configured = true
                        align()
                    }
                }
                manager.openCamera(id, deviceEvents, worker)
                opened = true
            }
        }
    }

    private fun attempt(action: () -> Unit) {
        if (!active) return
        try {
            action()
        } catch (_: Exception) {
            main.post { notify?.invoke(false) }
        }
    }

    private val deviceEvents = object : CameraDevice.StateCallback() {
        override fun onOpened(device: CameraDevice) {
            if (!active) return device.close()
            camera = device
            attempt {
                val output = OutputConfiguration(checkNotNull(surface))
                device.createCaptureSession(SessionConfiguration(
                    SessionConfiguration.SESSION_REGULAR, listOf(output), { worker.post(it) }, sessionEvents,
                ))
            }
        }

        override fun onDisconnected(device: CameraDevice) {
            device.close()
            main.post { notify?.invoke(false) }
        }

        override fun onError(device: CameraDevice, error: Int) = onDisconnected(device)

        override fun onClosed(device: CameraDevice) {
            opened = false
            if (!active) thread.quitSafely()
        }
    }

    private val sessionEvents = object : CameraCaptureSession.StateCallback() {
        override fun onConfigured(value: CameraCaptureSession) {
            if (!active) return value.close()
            session = value
            attempt {
                val request = checkNotNull(camera).createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
                request.addTarget(checkNotNull(surface))
                value.setRepeatingRequest(request.build(), null, worker)
                // A reused TextureView can still hold the previous session's last frame.
                main.post { ready = notify != null }
            }
        }

        override fun onConfigureFailed(value: CameraCaptureSession) {
            main.post { notify?.invoke(false) }
        }
    }

    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {
        if (ready) {
            ready = false
            main.removeCallbacks(timeout)
            notify?.invoke(true)
        }
    }

    override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
        notify?.invoke(false)
        return true
    }

    override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) {
        if (configured) align()
    }

    // Camera2 orients TextureView content for the natural display orientation.
    private fun align() {
        val w = preview.width.toFloat()
        val h = preview.height.toFloat()
        if (w <= 0f || h <= 0f) return
        val rotation = (preview.display?.rotation ?: return) * 90
        val naturalW = if (angle % 180 == 0) size.width else size.height
        val naturalH = if (angle % 180 == 0) size.height else size.width
        val factor = if (rotation % 180 == 0) max(w / naturalW, h / naturalH)
            else max(h / naturalW, w / naturalH)
        preview.setTransform(Matrix().apply {
            setScale(naturalW * factor / w, naturalH * factor / h, w / 2, h / 2)
            postRotate(-rotation.toFloat(), w / 2, h / 2)
        })
    }

    fun focus(x: Float, y: Float) {
        val point = floatArrayOf(x, y)
        val inverse = Matrix()
        if (!preview.getTransform(Matrix()).invert(inverse)) return
        inverse.mapPoints(point)
        point[0] /= preview.width
        point[1] /= preview.height
        Matrix().apply { setRotate(-angle.toFloat(), .5f, .5f) }.mapPoints(point)
        worker.post {
            val device = camera ?: return@post
            val current = session ?: return@post
            val sensor = lens[CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE] ?: return@post
            if ((lens[CameraCharacteristics.CONTROL_MAX_REGIONS_AF] ?: 0) == 0) return@post
            val modes = lens[CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES] ?: return@post
            if (CaptureRequest.CONTROL_AF_MODE_AUTO !in modes) return@post
            val scale = min(sensor.width().toFloat() / size.width, sensor.height().toFloat() / size.height)
            val cx = sensor.centerX() + ((point[0] - .5f) * size.width * scale).toInt()
            val cy = sensor.centerY() + ((point[1] - .5f) * size.height * scale).toInt()
            val r = max(1, sensor.width() / 20)
            val area = Rect(cx - r, cy - r, cx + r, cy + r)
            if (!area.intersect(sensor)) return@post
            attempt {
                val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
                request.addTarget(checkNotNull(surface))
                request.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
                request.set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(MeteringRectangle(area, 1000)))
                current.setRepeatingRequest(request.build(), null, worker)
                request.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                current.capture(request.build(), null, worker)
            }
        }
    }

    fun close() {
        notify = null
        main.removeCallbacks(timeout)
        preview.surfaceTextureListener = null
        worker.post {
            active = false
            session?.close()
            camera?.close()
            surface?.release()
            if (!opened) thread.quitSafely()
        }
    }
}
