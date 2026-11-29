package io.github.behzade.farcaster.mobile;

import android.Manifest;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

final class DictationRecorder {
    private static final int PERMISSION = 18734;
    private static final int RATE = 16000;
    private static final int MAX_BYTES = 32 * RATE * 2;
    private final FarcasterActivity activity;
    private Recording active;

    DictationRecorder(FarcasterActivity activity) {
        this.activity = activity;
    }

    void start(long id) {
        if (active != null) {
            FarcasterActivity.nativeDictationResult(id, null, "The microphone is still in use.");
            return;
        }
        active = new Recording(id);
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                != PackageManager.PERMISSION_GRANTED) {
            activity.requestPermissions(new String[]{ Manifest.permission.RECORD_AUDIO }, PERMISSION);
        } else {
            begin(active);
        }
    }

    void permissionResult(int request, int[] grants) {
        if (request != PERMISSION || active == null) {
            return;
        }
        if (grants.length > 0 && grants[0] == PackageManager.PERMISSION_GRANTED) {
            begin(active);
        } else {
            complete(active, null, "Allow microphone access to dictate.");
        }
    }

    private void begin(Recording recording) {
        recording.started = true;
        new Thread(() -> capture(recording), "Farcaster microphone").start();
    }

    void finish() {
        if (active != null) {
            active.finished = true;
        }
    }

    void cancel() {
        // Android can briefly pause the activity for its own permission dialog.
        if (active != null && active.started) {
            active.cancelled = true;
            active.finished = true;
        }
    }

    void cancel(long id) {
        if (active == null || active.id != id) {
            return;
        }
        if (active.started) {
            cancel();
        } else {
            complete(active, null, null);
        }
    }

    private void capture(Recording recording) {
        byte[] audio = null;
        String error = null;
        AudioRecord microphone = null;
        try {
            int channel = AudioFormat.CHANNEL_IN_MONO;
            int encoding = AudioFormat.ENCODING_PCM_16BIT;
            int minimum = AudioRecord.getMinBufferSize(RATE, channel, encoding);
            if (minimum <= 0) {
                throw new IllegalStateException("Invalid audio buffer");
            }
            microphone = new AudioRecord.Builder()
                    .setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION)
                    .setAudioFormat(new AudioFormat.Builder()
                            .setEncoding(encoding).setSampleRate(RATE).setChannelMask(channel).build())
                    .setBufferSizeInBytes(Math.max(6400, minimum * 2))
                    .build();
            microphone.startRecording();
            ByteArrayOutputStream captured = new ByteArrayOutputStream();
            short[] samples = new short[1600];
            ByteBuffer pcm = ByteBuffer.allocate(samples.length * 2).order(ByteOrder.LITTLE_ENDIAN);
            int totalBytes = 0;
            while (!recording.finished && totalBytes < MAX_BYTES) {
                int count = Math.min(samples.length, (MAX_BYTES - totalBytes) / 2);
                int read = microphone.read(samples, 0, count, AudioRecord.READ_BLOCKING);
                if (read <= 0) {
                    throw new IllegalStateException("Audio capture stopped");
                }
                pcm.clear();
                pcm.asShortBuffer().put(samples, 0, read);
                captured.write(pcm.array(), 0, read * 2);
                totalBytes += read * 2;
            }
            if (!recording.cancelled && captured.size() > 0) {
                audio = captured.toByteArray();
            }
        } catch (RuntimeException failure) {
            error = "Could not record from the microphone.";
        } finally {
            if (microphone != null) {
                microphone.release();
            }
        }
        byte[] result = audio;
        String reason = error;
        activity.runOnUiThread(() -> complete(recording, result, reason));
    }

    private void complete(Recording recording, byte[] audio, String error) {
        if (active == recording) {
            active = null;
            FarcasterActivity.nativeDictationResult(recording.id,
                    recording.cancelled ? null : audio, recording.cancelled ? null : error);
        }
    }

    private static final class Recording {
        final long id;
        boolean started;
        volatile boolean finished;
        volatile boolean cancelled;

        Recording(long id) {
            this.id = id;
        }
    }
}
