package io.github.behzade.farcaster.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.graphics.Insets;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.hardware.Camera;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.DisplayCutout;
import android.view.Gravity;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

@SuppressWarnings("deprecation")
public final class PairingScannerActivity extends Activity implements SurfaceHolder.Callback {
    private static final int CAMERA_PERMISSION = 1;
    private static final int PILL_SURFACE = 0xcc222321;
    private static final int PILL_TEXT = 0xffd6caad;
    private static final int ACCENT = 0xffa3b86c;
    private static final int[][] PILL_STATES = { { android.R.attr.state_activated }, {} };
    private static final String SCANNER_UNAVAILABLE = "The QR scanner is unavailable. Paste the pairing URL instead.";
    private final ExecutorService decoder = Executors.newSingleThreadExecutor();
    private final DisplayManager.DisplayListener displayListener = new DisplayManager.DisplayListener() {
        @Override public void onDisplayAdded(int id) {}
        @Override public void onDisplayRemoved(int id) {}

        @Override public void onDisplayChanged(int id) {
            if (getWindowManager().getDefaultDisplay().getDisplayId() == id) updatePreviewOrientation();
        }
    };
    private SurfaceHolder preview;
    private PreviewSurface surface;
    private Camera camera;
    private Camera.Size previewSize;
    private int cameraOrientation;
    private int previewOrientation = -1;
    private Button flash;
    private boolean resumed;
    private boolean decodeInFlight;
    private long nextDecode;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        try {
            System.loadLibrary("farcaster_mobile_core");
        } catch (LinkageError error) {
            fail(SCANNER_UNAVAILABLE);
            return;
        }
        FrameLayout layout = new FrameLayout(this);
        layout.setBackgroundColor(Color.BLACK);
        surface = new PreviewSurface();
        surface.getHolder().addCallback(this);
        layout.addView(surface, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER));
        layout.addView(new ReticleView(), new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        TextView label = new TextView(this);
        label.setText("Point the camera at the Farcaster pairing QR code");
        label.setTextColor(PILL_TEXT);
        label.setShadowLayer(dp(2), 0, dp(1), 0xaa000000);
        label.setTextSize(16);
        label.setGravity(Gravity.CENTER);
        layout.addView(label, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP));

        LinearLayout controls = new LinearLayout(this);
        controls.setGravity(Gravity.CENTER);
        Button cancel = pill("Cancel");
        cancel.setOnClickListener(view -> finish());
        controls.addView(cancel);
        flash = pill("Flash off");
        flash.setVisibility(View.GONE);
        flash.setOnClickListener(view -> toggleFlash());
        LinearLayout.LayoutParams flashLayout = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        flashLayout.setMarginStart(dp(12));
        controls.addView(flash, flashLayout);
        layout.addView(controls, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM));
        applyEdgeToEdge(layout, label, controls);
        setContentView(layout);
        layout.requestApplyInsets();
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.CAMERA }, CAMERA_PERMISSION);
        }
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private Button pill(String text) {
        GradientDrawable background = new GradientDrawable();
        background.setColor(new ColorStateList(PILL_STATES, new int[] { 0x33a3b86c, PILL_SURFACE }));
        background.setCornerRadius(dp(32));
        background.setStroke(dp(1), new ColorStateList(PILL_STATES, new int[] { ACCENT, 0x55d6caad }));

        Button button = new Button(this);
        button.setBackground(new RippleDrawable(
                ColorStateList.valueOf(0x33d6caad), background, null));
        button.setAllCaps(false);
        button.setText(text);
        button.setContentDescription(text);
        button.setTextColor(new ColorStateList(PILL_STATES, new int[] { ACCENT, PILL_TEXT }));
        button.setTextSize(16);
        button.setMinHeight(dp(48));
        button.setPadding(dp(20), dp(10), dp(20), dp(10));
        return button;
    }

    private void applyEdgeToEdge(FrameLayout layout, TextView label, LinearLayout controls) {
        Window window = getWindow();
        if (Build.VERSION.SDK_INT < 35) {
            window.setStatusBarColor(Color.TRANSPARENT);
            window.setNavigationBarColor(Color.TRANSPARENT);
        }
        if (Build.VERSION.SDK_INT >= 29) {
            window.setStatusBarContrastEnforced(false);
            window.setNavigationBarContrastEnforced(false);
        }
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams attributes = window.getAttributes();
            attributes.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(attributes);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
        } else {
            window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        padBars(label, controls, 0, 0, 0, 0);
        layout.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                Insets safe = insets.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                padBars(label, controls, safe.left, safe.top, safe.right, safe.bottom);
            } else {
                int left = insets.getSystemWindowInsetLeft();
                int top = insets.getSystemWindowInsetTop();
                int right = insets.getSystemWindowInsetRight();
                int bottom = insets.getSystemWindowInsetBottom();
                if (Build.VERSION.SDK_INT >= 28) {
                    DisplayCutout cutout = insets.getDisplayCutout();
                    if (cutout != null) {
                        left = Math.max(left, cutout.getSafeInsetLeft());
                        top = Math.max(top, cutout.getSafeInsetTop());
                        right = Math.max(right, cutout.getSafeInsetRight());
                        bottom = Math.max(bottom, cutout.getSafeInsetBottom());
                    }
                }
                padBars(label, controls, left, top, right, bottom);
            }
            return insets;
        });
    }

    private void padBars(TextView label, LinearLayout controls,
            int left, int top, int right, int bottom) {
        label.setPadding(left + dp(16), top + dp(24), right + dp(16), dp(24));
        controls.setPadding(left + dp(16), dp(12), right + dp(16), bottom + dp(16));
    }

    private final class PreviewSurface extends SurfaceView {
        PreviewSurface() {
            super(PairingScannerActivity.this);
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            int width = MeasureSpec.getSize(widthSpec);
            int height = MeasureSpec.getSize(heightSpec);
            if (previewSize == null) {
                setMeasuredDimension(width, height);
                return;
            }
            boolean rotated = previewOrientation == 90 || previewOrientation == 270;
            int frameWidth = rotated ? previewSize.height : previewSize.width;
            int frameHeight = rotated ? previewSize.width : previewSize.height;
            double scale = Math.min((double) width / frameWidth, (double) height / frameHeight);
            setMeasuredDimension((int) Math.round(frameWidth * scale), (int) Math.round(frameHeight * scale));
        }
    }

    private final class ReticleView extends View {
        private final Paint scrim = new Paint();
        private final Paint brackets = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path shade = new Path();
        private final Path corners = new Path();

        ReticleView() {
            super(PairingScannerActivity.this);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
            scrim.setColor(0x88000000);
            brackets.setColor(ACCENT);
            brackets.setStyle(Paint.Style.STROKE);
            brackets.setStrokeWidth(dp(3));
            brackets.setStrokeCap(Paint.Cap.ROUND);
            brackets.setStrokeJoin(Paint.Join.ROUND);
        }

        @Override
        protected void onSizeChanged(int width, int height, int oldWidth, int oldHeight) {
            super.onSizeChanged(width, height, oldWidth, oldHeight);
            float shortest = Math.min(width, height);
            float maxSide = Math.min(dp(360), Math.max(0, shortest - dp(32)));
            float side = Math.min(maxSide, Math.max(dp(160), shortest * 0.65f));
            float left = (width - side) / 2;
            float top = (height - side) / 2;
            float right = left + side;
            float bottom = top + side;
            float arm = Math.min(dp(24), side / 2);

            shade.rewind();
            shade.setFillType(Path.FillType.EVEN_ODD);
            shade.addRect(0, 0, width, height, Path.Direction.CW);
            corners.rewind();
            if (side <= 0) return;
            shade.addRect(left, top, right, bottom, Path.Direction.CW);

            corners.moveTo(left, top + arm);
            corners.lineTo(left, top);
            corners.lineTo(left + arm, top);
            corners.moveTo(right - arm, top);
            corners.lineTo(right, top);
            corners.lineTo(right, top + arm);
            corners.moveTo(right, bottom - arm);
            corners.lineTo(right, bottom);
            corners.lineTo(right - arm, bottom);
            corners.moveTo(left + arm, bottom);
            corners.lineTo(left, bottom);
            corners.lineTo(left, bottom - arm);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            canvas.drawPath(shade, scrim);
            canvas.drawPath(corners, brackets);
        }
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request != CAMERA_PERMISSION) return;
        if (results.length == 0 || results[0] != PackageManager.PERMISSION_GRANTED) {
            fail("Camera permission was declined. Paste the pairing URL instead.");
        } else {
            openCamera();
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (isFinishing()) return;
        resumed = true;
        getSystemService(DisplayManager.class).registerDisplayListener(
                displayListener, new Handler(Looper.getMainLooper()));
        openCamera();
    }

    @Override
    protected void onPause() {
        if (resumed) {
            resumed = false;
            getSystemService(DisplayManager.class).unregisterDisplayListener(displayListener);
            closeCamera();
        }
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        decoder.shutdownNow();
        super.onDestroy();
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        preview = holder;
        openCamera();
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        updatePreviewOrientation();
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        preview = null;
        closeCamera();
    }

    private void openCamera() {
        if (!resumed || preview == null || camera != null || isFinishing()
                || checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            return;
        }
        try {
            Camera.CameraInfo info = new Camera.CameraInfo();
            int index = 0;
            int cameras = Camera.getNumberOfCameras();
            while (index < cameras) {
                Camera.getCameraInfo(index, info);
                if (info.facing == Camera.CameraInfo.CAMERA_FACING_BACK) break;
                index++;
            }
            if (index == cameras) {
                fail("No rear camera is available. Paste the pairing URL instead.");
                return;
            }
            // Opening on the UI thread keeps preview callbacks on the same thread.
            camera = Camera.open(index);
            cameraOrientation = info.orientation;
            Camera.Parameters parameters = camera.getParameters();
            Camera.Size size = parameters.getSupportedPreviewSizes().stream()
                    .filter(candidate -> candidate.width * candidate.height <= 1280 * 960)
                    .max(java.util.Comparator.comparingInt(candidate -> candidate.width * candidate.height))
                    .orElseThrow(IllegalStateException::new);
            parameters.setPreviewSize(size.width, size.height);
            parameters.setPreviewFormat(ImageFormat.NV21);
            var focusModes = parameters.getSupportedFocusModes();
            if (focusModes != null && focusModes.contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                parameters.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            camera.setParameters(parameters);
            previewSize = size;
            previewOrientation = displayOrientation();
            camera.setDisplayOrientation(previewOrientation);
            surface.requestLayout();
            camera.setPreviewDisplay(preview);
            camera.setPreviewCallback((frame, active) -> {
                long now = SystemClock.elapsedRealtime();
                if (active != camera || isFinishing() || decodeInFlight || now < nextDecode || frame == null) return;
                decodeInFlight = true;
                nextDecode = now + 180;
                decoder.execute(() -> decodeFrame(active, frame, size.width, size.height));
            });
            camera.startPreview();
            var flashModes = parameters.getSupportedFlashModes();
            updateFlashControl(flashModes != null
                            && flashModes.contains(Camera.Parameters.FLASH_MODE_TORCH),
                    Camera.Parameters.FLASH_MODE_TORCH.equals(parameters.getFlashMode()));
        } catch (IOException | RuntimeException error) {
            closeCamera();
            fail("The camera could not start. Paste the pairing URL instead.");
        }
    }

    private int displayOrientation() {
        int rotation = getWindowManager().getDefaultDisplay().getRotation();
        int degrees = switch (rotation) {
            case Surface.ROTATION_90 -> 90;
            case Surface.ROTATION_180 -> 180;
            case Surface.ROTATION_270 -> 270;
            default -> 0;
        };
        return (cameraOrientation - degrees + 360) % 360;
    }

    private void updatePreviewOrientation() {
        if (camera == null || isFinishing()) return;
        int orientation = displayOrientation();
        if (orientation == previewOrientation) return;
        try {
            camera.setDisplayOrientation(orientation);
            previewOrientation = orientation;
            surface.requestLayout();
        } catch (RuntimeException error) {
            closeCamera();
            fail("The camera could not rotate. Paste the pairing URL instead.");
        }
    }

    private void decodeFrame(Camera source, byte[] frame, int width, int height) {
        String uri = null;
        boolean failed = false;
        try {
            uri = nativeDecodePairingQr(frame, width, height);
        } catch (LinkageError error) {
            failed = true;
        } finally {
            String result = uri;
            boolean unavailable = failed;
            runOnUiThread(() -> {
                decodeInFlight = false;
                if (camera != source || !resumed || isFinishing()) return;
                if (unavailable) {
                    fail(SCANNER_UNAVAILABLE);
                } else if (result != null) {
                    setResult(RESULT_OK, new Intent().putExtra("pairing", result));
                    finish();
                }
            });
        }
    }

    private void toggleFlash() {
        Camera active = camera;
        if (active == null || !resumed || isFinishing()) return;
        try {
            Camera.Parameters parameters = active.getParameters();
            boolean on = Camera.Parameters.FLASH_MODE_TORCH.equals(parameters.getFlashMode());
            parameters.setFlashMode(on ? Camera.Parameters.FLASH_MODE_OFF
                    : Camera.Parameters.FLASH_MODE_TORCH);
            active.setParameters(parameters);
            updateFlashControl(true, !on);
        } catch (RuntimeException ignored) {
            // A flash failure should not interrupt QR scanning.
        }
    }

    private void updateFlashControl(boolean supported, boolean on) {
        runOnUiThread(() -> {
            String label = on ? "Flash on" : "Flash off";
            flash.setActivated(on);
            flash.setText(label);
            flash.setContentDescription(label);
            flash.setVisibility(supported ? View.VISIBLE : View.GONE);
        });
    }

    private void closeCamera() {
        Camera active = camera;
        camera = null;
        updateFlashControl(false, false);
        if (active != null) {
            try {
                Camera.Parameters parameters = active.getParameters();
                if (Camera.Parameters.FLASH_MODE_TORCH.equals(parameters.getFlashMode())) {
                    parameters.setFlashMode(Camera.Parameters.FLASH_MODE_OFF);
                    active.setParameters(parameters);
                }
            } catch (RuntimeException ignored) {
                // Continue releasing the camera if its torch can no longer be changed.
            }
            try {
                active.setPreviewCallback(null);
                active.stopPreview();
            } catch (RuntimeException ignored) {
                // The camera service may already have stopped the preview.
            } finally {
                active.release();
            }
        }
    }

    private void fail(String message) {
        setResult(RESULT_CANCELED, new Intent().putExtra("error", message));
        finish();
    }

    private static native String nativeDecodePairingQr(byte[] frame, int width, int height);
}
