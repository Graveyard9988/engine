# native engine checks

`bridge check-boundary` checks the two Android Gradle files, the plugin manager, QuickJS entry points, Cargo manifest and JNI bindings. it expects 71 JNI names across QuickJs, PluginJvm, PluginXposed and NativePixels. the external build profile retains Kotlin hooks and excludes the embedded Rust, LSPlant and Shadowhook tasks.

`bridge check-host-apk` examines the compiled APK. it requires the bridge and rejects bundled native engines, Python assets, provider classes and duplicate DEX definitions. supplying `--extera` checks provider references to host types. adding `--sdk "$ANDROID_HOME"` checks host methods and fields, including inherited members. these tests do not run Android code. see the [host guide](README.md) for the device checks.
