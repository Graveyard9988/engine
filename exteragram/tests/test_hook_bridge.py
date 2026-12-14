from pathlib import Path
import subprocess
import tempfile
import unittest


XPOSED = Path(__file__).resolve().parents[1] / "overlay/engine/java/de/robv/android/xposed"
STUBS = {
    "android.util.Log": """
        public class Log {
            public static void e(String tag, String msg, Throwable t) { throw new AssertionError(t); }
        }
    """,
    "androidx.annotation.Nullable": "public @interface Nullable {}",
    "org.lsposed.hiddenapibypass.HiddenApiBypass": """
        public class HiddenApiBypass {
            public static boolean addHiddenApiExemptions(String x) { throw new UnsupportedOperationException(); }
        }
    """,
    "desu.inugram.helpers.plugins.QuickJs": """
        public class QuickJs {
            public static class Companion { public static void ensureLoaded() {} }
        }
    """,
    "desu.inugram.helpers.plugins.platform.PluginXposed": """
        import java.lang.reflect.*;
        import java.util.function.Function;

        public class PluginXposed {
            public static final PluginXposed INSTANCE = new PluginXposed();
            public interface Layer {
                Object dispatch(Object receiver, Object[] args, Function<Object[], Object> next) throws Throwable;
            }
            public static Layer layer;
            public boolean ensureReady() { return true; }
            public Method attachLayer(Member m, Layer l) { layer = l; return (Method) m; }
            public boolean detachLayer(Member m, Layer l) { return true; }
            public static class Native {
                public static final Native INSTANCE = new Native();
                public Object nativeAllocateInstance(Class<?> c) { return null; }
                public boolean nativeIsHooked(Member t) { return false; }
                public boolean nativeDisableProfileSaver() { return false; }
            }
        }
    """,
}

PROBE = """
import de.robv.android.xposed.*;
import desu.inugram.helpers.plugins.platform.PluginXposed;

public class Probe {
    public Object outer(Object value) { throw new AssertionError(); }
    public static Object inner() { throw new AssertionError(); }

    public static void main(String[] args) throws Throwable {
        Probe self = new Probe();
        var failure = new IllegalStateException();
        XposedBridge.hookMethod(Probe.class.getMethod("inner"), new XC_MethodHook() {
            protected void beforeHookedMethod(MethodHookParam p) {
                assert p.thisObject == null && p.args.length == 0;
                p.setResult("nested");
            }
        });
        var inner = PluginXposed.layer;
        XposedBridge.hookMethod(Probe.class.getMethod("outer", Object.class), new XC_MethodHook() {
            protected void beforeHookedMethod(MethodHookParam p) throws Throwable {
                assert p.thisObject == self;
                p.args[0] = inner.dispatch(null, new Object[0], a -> { throw new AssertionError(); });
            }
            protected void afterHookedMethod(MethodHookParam p) {
                if (!p.hasThrowable()) p.setResult(p.getResult() + "!");
            }
        });
        var outer = PluginXposed.layer;
        Object[] values = {"input"};
        Object result = outer.dispatch(self, values, a -> {
            assert a == values;
            return a[0];
        });
        assert result.equals("nested!");
        try {
            outer.dispatch(self, values, a -> { throw failure; });
            throw new AssertionError();
        } catch (IllegalStateException e) {
            assert e == failure;
        }
    }
}
"""


class HookBridgeTest(unittest.TestCase):
    def test_direct_dispatch(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, code in STUBS.items():
                package, _, cls = name.rpartition(".")
                (root / f"{cls}.java").write_text(f"package {package};\n{code}")
            (root / "Probe.java").write_text(PROBE)
            sources = ["XposedBridge.java", "XC_MethodHook.java", "callbacks/IXUnhook.java", "callbacks/XCallback.java"]
            subprocess.run(["javac", "-d", root, *root.glob("*.java"), *(XPOSED / f for f in sources)], check=True)
            subprocess.run(["java", "-ea", "-cp", root, "Probe"], check=True)
