package app.exteraless.plugins.runtime;

import java.io.*;
import java.security.*;
import java.util.*;

public final class PackRuntimeFiles {
    public final String abi;
    public static final String[] NATIVE_ORDER = {
        "libc++_shared.so", "libcrypto_python.so", "libssl_python.so",
        "libsqlite3_python.so", "libcrypto_chaquopy.so", "libssl_chaquopy.so",
        "libsqlite3_chaquopy.so", "libpython3.11.so", "libpython3.so", "libchaquopy_java.so"
    };
    private static final long MAX_BYTES = 128L * 1024 * 1024;
    private final File stage;

    public PackRuntimeFiles(File stage, String abi) throws IOException {
        if (!"arm64-v8a".equals(abi) && !"armeabi-v7a".equals(abi)) throw new IOException("Invalid architecture");
        this.abi = abi;
        this.stage = stage.getCanonicalFile();
        if (!this.stage.isDirectory()) throw new IOException("Missing runtime stage");
    }

    public File nativeDirectory() throws IOException {
        return directory("jni/" + abi);
    }

    public File nativeLibrary(String name) throws IOException {
        if (!Arrays.asList(NATIVE_ORDER).contains(name)) throw new IOException("Unknown native library");
        return file("jni/" + abi + "/" + name, false);
    }

    public File asset(String path) throws IOException {
        if (!path.startsWith("chaquopy/")) throw new IOException("Not a Chaquopy asset");
        return file("assets/" + path, false);
    }

    public String optionalAssetPath(String path) throws IOException {
        if (path == null || !path.startsWith("chaquopy/")) throw new IOException("Not a Chaquopy asset");
        File result = file("assets/" + path, true);
        return result == null ? null : result.getPath();
    }

    public void verifyAssets(Map<String, String> inventory) throws IOException {
        if (inventory.isEmpty() || inventory.size() > 20000) throw new IOException("Invalid asset inventory");
        long total = 0;
        for (Map.Entry<String, String> entry : inventory.entrySet()) {
            File file = asset("chaquopy/" + entry.getKey());
            total += file.length();
            if (total > MAX_BYTES) throw new IOException("Asset limit exceeded");
            String expected = entry.getValue();
            if (expected == null || !expected.matches("[0-9a-f]{40}|[0-9a-f]{64}"))
                throw new IOException("Invalid asset digest");
            if (!expected.equals(digest(file, expected.length() == 40 ? "SHA-1" : "SHA-256")))
                throw new IOException("Asset digest mismatch");
        }
        for (String required : new String[] {
                "bootstrap.imy", "stdlib-common.imy", "stdlib-" + abi + ".imy",
                "requirements-common.imy", "app.imy", "cacert.pem",
                "bootstrap-native/" + abi + "/java/chaquopy.so"}) {
            if (!inventory.containsKey(required)) throw new IOException("Unlisted required runtime asset");
        }
        asset("chaquopy/bootstrap.imy");
        asset("chaquopy/stdlib-common.imy");
        asset("chaquopy/stdlib-" + abi + ".imy");
        asset("chaquopy/requirements-common.imy");
        asset("chaquopy/app.imy");
        asset("chaquopy/cacert.pem");
        asset("chaquopy/bootstrap-native/" + abi + "/java/chaquopy.so");
        for (String library : NATIVE_ORDER) nativeLibrary(library);
    }

    public String bootstrapPath() throws IOException {
        return asset("chaquopy/stdlib-common.imy").getPath() + File.pathSeparator
            + asset("chaquopy/bootstrap.imy").getPath() + File.pathSeparator
            + directory("assets/chaquopy/bootstrap-native/" + abi).getPath();
    }

    public void requireNativeReadOnly() throws IOException {
        for (String library : NATIVE_ORDER) requireReadOnly(nativeLibrary(library));
        requireReadOnly(asset("chaquopy/bootstrap-native/" + abi + "/java/chaquopy.so"));
    }

    public static void requireReadOnly(File file) throws IOException {
        if (file.canWrite()) throw new IOException("Native runtime must be read-only before loading");
    }

    private File directory(String relative) throws IOException {
        File result = checked(relative);
        if (!result.isDirectory()) throw new IOException("Missing runtime directory");
        return result;
    }

    private File file(String relative, boolean optional) throws IOException {
        File result = checked(relative);
        if (optional && !result.exists()) return null;
        if (!result.isFile()) throw new IOException("Missing runtime file");
        if (result.length() > MAX_BYTES) throw new IOException("Runtime file exceeds limit");
        return result;
    }

    private File checked(String relative) throws IOException {
        if (relative == null || relative.isEmpty() || relative.indexOf('\\') >= 0 || relative.indexOf(':') >= 0)
            throw new IOException("Invalid runtime path");
        for (String part : relative.split("/", -1)) {
            if (!part.matches("[A-Za-z0-9_.+-]+") || part.equals(".") || part.equals(".."))
                throw new IOException("Invalid runtime path");
        }
        File result = new File(stage, relative);
        if (!result.equals(result.getCanonicalFile())) throw new IOException("Runtime symlink rejected");
        return result;
    }

    private static String digest(File file, String algorithm) throws IOException {
        try {
            MessageDigest digest = MessageDigest.getInstance(algorithm);
            long count = 0;
            try (InputStream input = new FileInputStream(file)) {
                byte[] buffer = new byte[65536];
                for (int read; (read = input.read(buffer)) != -1;) {
                    count += read;
                    if (count > MAX_BYTES) throw new IOException("Runtime file exceeds limit");
                    digest.update(buffer, 0, read);
                }
            }
            StringBuilder result = new StringBuilder();
            for (byte value : digest.digest()) result.append(String.format(Locale.ROOT, "%02x", value & 255));
            return result.toString();
        } catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
    }
}
