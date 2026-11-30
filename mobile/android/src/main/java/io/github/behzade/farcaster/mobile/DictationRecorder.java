package io.github.behzade.farcaster.mobile;

import android.Manifest;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;

import java.io.File;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

final class DictationRecorder {
    private static final int PERMISSION = 18734;
    private static final int RATE = 16000;
    private final FarcasterActivity activity;
    private Recording active;

    DictationRecorder(FarcasterActivity activity) {
        this.activity = activity;
    }

    void start(long id, String directory, int partBytes) {
        if (active != null) {
            FarcasterActivity.nativeDictationResult(id, "The microphone is still in use.");
            return;
        }
        active = new Recording(id, directory, partBytes);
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
            complete(active, "Allow microphone access to dictate.");
        }
    }

    private void begin(Recording recording) {
        activity.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        recording.started = true;
        new Thread(() -> capture(recording), "Farcaster microphone").start();
    }

    void finish() {
        if (active != null && active.started) {
            active.finished = true;
        }
    }

    void cancel(long id) {
        if (active == null || active.id != id) {
            return;
        }
        if (active.started) {
            active.finished = true;
        } else {
            complete(active, null);
        }
    }

    private void capture(Recording recording) {
        String error = null;
        AudioRecord microphone = null;
        RandomAccessFile output = null;
        long index = 0;
        int written = 0;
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
            short[] samples = new short[1600];
            ByteBuffer pcm = ByteBuffer.allocate(samples.length * 2).order(ByteOrder.LITTLE_ENDIAN);
            while (!recording.finished) {
                int count = Math.min(samples.length, (recording.partBytes - written) / 2);
                int read = microphone.read(samples, 0, count, AudioRecord.READ_BLOCKING);
                if (read <= 0) {
                    throw new IllegalStateException("Audio capture stopped");
                }
                pcm.clear();
                pcm.asShortBuffer().put(samples, 0, read);
                if (output == null) {
                    output = new RandomAccessFile(new File(recording.directory, index + ".wav"), "rw");
                    output.write(header(recording.partBytes));
                }
                output.write(pcm.array(), 0, read * 2);
                written += read * 2;
                if (written == recording.partBytes) {
                    output.getFD().sync();
                    output.close();
                    output = null;
                    written = 0;
                    index++;
                }
            }
        } catch (RuntimeException | IOException failure) {
            error = "Recording stopped. Check the microphone and available storage.";
        } finally {
            if (output != null) {
                try (RandomAccessFile tail = output) {
                    tail.seek(0);
                    tail.write(header(written));
                    tail.getFD().sync();
                } catch (IOException failure) {
                    error = "Could not finish saving the recording.";
                }
            }
            if (microphone != null) {
                microphone.release();
            }
        }
        String reason = error;
        activity.runOnUiThread(() -> complete(recording, reason));
    }

    private static byte[] header(int bytes) {
        ByteBuffer wav = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN);
        wav.putInt(0x46464952).putInt(36 + bytes).putInt(0x45564157);
        wav.putInt(0x20746d66).putInt(16).putShort((short) 1).putShort((short) 1);
        wav.putInt(RATE).putInt(RATE * 2).putShort((short) 2).putShort((short) 16);
        wav.putInt(0x61746164).putInt(bytes);
        return wav.array();
    }

    private void complete(Recording recording, String error) {
        if (active == recording) {
            if (recording.started) {
                activity.getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
            active = null;
            FarcasterActivity.nativeDictationResult(recording.id,
                    error);
        }
    }

    private static final class Recording {
        final long id;
        boolean started;
        volatile boolean finished;

        final String directory;
        final int partBytes;

        Recording(long id, String directory, int partBytes) {
            this.directory = directory;
            this.partBytes = partBytes;
            this.id = id;
        }
    }
}
