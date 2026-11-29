package io.github.behzade.farcaster.mobile;

import android.content.Intent;
import android.graphics.Color;
import android.graphics.Insets;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.MediaPlayer;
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
    private final DictationRecorder dictation = new DictationRecorder(this);
    private MediaPlayer voicePlayer;
    private long voiceToken;

    public void startDictation(long id) {
        runOnUiThread(() -> {
            releaseVoicePlayer(false);
            dictation.start(id);
        });
    }

    public void cancelDictation(long id) {
        runOnUiThread(() -> dictation.cancel(id));
    }

    public void finishDictation() {
        runOnUiThread(dictation::finish);
    }

    public void playVoiceMessage(String path, long token) {
        runOnUiThread(() -> {
            releaseVoicePlayer(false);
            MediaPlayer player = new MediaPlayer();
            voicePlayer = player;
            voiceToken = token;
            try {
                player.setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build());
                player.setDataSource(path);
                player.setOnPreparedListener(ready -> {
                    if (voicePlayer == ready) {
                        ready.start();
                    }
                });
                player.setOnCompletionListener(done -> {
                    if (voicePlayer == done) {
                        releaseVoicePlayer(false);
                    }
                });
                player.setOnErrorListener((failed, what, extra) -> {
                    if (voicePlayer == failed) {
                        releaseVoicePlayer(true);
                    }
                    return true;
                });
                player.prepareAsync();
            } catch (java.io.IOException | RuntimeException failure) {
                releaseVoicePlayer(true);
            }
        });
    }

    public void stopVoiceMessage() {
        runOnUiThread(() -> releaseVoicePlayer(false));
    }

    private void releaseVoicePlayer(boolean failed) {
        if (voicePlayer != null) {
            voicePlayer.release();
            voicePlayer = null;
            nativeVoicePlaybackFinished(voiceToken, failed);
        }
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] grants) {
        super.onRequestPermissionsResult(request, permissions, grants);
        dictation.permissionResult(request, grants);
    }

    @Override
    protected void onResume() {
        super.onResume();
        nativeScrollTracing(Log.isLoggable("FarcasterScroll", Log.DEBUG));
        nativeForeground(true);
    }

    @Override
    protected void onPause() {
        releaseVoicePlayer(false);
        dictation.cancel();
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
    static native void nativeDictationResult(long id, byte[] audio, String error);
    private static native void nativeVoicePlaybackFinished(long token, boolean failed);
}
