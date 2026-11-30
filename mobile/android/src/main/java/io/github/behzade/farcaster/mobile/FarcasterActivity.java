package io.github.behzade.farcaster.mobile;

import java.io.File;

import android.content.Intent;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Insets;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.util.Log;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputContentInfo;

import dev.gpui.mobile.GpuiInputActivity;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;

public final class FarcasterActivity extends GpuiInputActivity {
    private static final int SCAN_PAIRING = 18733;
    private static final int PICK_FILE = 18734;
    private static final int MAX_SOURCE_BYTES = 16 * 1024 * 1024;
    private static final int MAX_FILE_BYTES = 4 * 1024 * 1024;
    private static final int MAX_JPEG_BYTES = 768 * 1024;
    private static final int MAX_IMAGE_EDGE = 2048;
    private long scanId;
    private Long pendingPicker;
    private long composerImageTarget;
    private boolean composerImageLoading;
    private final DictationRecorder dictation = new DictationRecorder(this);
    private MediaPlayer voicePlayer;
    private long voiceToken;

    public void startDictation(long id, String directory, int partBytes) {
        runOnUiThread(() -> {
            releaseVoicePlayer(false);
            dictation.start(id, directory, partBytes);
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
            playVoicePart(new File(path), 0, token);
        });
    }

