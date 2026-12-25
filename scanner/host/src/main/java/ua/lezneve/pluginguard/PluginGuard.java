package ua.lezneve.pluginguard;

import android.content.*;
import android.os.*;
import org.json.*;
import java.io.*;
import java.nio.ByteBuffer;
import java.nio.charset.*;
import java.security.MessageDigest;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;

/** Host-side gate. No plugin runs here. Call scan asynchronously from the host. */
public final class PluginGuard {
    public enum Engine {
        EXTERA(1, "extera"), INU(2, "inu");
        final int id;
        final String wire;
        Engine(int id, String wire) { this.id = id; this.wire = wire; }
    }

    public enum Decision { NO_FINDINGS, REVIEW, BLOCK, INCOMPLETE }

    public static final int MAX_INPUT = 8 * 1024 * 1024;
    private static final int MAX_REPORT = 16 * 1024 * 1024;
    private static final int MAX_CACHE_ENTRIES = 128;
    private static final String CACHE_DIR_NAME = "pluginguard_cache_v1";

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final ExecutorService WORK = Executors.newSingleThreadExecutor();
    private static final ScheduledExecutorService TIMER = Executors.newSingleThreadScheduledExecutor();
    private static final AtomicBoolean BUSY = new AtomicBoolean();
    private static final Object CACHE_LOCK = new Object();

    /** Snapshot is private, immutable to caller, and bound to the chosen host engine. */
    public static final class Candidate {
        private final byte[] bytes;
        private final Engine engine;
        private final String digest;

        private Candidate(byte[] bytes, Engine engine) {
            if (bytes == null || bytes.length == 0 || bytes.length > MAX_INPUT || engine == null) {
                throw new IllegalArgumentException("invalid plugin snapshot");
            }
            this.bytes = bytes.clone();
            this.engine = engine;
            this.digest = PluginGuard.sha256(this.bytes);
        }

        public static Candidate fromBytes(byte[] bytes, Engine engine) {
            return new Candidate(bytes, engine);
        }

        public static Candidate fromInuSource(String source) {
            if (source == null || source.length() > MAX_INPUT) {
                throw new IllegalArgumentException("source size");
            }
            // Round-trip prevents unpaired UTF-16 surrogates from silently changing bytes.
            byte[] data = source.getBytes(StandardCharsets.UTF_8);
            if (!source.equals(new String(data, StandardCharsets.UTF_8))) {
                throw new IllegalArgumentException("invalid Unicode");
            }
            return new Candidate(data, Engine.INU);
        }

        public String sha256() { return digest; }
        public Engine engine() { return engine; }
    }

    public static final class Result {
        private final Candidate candidate;
        private final Decision decision;
        private final String riskLevel;
        private final boolean traversalComplete;
        private final int findingsCount;
        private final String report;
        private final String error;

        private Result(Candidate c, Decision d, String riskLevel, boolean traversalComplete, int findingsCount, String r, String e) {
            this.candidate = c;
            this.decision = d;
            this.riskLevel = riskLevel;
            this.traversalComplete = traversalComplete;
            this.findingsCount = findingsCount;
            this.report = r;
            this.error = e;
        }

        public Decision decision() { return decision; }
        public String riskLevel() { return riskLevel; }
        public boolean traversalComplete() { return traversalComplete; }
        public int findingsCount() { return findingsCount; }

        /** Immutable JSON string, only from a validated report. Render text, not HTML. */
        public String reportJson() { return report; }
        public String error() { return error; }

        /**
         * For NO_FINDINGS or an explicitly acknowledged report with unresolved findings.
         * A valid result is not a guarantee of safety. Runtime grants remain mandatory.
         */
        public Approved approve(boolean reviewed) {
            if (report == null || !(decision == Decision.NO_FINDINGS ||
                    (reviewed && (decision == Decision.REVIEW || decision == Decision.INCOMPLETE)))) {
                throw new IllegalStateException("plugin not approved");
            }
            return new Approved(candidate);
        }

        public Approved approveDevInstall() {
            if (report != null && candidate.engine == Engine.INU && decision == Decision.INCOMPLETE) {
                return new Approved(candidate);
            }
            return approve(false);
        }
    }

    public static final class Approved {
        private final Candidate candidate;
        private Approved(Candidate c) { candidate = c; }
        public Engine engine() { return candidate.engine; }
        public String sha256() { return candidate.digest; }
        /** Install these exact bytes, never re-open the original input path. */
        public byte[] bytes() { return candidate.bytes.clone(); }
        public String inuSource() {
            if (engine() != Engine.INU) throw new IllegalStateException("wrong engine");
            try { return utf8(candidate.bytes); }
            catch (CharacterCodingException e) { throw new IllegalStateException("invalid UTF-8", e); }
        }
        public boolean matches(byte[] data) {
            return data != null && data.length == candidate.bytes.length && MessageDigest.isEqual(candidate.bytes, data);
        }
    }

