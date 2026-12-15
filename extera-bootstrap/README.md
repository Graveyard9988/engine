# exteraGram ARM64 bootstrap

the app opens a fresh, verified staging directory in private storage. A dedicated class loader owns the Python provider, Chaquopy and this platform adapter. the adapter verifies the Chaquopy asset inventory, loads the Python libraries and starts Python 3.11 using the staged files.

`cargo run --locked -- assemble` compiles the adapter, replaces the precompiled importer inside `bootstrap.imy` with the pack-aware source, adds its license and recalculates the hashes. the base importer comes from the [pinned Chaquopy fork](https://github.com/exteraless/chaquopy/tree/eab341a401913ac50254ff20e9efeebeaae872ef).

`cargo test --locked --features python sdk::bootstrap` exercises the importer with temporary archives. `PackRuntimeFilesTest.java` validates inventory, paths and required files. Android startup still needs a device test.
