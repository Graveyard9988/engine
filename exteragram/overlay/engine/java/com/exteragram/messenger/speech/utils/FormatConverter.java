package com.exteragram.messenger.speech.utils;

import android.media.AudioFormat;
import android.media.MediaCodec;
import android.media.MediaExtractor;
import android.media.MediaFormat;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/** Local, native-rate PCM16 for speech plugins. No URL or content resolver access. */
public final class FormatConverter {
    private FormatConverter() {}

    private static final int MAX_BYTES = 32 * 1024 * 1024;

    private static MediaFormat select(MediaExtractor extractor, String path) throws IOException {
        try (FileInputStream file = new FileInputStream(path)) {
            extractor.setDataSource(file.getFD());
        }
        for (int i = 0; i < extractor.getTrackCount(); i++) {
            MediaFormat format = extractor.getTrackFormat(i);
            String mime = format.getString(MediaFormat.KEY_MIME);
            if (mime != null && mime.startsWith("audio/")) {
                extractor.selectTrack(i);
                return format;
            }
        }
        throw new IOException("No audio track");
    }

    public static int getSampleRate(String path) throws IOException {
        MediaExtractor extractor = new MediaExtractor();
        try {
            return select(extractor, path).getInteger(MediaFormat.KEY_SAMPLE_RATE);
        } finally {
            extractor.release();
        }
    }

    public static InputStream extractAndConvertToPcm(String path, boolean stereo) throws IOException {
        if (stereo) throw new IOException("Only mono speech output is supported");
        MediaExtractor extractor = new MediaExtractor();
        try {
            MediaFormat format = select(extractor, path);
            MediaCodec codec = MediaCodec.createDecoderByType(format.getString(MediaFormat.KEY_MIME));
            try {
                codec.configure(format, null, null, 0);
                codec.start();
                return decode(extractor, codec, format.getInteger(MediaFormat.KEY_SAMPLE_RATE));
            } finally {
                codec.release();
            }
        } finally {
            extractor.release();
        }
    }

    private static InputStream decode(MediaExtractor extractor, MediaCodec codec, int rate) throws IOException {
        ByteArrayOutputStream pcm = new ByteArrayOutputStream();
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        boolean ended = false;
        int idle = 0;
        while (true) {
            if (Thread.currentThread().isInterrupted() || ++idle > 500)
                throw new IOException("Audio decoding interrupted or stalled");
            if (!ended) {
                int index = codec.dequeueInputBuffer(10000);
                if (index >= 0) {
                    int size = extractor.readSampleData(codec.getInputBuffer(index), 0);
                    ended = size < 0;
                    codec.queueInputBuffer(index, 0, Math.max(size, 0), ended ? 0 : extractor.getSampleTime(),
                            ended ? MediaCodec.BUFFER_FLAG_END_OF_STREAM : 0);
                    if (!ended) extractor.advance();
                    idle = 0;
                }
            }
            int index = codec.dequeueOutputBuffer(info, 10000);
            if (index < 0) continue;
            try {
                if (info.size > 0 && (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                    MediaFormat out = codec.getOutputFormat(index);
                    int channels = out.getInteger(MediaFormat.KEY_CHANNEL_COUNT);
                    if (channels < 1 || channels > 8 || info.size % (2 * channels) != 0
                            || out.getInteger(MediaFormat.KEY_SAMPLE_RATE) != rate
                            || (out.containsKey(MediaFormat.KEY_PCM_ENCODING)
                            && out.getInteger(MediaFormat.KEY_PCM_ENCODING) != AudioFormat.ENCODING_PCM_16BIT))
                        throw new IOException("Unsupported speech output format");
                    if (info.size / channels > MAX_BYTES - pcm.size())
                        throw new IOException("Decoded audio exceeds 32 MiB");
                    ByteBuffer data = codec.getOutputBuffer(index).order(ByteOrder.LITTLE_ENDIAN);
                    data.position(info.offset);
                    data.limit(info.offset + info.size);
                    byte[] mono = new byte[info.size / channels];
                    if (channels == 1) {
                        data.get(mono);
                    } else {
                        ByteBuffer result = ByteBuffer.wrap(mono).order(ByteOrder.LITTLE_ENDIAN);
                        while (data.hasRemaining()) {
                            int sum = 0;
                            for (int c = 0; c < channels; c++) sum += data.getShort();
                            result.putShort((short) (sum / channels));
                        }
                    }
                    pcm.write(mono);
                    idle = 0;
                }
            } finally {
                codec.releaseOutputBuffer(index, false);
            }
            if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) break;
        }
        if (pcm.size() == 0) throw new IOException("Empty audio track");
        return new ByteArrayInputStream(pcm.toByteArray());
    }
}