    public static Approved confirmUnscannedInstall(Candidate candidate) {
        return new Approved(Objects.requireNonNull(candidate));
    }

    public interface Callback { void complete(Result result); }
    private static Result failure(Candidate c, String reason) {
        return new Result(c, Decision.INCOMPLETE, "unknown", false, 0, null, reason);
    }
    private PluginGuard() {}

    /** Runs a module change on the scan thread, between scans. */
    static void exclusive(Callable<Void> change) throws IOException {
        try {
            WORK.submit(change).get();
        } catch (ExecutionException e) {
            throw new IOException(e.getCause());
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new InterruptedIOException();
        }
    }

    /** Clear all locally cached scan reports inside host-private storage. */
    public static void clearCache(Context context) {
        Objects.requireNonNull(context);
        File dir = cacheDir(context.getApplicationContext());
        synchronized (CACHE_LOCK) {
            File[] files = dir.listFiles();
            if (files != null) {
                for (File f : files) {
                    //noinspection ResultOfMethodCallIgnored
                    f.delete();
                }
            }
        }
    }

    /** Callback delivered once on the main looper, using host-private validated cache when valid. */
    public static void scan(Context context, Candidate candidate, Callback callback) {
        scanInternal(context, candidate, callback, true);
    }

    /** Same as scan, but bypasses reading from the local cache (still updates cache on valid result). */
    public static void scanUncached(Context context, Candidate candidate, Callback callback) {
        scanInternal(context, candidate, callback, false);
    }

    private static void scanInternal(Context context, Candidate candidate, Callback callback, boolean useCache) {
        Objects.requireNonNull(context);
        Objects.requireNonNull(candidate);
        Objects.requireNonNull(callback);
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            MAIN.post(() -> callback.complete(failure(candidate, "Android 8.0+")));
            return;
        }
        Context app = context.getApplicationContext();

