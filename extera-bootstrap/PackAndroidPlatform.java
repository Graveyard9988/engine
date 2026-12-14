package app.exteraless.plugins.runtime;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.os.Build;
import com.chaquo.python.Python;
import com.chaquo.python.android.AndroidPlatform;
import java.io.*;
import java.util.*;
import org.json.*;

public final class PackAndroidPlatform extends Python.Platform {
    private static boolean attempted;
    private final String fingerprint;
    private final PackRuntimeFiles files;
    private final RuntimeContext context;
    private final JSONObject build;
    private final String bootstrap;

    private PackAndroidPlatform(Context host, File stage, String fingerprint, String abi) throws Exception {
        this.fingerprint = fingerprint;
        File privateRoot = host.getNoBackupFilesDir().getCanonicalFile();
        File runtimeRoot = stage.getCanonicalFile();
        if (!runtimeRoot.getPath().startsWith(privateRoot.getPath() + File.separator))
            throw new IOException("Runtime must be staged in private no-backup storage");
        files = new PackRuntimeFiles(stage, abi);
        build = new JSONObject(readUtf8(files.asset("chaquopy/build.json"), 1024 * 1024));
        if (!"3.11".equals(build.getString("python_version")))
            throw new IOException("Expected Python 3.11");
        JSONObject assets = build.getJSONObject("assets");
        Map<String, String> inventory = new HashMap<>();
        for (Iterator<String> it = assets.keys(); it.hasNext();) {
            String name = it.next();
            inventory.put(name, assets.getString(name));
        }
        files.verifyAssets(inventory);
        files.requireNativeReadOnly();
        File data = new File(runtimeRoot, "runtime-data");
        context = new RuntimeContext(host, files, data, fingerprint);
        copyCertificate(files.asset("chaquopy/cacert.pem"), new File(context.getFilesDir(), "chaquopy/cacert.pem"));
        bootstrap = files.bootstrapPath();
    }

    public static synchronized void start(Context host, File verifiedStage, String fingerprint, String abi) throws Exception {
        if (fingerprint == null || !fingerprint.matches("[0-9a-f]{64}"))
            throw new IllegalArgumentException("Expected signed archive SHA-256");
        if (!(android.os.Process.is64Bit() ? "arm64-v8a" : "armeabi-v7a").equals(abi)
                || !Arrays.asList(Build.SUPPORTED_ABIS).contains(abi))
            throw new IllegalArgumentException("ARM runtime must match the process");
        if (PackAndroidPlatform.class.getClassLoader() != Python.class.getClassLoader())
            throw new IllegalStateException("Chaquopy classes must belong to the engine classloader");
        if (Python.isStarted()) {
            Python.Platform current = Python.getPlatform();
            if (current instanceof PackAndroidPlatform
                    && fingerprint.equals(((PackAndroidPlatform) current).fingerprint)) return;
            throw new IllegalStateException("Another Python runtime is active; restart required");
        }
        if (attempted) throw new IllegalStateException("Runtime boot was attempted; restart required");
        PackAndroidPlatform platform = new PackAndroidPlatform(host, verifiedStage, fingerprint, abi);
        attempted = true;
        AndroidPlatform.ABI = abi;
        for (String library : PackRuntimeFiles.NATIVE_ORDER) {
            System.load(platform.files.nativeLibrary(library).getPath());
        }
        Python.start(platform);
    }

    @Override public String getPath() {
        return bootstrap;
    }

    @Override public void onStart(Python python) {
        String[] appPath = {"app", "requirements", "stdlib-" + files.abi};
        python.getModule("java.android").callAttr("initialize", context, build, appPath);
    }

    public Application getApplication() {
        return (Application) context.getBaseContext().getApplicationContext();
    }

    public static final class RuntimeContext extends ContextWrapper {
        private final PackRuntimeFiles pack;
        private final File files;
        private final File cache;
        private final String preferencePrefix;

        RuntimeContext(Context host, PackRuntimeFiles pack, File root, String fingerprint) throws IOException {
            super(host.getApplicationContext());
            this.pack = pack;
            files = new File(root, "files");
            cache = new File(root, "cache");
            if ((!files.mkdirs() && !files.isDirectory()) || (!cache.mkdirs() && !cache.isDirectory()))
                throw new IOException("Cannot create private runtime directories");
            preferencePrefix = "extera_runtime_" + fingerprint + "_";
        }

        public String resolveChaquopyAsset(String relativePath) throws IOException {
            return pack.optionalAssetPath(relativePath);
        }

        @Override public File getFilesDir() { return files; }
        @Override public File getCacheDir() { return cache; }
        @Override public Context getApplicationContext() { return this; }
        @Override public ClassLoader getClassLoader() { return PackAndroidPlatform.class.getClassLoader(); }
        @Override public SharedPreferences getSharedPreferences(String name, int mode) {
            return super.getSharedPreferences(preferencePrefix + name, mode);
        }
        @Override public ApplicationInfo getApplicationInfo() {
            ApplicationInfo result = new ApplicationInfo(super.getApplicationInfo());
            try {
                result.nativeLibraryDir = pack.nativeDirectory().getPath();
            } catch (IOException e) {
                throw new IllegalStateException(e);
            }
            return result;
        }
    }

    private static String readUtf8(File file, int limit) throws IOException {
        try (InputStream input = new FileInputStream(file); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[8192];
            for (int read; (read = input.read(buffer)) != -1;) {
                if (out.size() + read > limit) throw new IOException("Build metadata exceeds limit");
                out.write(buffer, 0, read);
            }
            return new String(out.toByteArray(), "UTF-8");
        }
    }

    private static void copyCertificate(File source, File destination) throws IOException {
        if (!destination.getParentFile().mkdirs() && !destination.getParentFile().isDirectory())
            throw new IOException("Cannot create certificate directory");
        try (InputStream input = new FileInputStream(source); OutputStream output = new FileOutputStream(destination)) {
            byte[] buffer = new byte[8192];
            for (int read; (read = input.read(buffer)) != -1;) output.write(buffer, 0, read);
        }
        if (!destination.setReadOnly()) throw new IOException("Cannot seal certificate");
    }
}
