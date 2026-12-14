import app.exteraless.plugins.runtime.PackRuntimeFiles;
import java.io.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;

public class PackRuntimeFilesTest {
    static int checks;
    static void ok(boolean value) { if (!value) throw new AssertionError(); checks++; }
    interface Operation { void run() throws Exception; }
    static void rejects(Operation action) throws Exception {
        try { action.run(); } catch (IOException expected) { checks++; return; }
        throw new AssertionError("Expected rejection");
    }
    static String hash(byte[] value) throws Exception {
        StringBuilder out = new StringBuilder();
        for (byte b : MessageDigest.getInstance("SHA-256").digest(value))
            out.append(String.format("%02x", b & 255));
        return out.toString();
    }
    public static void main(String[] args) throws Exception {
        Path scratch = Paths.get(args[0]).toRealPath();
        Path root = Files.createTempDirectory(scratch, "java-files-test-");
        String abi = System.getenv().getOrDefault("ENGINE_ABI", "arm64-v8a");
        Path stage = root.resolve("stage");
        Files.createDirectories(stage);
        Map<String,String> inventory = new HashMap<>();
        String[] assets = {
            "bootstrap.imy", "stdlib-common.imy", "stdlib-" + abi + ".imy",
            "requirements-common.imy", "app.imy", "cacert.pem",
            "bootstrap-native/" + abi + "/java/chaquopy.so"
        };
        for (String name : assets) {
            Path file = stage.resolve("assets/chaquopy/" + name);
            Files.createDirectories(file.getParent());
            byte[] data = ("fixture:" + name).getBytes("UTF-8");
            Files.write(file, data); inventory.put(name, hash(data));
        }
        for (String name : PackRuntimeFiles.NATIVE_ORDER) {
            Path file = stage.resolve("jni/" + abi + "/" + name);
            Files.createDirectories(file.getParent()); Files.write(file, new byte[]{1,2,3});
        }
        PackRuntimeFiles files = new PackRuntimeFiles(stage.toFile(), abi);
        files.verifyAssets(inventory); checks++;
        ok(files.bootstrapPath().contains("stdlib-common.imy"));
        ok(files.optionalAssetPath("chaquopy/missing.imy") == null);
        ok(files.optionalAssetPath("chaquopy/app.imy").endsWith("app.imy"));
        for (String path : new String[]{"../escape","chaquopy/../escape","chaquopy//bad",
                "chaquopy/a\\b","chaquopy/c:bad","chaquopy/./app.imy","/chaquopy/app.imy"}) {
            rejects(() -> files.optionalAssetPath(path));
        }
        rejects(() -> files.nativeLibrary("libunlisted.so"));
        rejects(files::requireNativeReadOnly);
        Map<String,String> bad = new HashMap<>(inventory);
        bad.put("app.imy", "0".repeat(64));
        rejects(() -> files.verifyAssets(bad));
        Map<String,String> omitted = new HashMap<>(inventory);
        omitted.remove("bootstrap.imy");
        rejects(() -> files.verifyAssets(omitted));
        Files.write(stage.resolve("assets/chaquopy/app.imy"), new byte[]{9});
        rejects(() -> files.verifyAssets(inventory));
        System.out.println("PackRuntimeFiles checks passed: " + checks);
        System.out.println("Synthetic fixtures retained under: " + root);
    }
}
