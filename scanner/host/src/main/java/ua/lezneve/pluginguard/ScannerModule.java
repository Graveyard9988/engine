package ua.lezneve.pluginguard;

import android.content.Context;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import java.io.*;

public final class ScannerModule {
    private ScannerModule() {}

    public static String abi() {
        String[] supported = Process.is64Bit() ? Build.SUPPORTED_64_BIT_ABIS : Build.SUPPORTED_32_BIT_ABIS;
        return supported.length == 0 ? "" : supported[0];
    }

    public static String digest() {
        switch (abi()) {
            case "arm64-v8a": return BuildConfig.SCANNER_ARM64_V8A;
            case "armeabi-v7a": return BuildConfig.SCANNER_ARMEABI_V7A;
            case "x86_64": return BuildConfig.SCANNER_X86_64;
            default: throw new IllegalStateException("Unsupported scanner ABI");
        }
    }

    private static File file(Context context) {
        return new File(context.getNoBackupFilesDir(), "plugin-scanner.so");
    }

    public static boolean installed(Context context) {
        return file(context).isFile();
    }

    public static synchronized boolean remove(Context context) {
        return !installed(context) || file(context).delete();
    }

    public static synchronized void install(Context context, InputStream source) throws IOException {
        byte[] bytes = AnalyzerService.readBounded(source, PluginGuard.MAX_INPUT);
        if (!PluginGuard.sha256(bytes).equals(digest())) throw new IOException("Invalid scanner digest");
        File target = file(context);
        File temp = File.createTempFile("scanner-", ".pending", target.getParentFile());
        try {
            try (FileOutputStream out = new FileOutputStream(temp)) {
                if (!temp.setReadOnly()) throw new IOException("Cannot protect scanner");
                out.write(bytes);
                out.getFD().sync();
            }
            if (!temp.renameTo(target)) throw new IOException("Cannot install scanner");
        } finally {
            temp.delete();
        }
    }

    static synchronized ParcelFileDescriptor open(Context context) throws Exception {
        try (FileInputStream in = new FileInputStream(file(context))) {
            if (!PluginGuard.sha256(AnalyzerService.readBounded(in, PluginGuard.MAX_INPUT)).equals(digest()))
                throw new IOException("Scanner version mismatch");
            in.getChannel().position(0);
            return ParcelFileDescriptor.dup(in.getFD());
        }
    }

    public static boolean verified(Context context) {
        try (ParcelFileDescriptor ignored = open(context)) {
            return true;
        } catch (Exception e) {
            return false;
        }
    }
}
