package io.github.behzade.farcaster.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.hardware.Camera;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.TextView;

import java.io.IOException;

@SuppressWarnings("deprecation")
public final class PairingScannerActivity extends Activity implements SurfaceHolder.Callback {
    private static final int CAMERA_PERMISSION = 1;
    private SurfaceHolder preview;
    private Camera camera;
    private boolean resumed;
    private long nextDecode;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        FrameLayout layout = new FrameLayout(this);
        layout.setBackgroundColor(Color.BLACK);
        SurfaceView surface = new SurfaceView(this);
        surface.getHolder().addCallback(this);
        layout.addView(surface);

        TextView label = new TextView(this);
        label.setText("Point the camera at the Farcaster pairing QR code");
        label.setTextColor(Color.WHITE);
        label.setTextSize(16);
        label.setGravity(Gravity.CENTER);
        label.setBackgroundColor(0xaa000000);
        label.setPadding(16, 24, 16, 24);
        layout.addView(label, new FrameLayout.LayoutParams(-1, -2, Gravity.TOP));

        Button cancel = new Button(this);
        cancel.setText("Cancel");
        cancel.setOnClickListener(view -> finish());
        layout.addView(cancel, new FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL));
        setContentView(layout);
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.CAMERA }, CAMERA_PERMISSION);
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
        resumed = true;
        openCamera();
    }

    @Override
    protected void onPause() {
        resumed = false;
        closeCamera();
        super.onPause();
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        preview = holder;
        openCamera();
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {}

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
            camera = Camera.open(index);
            Camera.Parameters parameters = camera.getParameters();
            Camera.Size size = parameters.getSupportedPreviewSizes().stream()
                    .filter(candidate -> candidate.width * candidate.height <= 1280 * 960)
                    .max(java.util.Comparator.comparingInt(candidate -> candidate.width * candidate.height))
                    .orElseThrow();
            parameters.setPreviewSize(size.width, size.height);
            parameters.setPreviewFormat(ImageFormat.NV21);
            var focusModes = parameters.getSupportedFocusModes();
            if (focusModes != null && focusModes.contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                parameters.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            camera.setParameters(parameters);
            camera.setDisplayOrientation(info.orientation);
            camera.setPreviewDisplay(preview);
            camera.setPreviewCallback((frame, active) -> {
                long now = SystemClock.elapsedRealtime();
                if (isFinishing() || now < nextDecode || frame == null) return;
                nextDecode = now + 180;
                String uri = nativeDecodePairingQr(frame, size.width, size.height);
                if (uri != null) {
                    setResult(RESULT_OK, new Intent().putExtra("pairing", uri));
                    finish();
                }
            });
            camera.startPreview();
        } catch (IOException | RuntimeException error) {
            closeCamera();
            fail("The camera could not start. Paste the pairing URL instead.");
        }
    }

    private void closeCamera() {
        Camera active = camera;
        camera = null;
        if (active != null) {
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
