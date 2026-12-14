import com.android.tools.smali.dexlib2.AccessFlags;
import com.android.tools.smali.dexlib2.Opcodes;
import com.android.tools.smali.dexlib2.dexbacked.DexBackedDexFile;
import com.android.tools.smali.dexlib2.iface.ClassDef;
import com.android.tools.smali.dexlib2.iface.reference.FieldReference;
import com.android.tools.smali.dexlib2.iface.reference.MethodReference;
import java.io.BufferedInputStream;
import java.io.IOException;
import java.lang.invoke.MethodType;
import java.lang.reflect.Modifier;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.zip.ZipFile;

public final class CheckEngineLinks {
    private record Link(String owner, String signature) {}

    private final Map<String, ClassDef> host = new HashMap<>();
    private final Map<String, Map<String, Integer>> members = new HashMap<>();
    private final Set<Link> references = new HashSet<>();
    private final Set<String> provider = new HashSet<>();

    private static String signature(MethodReference method) {
        return method.getName() + "(" + String.join("", method.getParameterTypes()) + ")" + method.getReturnType();
    }

    private static String signature(FieldReference field) {
        return field.getName() + ":" + field.getType();
    }

    private void read(String path, boolean engine) throws IOException {
        try (var zip = new ZipFile(path)) {
            for (var file : Collections.list(zip.entries())) {
                if (!file.getName().matches((engine ? "dex/" : "") + "classes(?:[2-9]|[1-9][0-9]+)?\\.dex")) continue;
                if (file.getSize() <= 0 || file.getSize() > 64 * 1024 * 1024) throw new IOException("Invalid DEX size");
                try (var stream = new BufferedInputStream(zip.getInputStream(file))) {
                    var dex = DexBackedDexFile.fromInputStream(Opcodes.forApi(26), stream);
                    for (var type : dex.getClasses()) {
                        if (engine) provider.add(type.getType());
                        else host.put(type.getType(), type);
                    }
                    if (!engine) continue;
                    for (var method : dex.getMethodSection()) {
                        references.add(new Link(method.getDefiningClass(), signature(method)));
                    }
                    for (var field : dex.getFieldSection()) {
                        references.add(new Link(field.getDefiningClass(), signature(field)));
                    }
                }
            }
        }
    }

    private Map<String, Integer> declared(String type) {
        var result = new HashMap<String, Integer>();
        var cls = host.get(type);
        for (var field : cls.getFields()) result.put(signature(field), field.getAccessFlags());
        for (var method : cls.getMethods()) result.put(signature(method), method.getAccessFlags());
        return result;
    }

    private static boolean inheritedFromPlatform(String type, String signature) throws ReflectiveOperationException {
        if (!(type.startsWith("Landroid/") || type.startsWith("Ljava/") || type.startsWith("Ljavax/"))) return false;
        String name = type.substring(1, type.length() - 1).replace('/', '.');
        var cls = Class.forName(name, false, CheckEngineLinks.class.getClassLoader());
        for (var method : cls.getMethods()) {
            var descriptor = MethodType.methodType(method.getReturnType(), method.getParameterTypes()).descriptorString();
            if ((method.getName() + descriptor).equals(signature)) return true;
        }
        for (var field : cls.getFields()) {
            if ((field.getName() + ":" + field.getType().descriptorString()).equals(signature)) return true;
        }
        return false;
    }

    private boolean accessible(String type, String signature, Set<String> seen) throws ReflectiveOperationException {
        if (type == null || !seen.add(type)) return false;
        var cls = host.get(type);
        if (cls == null) return inheritedFromPlatform(type, signature);
        if (type.startsWith("Landroid/") && AccessFlags.SYNTHETIC.isSet(cls.getAccessFlags())
                && Modifier.isInterface(cls.getAccessFlags())
                && members.computeIfAbsent(type, this::declared).keySet().equals(Set.of("<clinit>()V"))) {
            return inheritedFromPlatform(type, signature);
        }
        Integer flags = members.computeIfAbsent(type, this::declared).get(signature);
        if (flags != null) return Modifier.isPublic(flags) || Modifier.isProtected(flags);
        if (signature.startsWith("<")) return false;
        if (accessible(cls.getSuperclass(), signature, seen)) return true;
        for (String parent : cls.getInterfaces()) {
            if (accessible(parent, signature, seen)) return true;
        }
        return false;
    }

    private void verify() throws ReflectiveOperationException {
        var errors = new TreeSet<String>();
        int checked = 0;
        for (var link : references) {
            if (provider.contains(link.owner)) continue;
            var cls = host.get(link.owner);
            if (cls == null) continue;
            checked++;
            if (!Modifier.isPublic(cls.getAccessFlags()) || !accessible(link.owner, link.signature, new HashSet<>())) {
                errors.add(link.owner + "#" + link.signature);
            }
        }
        if (checked == 0) throw new IllegalArgumentException("No references from provider to host");
        if (!errors.isEmpty()) {
            throw new IllegalArgumentException("Missing or inaccessible host members: " + errors.stream().limit(10).toList());
        }
        System.out.println("Verified " + checked + " references from provider to host methods and fields");
    }

    public static void main(String[] args) throws Exception {
        var checker = new CheckEngineLinks();
        checker.read(args[0], false);
        checker.read(args[1], true);
        checker.verify();
    }
}
