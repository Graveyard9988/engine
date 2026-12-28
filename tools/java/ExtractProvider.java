import com.android.tools.smali.dexlib2.Opcodes;
import com.android.tools.smali.dexlib2.dexbacked.DexBackedDexFile;
import com.android.tools.smali.dexlib2.iface.ClassDef;
import com.android.tools.smali.dexlib2.iface.instruction.ReferenceInstruction;
import com.android.tools.smali.dexlib2.iface.reference.MethodReference;
import com.android.tools.smali.dexlib2.rewriter.DexRewriter;
import com.android.tools.smali.dexlib2.rewriter.RewriterModule;
import com.android.tools.smali.dexlib2.rewriter.Rewriters;
import com.android.tools.smali.dexlib2.rewriter.TypeRewriter;
import com.android.tools.smali.dexlib2.writer.io.FileDataStore;
import com.android.tools.smali.dexlib2.writer.pool.DexPool;
import java.io.BufferedInputStream;
import java.io.File;
import java.util.ArrayDeque;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.regex.Pattern;
import java.util.zip.ZipFile;

public final class ExtractProvider {
    private static final List<String> PROVIDER = List.of(
        "Lapp/exteraless/", "Lcom/exteragram/", "Ltw/nekomimi/nekogram/",
        "Lcom/android/dx/", "Lcom/android/dex/", "Lorg/mvel2/"
    );
    private static final Pattern UI = Pattern.compile(
        "Ldesu/inugram/(?:helpers/plugins/Python(?:PluginUi|PluginTitles|MenuBridge)|" +
        "ui/settings/Python(?:EngineSettingsActivity|EnginePluginList|PluginPermissionsActivity|PluginSettingsActivity))" +
        "(?:\\$[A-Za-z0-9_$-]+)?;"
    );

    private static boolean generated(String name) {
        return name.contains("$$ExternalSyntheticBUOutline") || name.contains("$$ExternalSyntheticBackport")
            || name.contains("$$ExternalSyntheticApiModelOutline");
    }

    public static void main(String[] args) throws Exception {
        Opcodes opcodes = Opcodes.forApi(26);
        DexPool pool = new DexPool(opcodes);
        Map<String, ClassDef> selected = new TreeMap<>(), helpers = new HashMap<>();
        try (ZipFile apk = new ZipFile(args[0])) {
            for (var entry : java.util.Collections.list(apk.entries())) {
                if (!entry.getName().matches("classes(?:[2-9]|[1-9][0-9]+)?\\.dex")) continue;
                if (entry.getSize() <= 0 || entry.getSize() > 64 * 1024 * 1024) {
                    throw new IllegalArgumentException("Invalid DEX size");
                }
                try (var stream = new BufferedInputStream(apk.getInputStream(entry))) {
                    for (ClassDef cls : DexBackedDexFile.fromInputStream(opcodes, stream).getClasses()) {
                        String name = cls.getType();
                        if (name.equals("Lcom/exteragram/messenger/speech/VoiceRecognitionController;")) continue;
                        boolean provider = UI.matcher(name).matches() || PROVIDER.stream().anyMatch(name::startsWith);
                        if (!provider && !generated(name)) continue;
                        if ((provider ? selected : helpers).putIfAbsent(name, cls) != null) {
                            throw new IllegalArgumentException("Duplicate class " + name);
                        }
                    }
                }
            }
        }
        if (selected.isEmpty()) throw new IllegalArgumentException("No provider classes");
        var pending = new ArrayDeque<>(selected.values());
        var relocated = new HashMap<String, String>();
        while (!pending.isEmpty()) {
            for (var method : pending.remove().getMethods()) {
                var body = method.getImplementation();
                if (body == null) continue;
                for (var instruction : body.getInstructions()) {
                    if (!(instruction instanceof ReferenceInstruction ref) ||
                        !(ref.getReference() instanceof MethodReference call)) continue;
                    String owner = call.getDefiningClass();
                    if (!generated(owner) || selected.containsKey(owner)) continue;
                    ClassDef helper = helpers.get(owner);
                    if (helper == null) throw new IllegalArgumentException("Missing DEX companion " + owner);
                    relocated.put(owner, "Lapp/exteraless/plugins/runtime/generated/" + owner.substring(1));
                    selected.put(owner, helper);
                    pending.add(helper);
                }
            }
        }
        var rewriter = new DexRewriter(new RewriterModule() {
            @Override public TypeRewriter getTypeRewriter(Rewriters rewriters) {
                return new TypeRewriter() {
                    @Override protected String rewriteUnwrappedType(String type) {
                        return relocated.getOrDefault(type, type);
                    }
                };
            }
        });
        for (ClassDef cls : selected.values()) pool.internClass(rewriter.getClassDefRewriter().rewrite(cls));
        File output = new File(args[1]);
        if (!output.createNewFile()) throw new IllegalArgumentException("Refusing to overwrite provider DEX");
        FileDataStore store = new FileDataStore(output);
        try {
            pool.writeTo(store);
        } finally {
            store.close();
        }
    }
}
