@file:Suppress("DEPRECATION")

package io.github.behzade.farcaster.mobile

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageFormat
import android.graphics.Paint
import android.graphics.Path
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.hardware.Camera
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import java.io.IOException
import java.util.concurrent.Executors
import kotlin.math.roundToInt

class PairingScannerActivity : Activity(), SurfaceHolder.Callback {
    private companion object {
        const val CAMERA_PERMISSION = 1
        val ACCENT = 0xffa3b86c.toInt()
        val PILL_TEXT = 0xffd6caad.toInt()
        val PILL_STATES = arrayOf(intArrayOf(android.R.attr.state_activated), intArrayOf())
        const val SCANNER_UNAVAILABLE = "The QR scanner is unavailable. Paste the pairing URL instead."

        @JvmStatic
        private external fun nativeDecodePairingQr(frame: ByteArray, width: Int, height: Int): String?
    }

    private val decoder = Executors.newSingleThreadExecutor()
    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) = Unit
        override fun onDisplayRemoved(id: Int) = Unit
        override fun onDisplayChanged(id: Int) {
            if (windowManager.defaultDisplay.displayId == id) updatePreviewOrientation()
        }
    }

    private lateinit var surface: PreviewSurface
    private lateinit var flash: Button
    private var preview: SurfaceHolder? = null
    private var camera: Camera? = null
    private var previewSize: Camera.Size? = null
    private var cameraOrientation = 0
    private var previewOrientation = -1
    private var resumed = false
    private var decodeInFlight = false
    private var nextDecode = 0L

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        try {
            System.loadLibrary("farcaster_mobile_core")
        } catch (_: LinkageError) {
            fail(SCANNER_UNAVAILABLE)
            return
        }

        val layout = FrameLayout(this)
        layout.setBackgroundColor(Color.BLACK)
        surface = PreviewSurface()
        surface.holder.addCallback(this)
        layout.addView(surface, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
        layout.addView(ReticleView(), FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))

        val label = TextView(this).apply {
            text = "Point the camera at the Farcaster pairing QR code"
            setTextColor(PILL_TEXT)
            setShadowLayer(dp(2).toFloat(), 0f, dp(1).toFloat(), 0xaa000000.toInt())
            textSize = 16f
            gravity = Gravity.CENTER
        }
        layout.addView(label, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.TOP))

        val controls = LinearLayout(this).apply { gravity = Gravity.CENTER }
        controls.addView(pill("Cancel").apply { setOnClickListener { finish() } })
        flash = pill("Flash off").apply {
            visibility = View.GONE
            setOnClickListener { toggleFlash() }
        }
        controls.addView(flash, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(12) })
        layout.addView(controls, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
        applyEdgeToEdge(layout, label, controls)
        setContentView(layout)
        layout.requestApplyInsets()
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_PERMISSION)
        }
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).roundToInt()

    private fun pill(label: String): Button {
        val shape = GradientDrawable().apply {
            color = ColorStateList(PILL_STATES, intArrayOf(0x33a3b86c, 0xcc222321.toInt()))
            cornerRadius = dp(32).toFloat()
            setStroke(dp(1), ColorStateList(PILL_STATES, intArrayOf(ACCENT, 0x55d6caad)))
        }
        return Button(this).apply {
            background = RippleDrawable(ColorStateList.valueOf(0x33d6caad), shape, null)
            isAllCaps = false
            text = label
            contentDescription = label
            setTextColor(ColorStateList(PILL_STATES, intArrayOf(ACCENT, PILL_TEXT)))
            textSize = 16f
            minHeight = dp(48)
            setPadding(dp(20), dp(10), dp(20), dp(10))
        }
    }

    private fun applyEdgeToEdge(layout: FrameLayout, label: TextView, controls: LinearLayout) {
        if (Build.VERSION.SDK_INT < 35) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= 29) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= 28) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
        } else {
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
                View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
        }

        fun padBars(left: Int, top: Int, right: Int, bottom: Int) {
            label.setPadding(left + dp(16), top + dp(24), right + dp(16), dp(24))
            controls.setPadding(left + dp(16), dp(12), right + dp(16), bottom + dp(16))
        }
        padBars(0, 0, 0, 0)
        layout.setOnApplyWindowInsetsListener { _, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                padBars(safe.left, safe.top, safe.right, safe.bottom)
            } else {
                val cutout = if (Build.VERSION.SDK_INT >= 28) insets.displayCutout else null
                padBars(
                    maxOf(insets.systemWindowInsetLeft, cutout?.safeInsetLeft ?: 0),
                    maxOf(insets.systemWindowInsetTop, cutout?.safeInsetTop ?: 0),
                    maxOf(insets.systemWindowInsetRight, cutout?.safeInsetRight ?: 0),
                    maxOf(insets.systemWindowInsetBottom, cutout?.safeInsetBottom ?: 0),
                )
            }
            insets
        }
    }

    private inner class PreviewSurface : SurfaceView(this@PairingScannerActivity) {
        override fun onMeasure(widthSpec: Int, heightSpec: Int) {
            val width = MeasureSpec.getSize(widthSpec)
            val height = MeasureSpec.getSize(heightSpec)
            val size = previewSize
            if (size == null) {
                setMeasuredDimension(width, height)
                return
            }
            val rotated = previewOrientation == 90 || previewOrientation == 270
            val frameWidth = if (rotated) size.height else size.width
            val frameHeight = if (rotated) size.width else size.height
            val scale = minOf(width.toDouble() / frameWidth, height.toDouble() / frameHeight)
            setMeasuredDimension((frameWidth * scale).roundToInt(), (frameHeight * scale).roundToInt())
        }
    }

    private inner class ReticleView : View(this@PairingScannerActivity) {
        private val scrim = Paint().apply { color = 0x88000000.toInt() }
        private val brackets = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = ACCENT
            style = Paint.Style.STROKE
            strokeWidth = dp(3).toFloat()
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val shade = Path()
        private val corners = Path()

        init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

        override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
            super.onSizeChanged(width, height, oldWidth, oldHeight)
            val shortest = minOf(width, height)
            val maxSide = minOf(dp(360), (shortest - dp(32)).coerceAtLeast(0))
            val side = minOf(maxSide.toFloat(), maxOf(dp(160).toFloat(), shortest * 0.65f))
            val left = (width - side) / 2
            val top = (height - side) / 2
            val right = left + side
            val bottom = top + side
            val arm = minOf(dp(24).toFloat(), side / 2)

            shade.rewind()
            shade.fillType = Path.FillType.EVEN_ODD
            shade.addRect(0f, 0f, width.toFloat(), height.toFloat(), Path.Direction.CW)
            corners.rewind()
            if (side <= 0) return
            shade.addRect(left, top, right, bottom, Path.Direction.CW)
            with(corners) {
                moveTo(left, top + arm)
                lineTo(left, top)
                lineTo(left + arm, top)
                moveTo(right - arm, top)
                lineTo(right, top)
                lineTo(right, top + arm)
                moveTo(right, bottom - arm)
                lineTo(right, bottom)
                lineTo(right - arm, bottom)
                moveTo(left + arm, bottom)
                lineTo(left, bottom)
                lineTo(left, bottom - arm)
            }
        }

        override fun onDraw(canvas: Canvas) {
            canvas.drawPath(shade, scrim)
            canvas.drawPath(corners, brackets)
        }
    }

    override fun onRequestPermissionsResult(request: Int, permissions: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(request, permissions, results)
        if (request != CAMERA_PERMISSION) return
        if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) openCamera()
        else fail("Camera permission was declined. Paste the pairing URL instead.")
    }

    override fun onResume() {
        super.onResume()
        if (isFinishing) return
        resumed = true
        getSystemService(DisplayManager::class.java).registerDisplayListener(displayListener, Handler(Looper.getMainLooper()))
        openCamera()
    }

    override fun onPause() {
        if (resumed) {
            resumed = false
            getSystemService(DisplayManager::class.java).unregisterDisplayListener(displayListener)
            closeCamera()
        }
        super.onPause()
    }

    override fun onDestroy() {
        decoder.shutdownNow()
        super.onDestroy()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        preview = holder
        openCamera()
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = updatePreviewOrientation()

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        preview = null
        closeCamera()
    }

    private fun openCamera() {
        val holder = preview ?: return
        if (!resumed || camera != null || isFinishing ||
            checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return
        try {
            val info = Camera.CameraInfo()
            val index = (0 until Camera.getNumberOfCameras()).firstOrNull {
                Camera.getCameraInfo(it, info)
                info.facing == Camera.CameraInfo.CAMERA_FACING_BACK
            }
            if (index == null) {
                fail("No rear camera is available. Paste the pairing URL instead.")
                return
            }
            // Opening on the UI thread keeps preview callbacks on the same thread.
            val active = Camera.open(index)
            camera = active
            cameraOrientation = info.orientation
            val parameters = active.parameters
            val size = parameters.supportedPreviewSizes
                .filter { it.width * it.height <= 1280 * 960 }.maxBy { it.width * it.height }
            parameters.setPreviewSize(size.width, size.height)
            parameters.previewFormat = ImageFormat.NV21
            if (Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE in parameters.supportedFocusModes.orEmpty()) {
                parameters.focusMode = Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE
            }
            active.parameters = parameters
            previewSize = size
            previewOrientation = displayOrientation()
            active.setDisplayOrientation(previewOrientation)
            surface.requestLayout()
            active.setPreviewDisplay(holder)
            active.setPreviewCallback { frame, source ->
                val now = SystemClock.elapsedRealtime()
                if (source !== camera || isFinishing || decodeInFlight || now < nextDecode || frame == null) {
                    return@setPreviewCallback
                }
                decodeInFlight = true
                nextDecode = now + 180
                decoder.execute { decodeFrame(source, frame, size.width, size.height) }
            }
            active.startPreview()
            updateFlashControl(
                Camera.Parameters.FLASH_MODE_TORCH in parameters.supportedFlashModes.orEmpty(),
                parameters.flashMode == Camera.Parameters.FLASH_MODE_TORCH,
            )
        } catch (_: IOException) {
            cameraStartFailed()
        } catch (_: RuntimeException) {
            cameraStartFailed()
        }
    }

    private fun cameraStartFailed() {
        closeCamera()
        fail("The camera could not start. Paste the pairing URL instead.")
    }

    private fun displayOrientation(): Int {
        val degrees = when (windowManager.defaultDisplay.rotation) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
        return (cameraOrientation - degrees + 360) % 360
    }

    private fun updatePreviewOrientation() {
        val active = camera ?: return
        val orientation = displayOrientation()
        if (isFinishing || orientation == previewOrientation) return
        try {
            active.setDisplayOrientation(orientation)
            previewOrientation = orientation
            surface.requestLayout()
        } catch (_: RuntimeException) {
            closeCamera()
            fail("The camera could not rotate. Paste the pairing URL instead.")
        }
    }

    private fun decodeFrame(source: Camera, frame: ByteArray, width: Int, height: Int) {
        var unavailable = false
        var uri: String? = null
        try {
            uri = nativeDecodePairingQr(frame, width, height)
        } catch (_: LinkageError) {
            unavailable = true
        } finally {
            runOnUiThread {
                decodeInFlight = false
                if (camera !== source || !resumed || isFinishing) return@runOnUiThread
                if (unavailable) fail(SCANNER_UNAVAILABLE)
                else if (uri != null) {
                    setResult(RESULT_OK, Intent().putExtra("pairing", uri))
                    finish()
                }
            }
        }
    }

    private fun toggleFlash() {
        val active = camera ?: return
        if (!resumed || isFinishing) return
        try {
            val parameters = active.parameters
            val on = parameters.flashMode == Camera.Parameters.FLASH_MODE_TORCH
            parameters.flashMode = if (on) Camera.Parameters.FLASH_MODE_OFF else Camera.Parameters.FLASH_MODE_TORCH
            active.parameters = parameters
            updateFlashControl(true, !on)
        } catch (_: RuntimeException) {
            // A flash failure should not interrupt QR scanning.
        }
    }

    private fun updateFlashControl(supported: Boolean, on: Boolean) {
        val label = if (on) "Flash on" else "Flash off"
        flash.isActivated = on
        flash.text = label
        flash.contentDescription = label
        flash.visibility = if (supported) View.VISIBLE else View.GONE
    }

    private fun closeCamera() {
        val active = camera
        camera = null
        updateFlashControl(false, false)
        if (active == null) return
        try {
            val parameters = active.parameters
            if (parameters.flashMode == Camera.Parameters.FLASH_MODE_TORCH) {
                parameters.flashMode = Camera.Parameters.FLASH_MODE_OFF
                active.parameters = parameters
            }
        } catch (_: RuntimeException) {
            // The camera service may have already stopped the preview.
        }
        try {
            active.setPreviewCallback(null)
            active.stopPreview()
        } catch (_: RuntimeException) {
            // Always release the camera, including after a lost preview.
        } finally {
            active.release()
        }
    }

    private fun fail(message: String) {
        setResult(RESULT_CANCELED, Intent().putExtra("error", message))
        finish()
    }
}
