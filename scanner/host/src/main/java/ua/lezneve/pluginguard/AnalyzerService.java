package ua.lezneve.pluginguard;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import java.io.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicBoolean;

/** Runs in its own isolated UID. Never starts either plugin engine. */
public final class AnalyzerService extends Service {
    private final AtomicBoolean busy = new AtomicBoolean();
    private final ScheduledExecutorService watchdog = Executors.newSingleThreadScheduledExecutor();
    private final IAnalyzer.Stub binder = new IAnalyzer.Stub() {
        @Override public void analyze(ParcelFileDescriptor module, ParcelFileDescriptor input, ParcelFileDescriptor output, int engine) {
            if (module == null || input == null || output == null || !busy.compareAndSet(false, true)) {
                close(module); close(input); close(output); return;
            }
            // The watchdog kills ONLY this isolated process, including stalled JNI.
            ScheduledFuture<?> deadline = watchdog.schedule(() -> Process.killProcess(Process.myPid()), 12, TimeUnit.SECONDS);
            try (ParcelFileDescriptor library = module;
                 InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(input);
                 OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(output)) {
                byte[] bytes = readBounded(in, 8 * 1024 * 1024);
                if (bytes.length == 0 || (engine != 1 && engine != 2)) return;
                byte[] report = NativeAnalyzer.analyze(library.getFd(), bytes, engine);
                if (report == null || report.length > 16 * 1024 * 1024) return;
                out.write(report);
            } catch (IOException | RuntimeException | LinkageError ignored) {
                // Empty/truncated response is a failure on the client. Do not log user data.
            } finally {
                deadline.cancel(false); busy.set(false);
            }
        }
    };
    @Override public IBinder onBind(Intent intent) { return binder; }
    @Override public void onDestroy() { watchdog.shutdown(); super.onDestroy(); }
    static byte[] readBounded(InputStream in, int limit) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buffer = new byte[8192];
        int n;
        while ((n = in.read(buffer)) != -1) {
            if (n > limit - out.size()) throw new IOException("size limit");
            out.write(buffer, 0, n);
        }
        return out.toByteArray();
    }
    static void close(Closeable c) { if(c != null) try { c.close(); } catch(IOException ignored) {} }
}
