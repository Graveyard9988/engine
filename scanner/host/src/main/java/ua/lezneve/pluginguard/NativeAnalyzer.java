package ua.lezneve.pluginguard;
final class NativeAnalyzer {
    static { System.loadLibrary("guard_loader"); }
    static native byte[] analyze(int fd, byte[] bytes, int engine);
    private NativeAnalyzer() {}
}
