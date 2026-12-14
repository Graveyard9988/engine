package com.exteragram.messenger.utils;

import android.content.Intent;
import android.net.Uri;
import android.provider.OpenableColumns;
import java.io.File;
import java.util.Locale;
import org.telegram.messenger.AndroidUtilities;
import org.telegram.messenger.ApplicationLoader;
import org.telegram.messenger.MediaController;

public final class VideoSubtitlesHelper {
    public static final int REQUEST = 231;
    public enum LoadError { UNSUPPORTED_FORMAT, LOAD_FAILED }

    public static final class SubtitleState {
        public final String path, mimeType, label;
        public SubtitleState(String path, String mimeType, String label) {
            this.path = path;
            this.mimeType = mimeType;
            this.label = label;
        }
    }

    public static final class SubtitleLoadResult {
        public final SubtitleState state;
        public final LoadError error;
        public SubtitleLoadResult(SubtitleState state, LoadError error) {
            this.state = state;
            this.error = error;
        }
    }

    public static Intent createPickerIntent() {
        return new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType("*/*").putExtra(Intent.EXTRA_MIME_TYPES, new String[]{"text/x-ssa", "text/x-ass", "text/plain", "application/octet-stream"});
    }

    public static boolean canRead(Uri uri) {
        if (uri == null || !"content".equals(uri.getScheme()) || AndroidUtilities.isInternalUri(uri)) return false;
        try (var cursor = ApplicationLoader.applicationContext.getContentResolver().query(uri,
                new String[]{OpenableColumns.SIZE}, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst() || cursor.isNull(0)) return false;
            long size = cursor.getLong(0);
            return size > 0 && size <= 8 * 1024 * 1024;
        }
    }

    public static SubtitleLoadResult loadFromUri(Uri uri) {
        String name = MediaController.getFileName(uri);
        String lower = name == null ? "" : name.toLowerCase(Locale.ROOT);
        if (!lower.endsWith(".ass") && !lower.endsWith(".ssa")) return new SubtitleLoadResult(null, LoadError.UNSUPPORTED_FORMAT);
        String path = MediaController.copyFileToCache(uri, lower.substring(lower.length() - 3), 8 * 1024 * 1024);
        if (path == null || new File(path).length() == 0) return new SubtitleLoadResult(null, LoadError.LOAD_FAILED);
        return new SubtitleLoadResult(new SubtitleState(path, "text/x-ssa", name), null);
    }
}
