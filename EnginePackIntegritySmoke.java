import desu.inugram.core.engines.EnginePackIntegrity;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.Signature;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;
import java.util.HexFormat;

class EnginePackIntegritySmoke {
    interface Check { void run() throws Exception; }

    static void rejects(Check action) throws Exception {
        try {
            action.run();
        } catch (GeneralSecurityException expected) {
            return;
        }
        throw new AssertionError("Expected rejection");
    }

    public static void main(String[] args) throws Exception {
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
        if (args.length == 1) {
            var dir = java.nio.file.Path.of(args[0]);
            var pemPath = dir.resolve("trusted-test-public-key.spki.txt");
            if (!java.nio.file.Files.exists(pemPath)) pemPath = dir.resolve("public-key.spki.pem");
            var pem = java.nio.file.Files.readString(pemPath)
                    .replace("-----BEGIN PUBLIC KEY-----", "").replace("-----END PUBLIC KEY-----", "")
                    .replaceAll("\\s", "");
            var decoder = java.util.Base64.getDecoder();
            var fixtureCatalog = java.nio.file.Files.readAllBytes(dir.resolve("catalog.json"));
            var fixtureSignature = decoder.decode(java.nio.file.Files.readString(dir.resolve("catalog.sig")).strip());
            EnginePackIntegrity.verifyCatalog(fixtureCatalog, fixtureSignature, decoder.decode(pem));
            System.out.println("Node-generated signed catalog verified by Java");
        }
    }
}