        if (!BUSY.compareAndSet(false, true)) {
            MAIN.post(() -> callback.complete(failure(candidate, "analyzer_busy")));
            return;
        }
        AtomicBoolean delivered = new AtomicBoolean();
        AtomicReference<ParcelFileDescriptor[]> descriptors = new AtomicReference<>();
        AtomicReference<ServiceConnection> connection = new AtomicReference<>();
        Callback deliver = result -> {
            if (delivered.compareAndSet(false, true)) MAIN.post(() -> callback.complete(result));
        };
        ScheduledFuture<?> timeout = TIMER.schedule(() -> {
            deliver.complete(failure(candidate, "analyzer_timeout"));
            closeAll(descriptors.get());
            ServiceConnection c = connection.getAndSet(null);
            if (c != null) unbind(app, c);
        }, 16, TimeUnit.SECONDS);
        WORK.execute(() -> {
            Result result;
            try {
                if (!ScannerModule.verified(app)) throw new IOException("Scanner module unavailable");
                result = useCache ? readCached(app, candidate) : null;
                if (result == null) {
                    result = scanWorker(app, candidate, descriptors, connection, delivered);
                    if (result.reportJson() != null) {
                        writeCached(app, candidate, result.reportJson());
                    }
                }
            } catch (Exception | LinkageError e) {
                result = failure(candidate, "analyzer_unavailable_or_invalid_report");
            } finally {
                timeout.cancel(false);
                closeAll(descriptors.getAndSet(null));
                ServiceConnection c = connection.getAndSet(null);
                if (c != null) unbind(app, c);
                BUSY.set(false);
            }
            deliver.complete(result);
        });
    }

    private static File cacheDir(Context app) {
        File base = app.getNoBackupFilesDir();
        if (base == null) base = app.getFilesDir();
        return new File(base, CACHE_DIR_NAME);
    }

    private static File cacheFile(Context app, Candidate candidate) {
        ScannerModule.Pin pin = ScannerModule.current(app);
        String keyInput = pin.version + ":" + pin.digest + ":" + candidate.engine.wire + ":" + candidate.digest;
        String keyHex = sha256(keyInput.getBytes(StandardCharsets.UTF_8));
        return new File(cacheDir(app), keyHex + ".json");
    }

    private static Result readCached(Context app, Candidate candidate) {
        File file = cacheFile(app, candidate);
        synchronized (CACHE_LOCK) {
            if (!file.isFile() || file.length() <= 0 || file.length() > MAX_REPORT) {
                return null;
            }
            try (InputStream in = new BufferedInputStream(new FileInputStream(file))) {
                byte[] bytes = AnalyzerService.readBounded(in, MAX_REPORT);
                return validate(app, candidate, utf8(bytes));
            } catch (Exception e) {
                // Reject and purge tampered or stale cached reports.
                //noinspection ResultOfMethodCallIgnored
                file.delete();
                return null;
            }
        }
    }

    private static void writeCached(Context app, Candidate candidate, String reportJson) {
        File dir = cacheDir(app);
        File target = cacheFile(app, candidate);
        byte[] bytes = reportJson.getBytes(StandardCharsets.UTF_8);
        if (bytes.length > MAX_REPORT) return;
        synchronized (CACHE_LOCK) {
            if (!dir.exists() && !dir.mkdirs()) return;
            trimCacheLocked(dir);
            File tmp = new File(dir, target.getName() + ".tmp." + android.os.Process.myTid());
            try {
                try (FileOutputStream out = new FileOutputStream(tmp)) {
                    out.write(bytes);
                    out.getFD().sync();
                }
                if (target.exists()) {
                    //noinspection ResultOfMethodCallIgnored
                    target.delete();
                }
                if (!tmp.renameTo(target)) {
                    //noinspection ResultOfMethodCallIgnored
                    tmp.delete();
                }
            } catch (IOException e) {
                //noinspection ResultOfMethodCallIgnored
                tmp.delete();
            }
        }
    }

    private static void trimCacheLocked(File dir) {
        File[] files = dir.listFiles((d, name) -> name.endsWith(".json"));
        if (files == null || files.length < MAX_CACHE_ENTRIES) return;
        Arrays.sort(files, (left, right) -> Long.compare(left.lastModified(), right.lastModified()));
        int toDelete = files.length - MAX_CACHE_ENTRIES + 1;
        for (int i = 0; i < toDelete; i++) {
            //noinspection ResultOfMethodCallIgnored
            files[i].delete();
        }
    }

    private static Result scanWorker(
            Context app,
            Candidate candidate,
            AtomicReference<ParcelFileDescriptor[]> descriptors,
            AtomicReference<ServiceConnection> connection,
            AtomicBoolean cancelled
    ) throws Exception {
        AtomicReference<IAnalyzer> remote = new AtomicReference<>();
        CountDownLatch ready = new CountDownLatch(1);
        ServiceConnection c = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder binder) {
                remote.set(IAnalyzer.Stub.asInterface(binder)); ready.countDown();
            }
            @Override public void onServiceDisconnected(ComponentName name) {
                remote.set(null); ready.countDown(); closeAll(descriptors.get());
            }
            @Override public void onBindingDied(ComponentName name) {
                remote.set(null); ready.countDown(); closeAll(descriptors.get());
            }
            @Override public void onNullBinding(ComponentName name) { ready.countDown(); }
        };
        if (cancelled.get()) return failure(candidate, "analyzer_timeout");
        if (!app.bindService(new Intent(app, AnalyzerService.class), c, Context.BIND_AUTO_CREATE)) {
            return failure(candidate, "analyzer_bind_failed");
        }
        connection.set(c);
        if (cancelled.get() || !ready.await(3, TimeUnit.SECONDS) || remote.get() == null) {
            return failure(candidate, "analyzer_bind_failed");
        }
        ParcelFileDescriptor[] input = ParcelFileDescriptor.createPipe();
        ParcelFileDescriptor[] output;
        try { output = ParcelFileDescriptor.createPipe(); }
        catch (IOException e) { closeAll(input); throw e; }
        descriptors.set(new ParcelFileDescriptor[]{input[0], input[1], output[0], output[1]});
        if (cancelled.get()) return failure(candidate, "analyzer_timeout");
        // oneway sends only FD handles; the raw plugin and JSON use separate pipes.
        try (ParcelFileDescriptor library = ScannerModule.open(app)) {
            remote.get().analyze(library, input[0], output[1], candidate.engine.id);
        }
        AnalyzerService.close(input[0]);
        AnalyzerService.close(output[1]);
        try (OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(input[1])) {
            out.write(candidate.bytes);
        }
        byte[] report;
        try (InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(output[0])) {
            report = AnalyzerService.readBounded(in, MAX_REPORT);
        }
        if (cancelled.get()) return failure(candidate, "analyzer_timeout");
        return validate(app, candidate, utf8(report));
    }

    private static void closeAll(ParcelFileDescriptor[] fds) {
        if (fds != null) for (ParcelFileDescriptor fd : fds) AnalyzerService.close(fd);
    }

    private static void unbind(Context app, ServiceConnection c) {
        try { app.unbindService(c); } catch (RuntimeException ignored) {}
    }

    private static String utf8(byte[] bytes) throws CharacterCodingException {
        return StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes))
                .toString();
    }

    static String sha256(byte[] bytes) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(bytes);
            StringBuilder b = new StringBuilder(64);
            for (byte x : digest) {
                b.append(Character.forDigit((x >>> 4) & 15, 16));
                b.append(Character.forDigit(x & 15, 16));
            }
            return b.toString();
        } catch (java.security.NoSuchAlgorithmException e) {
            throw new AssertionError(e);
        }
    }

    private static boolean digestOk(String s) { return s.matches("[0-9a-f]{64}"); }

    private static int rank(String severity) throws JSONException {
        switch (severity) {
            case "info": return 0;
            case "caution": return 1;
            case "danger": return 2;
            case "critical": return 3;
            default: throw new JSONException("invalid severity");
        }
    }

    private static String strictString(JSONObject obj, String k) throws JSONException {
        Object v = obj.get(k);
        if (!(v instanceof String)) throw new JSONException("invalid string");
        return (String) v;
    }

    private static int strictInt(JSONObject obj, String k) throws JSONException {
        Object v = obj.get(k);
        if (!(v instanceof Integer)) throw new JSONException("invalid integer");
        return (Integer) v;
    }

    private static Result validate(Context app, Candidate candidate, String raw) throws JSONException {
        JSONTokener tokener = new JSONTokener(raw);
        Object value = tokener.nextValue();
        if (!(value instanceof JSONObject) || tokener.nextClean() != 0) {
            throw new JSONException("invalid report framing");
        }
        JSONObject r = (JSONObject) value;
        if (strictInt(r, "schema") != 1
                || !ScannerModule.current(app).version.equals(strictString(r, "ruleset_version"))
                || !candidate.digest.equals(strictString(r, "sha256"))
                || !candidate.engine.wire.equals(strictString(r, "engine"))) {
            throw new JSONException("report identity mismatch");
        }
        JSONArray findings = r.getJSONArray("findings");
        JSONArray artifacts = r.getJSONArray("artifacts");
        JSONArray limits = r.getJSONArray("limits");
        if (findings.length() > 512 || artifacts.length() == 0 || artifacts.length() > 96 || limits.length() > 512) {
            throw new JSONException("report count limit");
        }
        JSONObject root = artifacts.getJSONObject(0);
        if (!candidate.digest.equals(strictString(root, "sha256"))
                || strictInt(root, "size") != candidate.bytes.length
                || !"root".equals(strictString(root, "path"))) {
            throw new JSONException("root mismatch");
        }
        Object coverage = r.get("traversal_complete");
        if (!(coverage instanceof Boolean) || ((Boolean) coverage) != (limits.length() == 0)) {
            throw new JSONException("coverage mismatch");
        }
        for (int i = 0; i < limits.length(); i++) {
            if (!(limits.get(i) instanceof String)) throw new JSONException("invalid limit");
        }
        Map<String, Integer> sizes = new HashMap<>();
        for (int i = 0; i < artifacts.length(); i++) {
            JSONObject a = artifacts.getJSONObject(i);
            int size = strictInt(a, "size");
            String path = strictString(a, "path");
            if (size < 0 || size > MAX_INPUT || path.length() > 2048 || !digestOk(strictString(a, "sha256")) || sizes.put(path, size) != null) {
                throw new JSONException("invalid artifact");
            }
        }
        int max = -1;
        String maxSeverity = null;
        for (int i = 0; i < findings.length(); i++) {
            JSONObject f = findings.getJSONObject(i);
            String sev = strictString(f, "severity");
            int rank = rank(sev);
            if (rank > max) { max = rank; maxSeverity = sev; }
            Integer size = sizes.get(strictString(f, "artifact"));
            JSONObject loc = f.getJSONObject("location");
            int start = strictInt(loc, "byte_start");
            int end = strictInt(loc, "byte_end");
            if (size == null || start < 0 || end < start || end > size) {
                throw new JSONException("invalid location");
            }
        }
        if (maxSeverity == null ? !r.isNull("max_severity") : !maxSeverity.equals(strictString(r, "max_severity"))) {
            throw new JSONException("severity mismatch");
        }
        Decision expected = max == 3 ? Decision.BLOCK : limits.length() != 0 ? Decision.INCOMPLETE : max >= 0 ? Decision.REVIEW : Decision.NO_FINDINGS;
        if (!expected.name().toLowerCase(Locale.ROOT).equals(strictString(r, "decision"))) {
            throw new JSONException("decision mismatch");
        }
        String format = strictString(root, "format");
        if (expected != Decision.BLOCK && !"source".equals(format)
                && !(candidate.engine == Engine.EXTERA && "zip".equals(format))) {
            return failure(candidate, "unsupported_install_format");
        }
        String riskLevel = r.opt("risk_level") instanceof String ? r.optString("risk_level", "unknown") : "unknown";
        boolean traversal = (Boolean) coverage;
        return new Result(candidate, expected, riskLevel, traversal, findings.length(), raw, null);
    }
}
