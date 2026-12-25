package ua.lezneve.pluginguard;

import android.content.Context;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import android.util.Base64;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.Signature;
import java.security.spec.X509EncodedKeySpec;
import org.json.JSONException;
import org.json.JSONObject;

public final class ScannerModule {
    private static final int HOST_API = 1;
    private static final int MAX_INDEX = 4096;
    private static Pin active;

    private ScannerModule() {}

    /** Scanner build this host may load: the one pinned in the APK or a newer one from a signed index. */
    public static final class Pin {
        public final String version;
        public final String digest;
        private final String index;

        private Pin(String version, String digest, String index) {
            this.version = version;
            this.digest = digest;
            this.index = index;
        }
    }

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

    private static File receipt(Context context) {
        return new File(context.getNoBackupFilesDir(), "plugin-scanner.index");
    }

    // entiny: plugins can write to this storage, so the saved index is verified again on every start.
    public static synchronized Pin current(Context context) {
        if (active == null) {
            Pin pinned = new Pin(BuildConfig.SCANNER_VERSION, digest(), null);
            active = pinned;
            try (InputStream in = new FileInputStream(receipt(context))) {
                Pin saved = parse(new String(AnalyzerService.readBounded(in, MAX_INDEX), StandardCharsets.UTF_8));
                if (newer(saved.version, pinned.version)) active = saved;
            } catch (Exception ignored) {}
        }
        return active;
    }

    /** Returns the build a signed index offers, or null when it is not newer than the current one. */
    public static Pin offer(Context context, String index) throws IOException, GeneralSecurityException, JSONException {
        Pin offered = parse(index);
        return newer(offered.version, current(context).version) ? offered : null;
    }

    private static Pin parse(String index) throws IOException, GeneralSecurityException, JSONException {
        String[] lines = index.trim().split("\n");
        if (index.length() > MAX_INDEX || lines.length != 2) throw new IOException("Invalid scanner index");
        byte[] data = Base64.decode(lines[0], Base64.DEFAULT);
        Signature verifier = Signature.getInstance("SHA256withECDSA");
        verifier.initVerify(KeyFactory.getInstance("EC").generatePublic(
                new X509EncodedKeySpec(Base64.decode(BuildConfig.SCANNER_PUBLIC_KEY, Base64.DEFAULT))));
        verifier.update(data);
        if (!verifier.verify(Base64.decode(lines[1], Base64.DEFAULT))) throw new GeneralSecurityException("Invalid scanner signature");
        JSONObject fields = new JSONObject(new String(data, StandardCharsets.UTF_8));
        String version = fields.getString("version");
        String digest = fields.getJSONObject("modules").getString(abi());
        if (!"scanner".equals(fields.getString("kind")) || fields.getInt("hostApi") != HOST_API
                || !version.matches("[0-9]{1,6}(\\.[0-9]{1,6}){2}") || !digest.matches("[0-9a-f]{64}")) {
            throw new IOException("Incompatible scanner index");
        }
        return new Pin(version, digest, index);
    }

    private static boolean newer(String version, String than) {
        String[] a = version.split("\\."), b = than.split("\\.");
        for (int i = 0; i < 3; i++) {
            int order = Integer.compare(Integer.parseInt(a[i]), Integer.parseInt(b[i]));
            if (order != 0) return order > 0;
        }
        return false;
    }

    public static boolean installed(Context context) {
        return file(context).isFile();
    }

    public static synchronized boolean remove(Context context) {
        if (installed(context) && !file(context).delete()) return false;
        receipt(context).delete();
        active = null;
        return true;
    }

    public static void install(Context context, InputStream source) throws IOException {
        install(context, source, current(context));
    }

    /** Waits for a running scan, so the module never changes under it. */
    public static void install(Context context, InputStream source, Pin pin) throws IOException {
        byte[] bytes = AnalyzerService.readBounded(source, PluginGuard.MAX_INPUT);
        if (!PluginGuard.sha256(bytes).equals(pin.digest)) throw new IOException("Invalid scanner digest");
        PluginGuard.exclusive(() -> replace(context, bytes, pin));
    }

    private static synchronized Void replace(Context context, byte[] bytes, Pin pin) throws IOException {
        if (newer(current(context).version, pin.version)) return null;
        write(file(context), bytes);
        if (pin.index != null) write(receipt(context), pin.index.getBytes(StandardCharsets.UTF_8));
        else receipt(context).delete();
        active = pin;
        return null;
    }

    private static void write(File target, byte[] bytes) throws IOException {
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
            if (!PluginGuard.sha256(AnalyzerService.readBounded(in, PluginGuard.MAX_INPUT)).equals(current(context).digest))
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
