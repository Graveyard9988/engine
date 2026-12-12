import desu.inugram.core.engines.EngineArchive;
import desu.inugram.core.engines.EnginePackIntegrity;
import java.io.*;
import java.nio.file.*;
import java.util.zip.*;

public final class EngineArchiveSmoke {
    private static void unpack(Path file, Path dir, String id, String host, String version) throws Exception {
        try (var input = Files.newInputStream(file)) {
            EngineArchive.unpack(input, dir.toFile(), id, host, version);
        }
    }

    private static void reject(Path file, Path root, String id, String host, String version) throws Exception {
        try {
            unpack(file, Files.createTempDirectory(root, "reject-"), id, host, version);
        } catch (IOException expected) {
            return;
        }
        throw new AssertionError("Accepted invalid pack " + file);
    }

    public static void main(String[] args) throws Exception {
        Path file = Path.of(args[0]), root = Path.of(args[1]);
        String id = args[2], host = args[3], version = args[4];
        try (var input = Files.newInputStream(file)) {
            EnginePackIntegrity.copyVerified(input, OutputStream.nullOutputStream(), Long.parseLong(args[5]), args[6]);
        }
        var stage = Files.createTempDirectory(root, "valid-");
        unpack(file, stage, id, host, version);
        reject(file, root, id, "f".repeat(40).equals(host) ? "0".repeat(40) : "f".repeat(40), version);
        reject(file, root, id, host, version + "-different");
        reject(file, root, id.equals("inugram") ? "extera" : "inugram", host, version);
        try {
            unpack(file, stage, id, host, version);
            throw new AssertionError("Overwrote active stage");
        } catch (IOException expected) {
        }
        for (String path : new String[]{"../escape", "/outside", "dex/classes3.dex", "jni/arm64-v8a/libevil.so"}) {
            Path bad = Files.createTempFile(root, "bad-", ".zip");
            try (var out = new ZipOutputStream(Files.newOutputStream(bad))) {
                out.putNextEntry(new ZipEntry(path));
                out.write(new byte[]{1});
            }
            reject(bad, root, id, host, version);
        }
        if (Files.exists(root.resolve("escape"))) throw new AssertionError("File outside staging area");
        System.out.println(id + " archive passed integrity, staging, compatibility and path checks");
    }
}
