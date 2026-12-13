# Native engine checks

`check_inugram_boundary.py` checks the two Android Gradle files, the plugin manager, QuickJS entry points, Cargo manifest and JNI bindings. It expects 71 JNI names across QuickJs, PluginJvm, PluginXposed and NativePixels. The external build profile retains Kotlin hooks and excludes the embedded Rust, LSPlant and Shadowhook tasks.

`check_host_apk.py` examines the compiled APK. It requires the bridge and rejects bundled native engines, Python assets, provider classes and duplicate DEX definitions. Supplying `--extera` checks provider references to host types. Adding `--sdk "$ANDROID_HOME"` checks host methods and fields, including inherited members. These tests do not run Android code. See the [host guide](README.md) for the device checks.
