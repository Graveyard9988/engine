import desu.inugram.core.engines.EngineArchive;
import desu.inugram.core.engines.EnginePackIntegrity;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.GeneralSecurityException;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.Signature;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;
import java.util.HexFormat;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

public final class EngineSmoke {
    public static void main(String[] args) throws Exception {
        if (args.length == 1) verifyCatalog(Path.of(args[0]));
        else if (args.length == 7) verifyArchive(args);
        else throw new IllegalArgumentException("Expected a catalog directory or seven archive arguments");
    }

    interface Check { void run() throws Exception; }

    static void rejects(Check action) throws Exception {
        try {
            action.run();
        } catch (GeneralSecurityException expected) {
            return;
        }
        throw new AssertionError("Expected rejection");
    }

    private static void verifyCatalog(Path dir) throws Exception {
        var generator = KeyPairGenerator.getInstance("EC");
        generator.initialize(new ECGenParameterSpec("secp256r1"));
        var pair = generator.generateKeyPair();
        var sender = Signature.getInstance("SHA256withECDSA");
        byte[] catalog = "{\"schema\":1}".getBytes(StandardCharsets.UTF_8);
        sender.initSign(pair.getPrivate());
        sender.update(catalog);
        byte[] signature = sender.sign();
        byte[] trusted = pair.getPublic().getEncoded();
        EnginePackIntegrity.verifyCatalog(catalog, signature, trusted);
        rejects(() -> EnginePackIntegrity.verifyCatalog(Arrays.copyOf(catalog, catalog.length + 1), signature, trusted));
        byte[] otherKey = generator.generateKeyPair().getPublic().getEncoded();
        rejects(() -> EnginePackIntegrity.verifyCatalog(catalog, signature, otherKey));

        byte[] artifact = {1, 2, 3};
        String digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(artifact));
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        EnginePackIntegrity.copyVerified(new ByteArrayInputStream(artifact), output, artifact.length, digest);
        if (!Arrays.equals(artifact, output.toByteArray())) throw new AssertionError("Changed payload");
        rejects(() -> EnginePackIntegrity.copyVerified(new ByteArrayInputStream(new byte[]{1, 2, 4}),
                new ByteArrayOutputStream(), artifact.length, digest));
        rejects(() -> EnginePackIntegrity.copyVerified(new ByteArrayInputStream(artifact),
                new ByteArrayOutputStream(), 2, digest));
        rejects(() -> EnginePackIntegrity.copyVerified(new ByteArrayInputStream(artifact),
                new ByteArrayOutputStream(), 4, digest));
        rejects(() -> EnginePackIntegrity.copyVerified(new ByteArrayInputStream(artifact),
                new ByteArrayOutputStream(), EnginePackIntegrity.MAX_PACK_BYTES + 1, digest));
        System.out.println("EnginePackIntegrity: 8 cases passed");
        var pemPath = dir.resolve("trusted-test-public-key.spki.txt");
        if (!Files.exists(pemPath)) pemPath = dir.resolve("public-key.spki.pem");
        var pem = Files.readString(pemPath)
                .replace("-----BEGIN PUBLIC KEY-----", "").replace("-----END PUBLIC KEY-----", "")
                .replaceAll("\\s", "");
        var decoder = java.util.Base64.getDecoder();
        var fixtureCatalog = Files.readAllBytes(dir.resolve("catalog.json"));
        var fixtureSignature = decoder.decode(Files.readString(dir.resolve("catalog.sig")).strip());
        EnginePackIntegrity.verifyCatalog(fixtureCatalog, fixtureSignature, decoder.decode(pem));
        System.out.println("Node-generated signed catalog verified by Java");
    }

    private static void unpack(Path file, Path dir, String id, String host, String version) throws Exception {
        try (var input = Files.newInputStream(file)) {
            new EngineArchive(System.getenv().getOrDefault("ENGINE_ABI", "arm64-v8a"))
                    .unpack(input, dir.toFile(), id, host, version);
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

    private static void verifyArchive(String[] args) throws Exception {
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