    private void playVoicePart(File source, long index, long token) {
        MediaPlayer player = new MediaPlayer();
        voicePlayer = player;
        voiceToken = token;
        try {
            player.setAudioAttributes(new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build());
            File part = source.isDirectory() ? new File(source, index + ".wav") : source;
            player.setDataSource(part.getPath());
            player.setOnPreparedListener(ready -> {
                if (voicePlayer == ready) {
                    ready.start();
                }
            });
            player.setOnCompletionListener(done -> {
                if (voicePlayer == done) {
                    if (source.isDirectory() && new File(source, (index + 1) + ".wav").isFile()) {
                        done.release();
                        playVoicePart(source, index + 1, token);
                    } else {
                        releaseVoicePlayer(false);
                    }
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
        flushImeEdits();
        releaseVoicePlayer(false);
        dictation.finish();
        nativeForeground(false);
        super.onPause();
    }

    @Override
    protected void onStop() {
        flushImeEdits();
        nativeFlushDrafts();
        super.onStop();
    }

    public void scanPairingQr(long id) {
        runOnUiThread(() -> {
            scanId = id;
            startActivityForResult(new Intent(this, PairingScannerActivity.class), SCAN_PAIRING);
        });
    }

    public void chooseAttachment(long id) {
        runOnUiThread(() -> {
            if (pendingPicker != null) {
                nativeAttachmentResult(id, false, null, null, null);
                return;
            }
            pendingPicker = id;
            try {
                Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
                startActivityForResult(picker, PICK_FILE);
            } catch (RuntimeException failure) {
                pendingPicker = null;
                nativeAttachmentResult(id, false, null, null, "Could not open the file picker.");
            }
        });
    }

    public void setComposerImageTarget(long target) {
        runOnUiThread(() -> {
            if (composerImageTarget != target) {
                composerImageTarget = target;
                if (target != 0) refreshImeContentTypes();
            }
        });
    }

    @Override protected long imeImageTarget() {
        return composerImageTarget;
    }

    @Override protected boolean receiveImeImage(long target, InputContentInfo content, int flags) {
        if (composerImageLoading || !content.getDescription().hasMimeType("image/*")) {
            return false;
        }
        Uri uri = content.getContentUri();
        if (!"content".equals(uri.getScheme())) {
            return false;
        }
        boolean permission = (flags & InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0;
        try {
            if (permission) content.requestPermission();
        } catch (RuntimeException failure) {
            return false;
        }
        composerImageLoading = true;
        new Thread(() -> {
            try {
                nativeAttachmentResult(target, true, null, encodeImage(readFile(uri, MAX_SOURCE_BYTES)), null);
            } catch (IOException | RuntimeException failure) {
                nativeAttachmentResult(target, true, null, null, "Could not paste this image.");
            } finally {
                runOnUiThread(() -> {
                    composerImageLoading = false;
                    if (permission) content.releasePermission();
                });
            }
        }, "FarcasterClipboard").start();
        return true;
    }

    private void loadAttachment(long id, Uri uri) {
        if (uri == null || !"content".equals(uri.getScheme())) {
            nativeAttachmentResult(id, false, null, null, "Could not open the file.");
            return;
        }
        new Thread(() -> {
            try {
                String mime = getContentResolver().getType(uri);
                boolean image = mime != null && mime.startsWith("image/");
                byte[] bytes = readFile(uri, image ? MAX_SOURCE_BYTES : MAX_FILE_BYTES);
                if (image) {
                    try {
                        nativeAttachmentResult(id, false, null, encodeImage(bytes), null);
                        return;
                    } catch (IOException unsupportedImage) {
                        // Keep formats such as SVG available as normal files.
                    }
                }
                if (bytes.length > MAX_FILE_BYTES) throw new AttachmentTooLarge();
                nativeAttachmentResult(id, false, displayName(uri), bytes, null);
            } catch (AttachmentTooLarge failure) {
                nativeAttachmentResult(id, false, null, null, "Choose a file up to 4 MB.");
            } catch (IOException | RuntimeException failure) {
                nativeAttachmentResult(id, false, null, null, "Could not read this file.");
            }
        }, "FarcasterAttachment").start();
    }

    private String displayName(Uri uri) {
        String[] projection = {OpenableColumns.DISPLAY_NAME};
        try (Cursor cursor = getContentResolver().query(uri, projection, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                String name = cursor.getString(0);
                if (name != null && !name.trim().isEmpty()) return name;
            }
        }
        return "Attachment";
    }

    private static final class AttachmentTooLarge extends IOException {}

    private byte[] readFile(Uri uri, int limit) throws IOException {
        try (InputStream input = getContentResolver().openInputStream(uri);
                ByteArrayOutputStream buffer = new ByteArrayOutputStream()) {
            if (input == null) throw new IOException("File unavailable");
            byte[] chunk = new byte[16 * 1024];
            for (int count; (count = input.read(chunk)) != -1;) {
                if (buffer.size() + count > limit) throw new AttachmentTooLarge();
                buffer.write(chunk, 0, count);
            }
            return buffer.toByteArray();
        }
    }

    private static byte[] encodeImage(byte[] source) throws IOException {
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(source, 0, source.length, options);
        if (options.outWidth <= 0 || options.outHeight <= 0) {
            throw new IOException("Unsupported image");
        }
        options.inSampleSize = 1;
        int edge = Math.max(options.outWidth, options.outHeight);
        while (edge / options.inSampleSize > MAX_IMAGE_EDGE) {
            options.inSampleSize *= 2;
        }
        options.inJustDecodeBounds = false;
        Bitmap image = BitmapFactory.decodeByteArray(source, 0, source.length, options);
        if (image == null) {
            throw new IOException("Invalid image");
        }
        try {
            ByteArrayOutputStream jpeg = new ByteArrayOutputStream();
            for (int quality : new int[] {92, 80, 65, 50}) {
                jpeg.reset();
                if (image.compress(Bitmap.CompressFormat.JPEG, quality, jpeg)
                        && jpeg.size() <= MAX_JPEG_BYTES) {
                    return jpeg.toByteArray();
                }
            }
            throw new IOException("Image too large");
        } finally {
            image.recycle();
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == SCAN_PAIRING) {
            nativePairingScanResult(scanId,
                    data == null ? null : data.getStringExtra("pairing"),
                    data == null ? null : data.getStringExtra("error"));
        } else if (request == PICK_FILE && pendingPicker != null) {
            long pickerId = pendingPicker;
            pendingPicker = null;
            if (result == RESULT_OK && data != null) {
                loadAttachment(pickerId, data.getData());
            } else {
                nativeAttachmentResult(pickerId, false, null, null, null);
            }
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
    private static native void nativeFlushDrafts();
    private static native void nativePairingScanResult(long id, String uri, String error);
    private static native void nativeAttachmentResult(long id, boolean fromKeyboard,
            String name, byte[] content, String error);
    static native void nativeDictationResult(long id, String error);
    private static native void nativeVoicePlaybackFinished(long token, boolean failed);
}
