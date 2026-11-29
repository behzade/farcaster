package io.github.behzade.farcaster.mobile;

import android.content.Intent;
import android.graphics.Color;
import android.graphics.Insets;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;

import dev.gpui.mobile.GpuiInputActivity;

public final class FarcasterActivity extends GpuiInputActivity {
    private static final int SCAN_PAIRING = 18733;
    private long scanId;

    @Override
    protected void onResume() {
        super.onResume();
        nativeScrollTracing(Log.isLoggable("FarcasterScroll", Log.DEBUG));
        nativeForeground(true);
    }

    @Override
    protected void onPause() {
        nativeForeground(false);
        super.onPause();
    }

    public void scanPairingQr(long id) {
        runOnUiThread(() -> {
            scanId = id;
            startActivityForResult(new Intent(this, PairingScannerActivity.class), SCAN_PAIRING);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == SCAN_PAIRING) {
            nativePairingScanResult(scanId,
                    data == null ? null : data.getStringExtra("pairing"),
                    data == null ? null : data.getStringExtra("error"));
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
        Window window = getWindow();
        if (Build.VERSION.SDK_INT < 35) {
            window.setStatusBarColor(Color.TRANSPARENT);
            window.setNavigationBarColor(Color.TRANSPARENT);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
            View decor = window.getDecorView();
            decor.setOnApplyWindowInsetsListener((view, insets) -> {
                Insets padding = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                nativeInsets(padding.top, padding.right, padding.bottom, padding.left);
                return insets;
            });
            decor.requestApplyInsets();
        }
    }

    private static native void nativeInsets(int top, int right, int bottom, int left);
    private static native void nativeScrollTracing(boolean enabled);
    private static native void nativeForeground(boolean foreground);
    private static native void nativePairingScanResult(long id, String uri, String error);
}
