package com.exteragram.messenger.utils;

import com.android.dx.DexMaker;
import com.android.dx.TypeId;
import dalvik.system.InMemoryDexClassLoader;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.ByteBuffer;
import java.util.HashMap;
import java.util.Map;

public final class PluginDrawables extends ClassLoader {
    private static final String DRAWABLE = "org.telegram.messenger.R$drawable";
    private static final String PREFIX = "drawer_proxy_";
    private static volatile ClassLoader shared;
    private final Class<?> drawable;

    private PluginDrawables(ClassLoader provider, Class<?> drawable) {
        super(provider);
        this.drawable = drawable;
    }

    @Override
    protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
        return DRAWABLE.equals(name) ? drawable : super.loadClass(name, resolve);
    }

    public static ClassLoader parent(ClassLoader provider, Object dex) {
        if (!needsAliases(dex)) return provider;
        ClassLoader cached = shared;
        if (cached != null) return cached;
        synchronized (PluginDrawables.class) {
            if (shared == null) {
                try {
                    shared = create(provider);
                } catch (ReflectiveOperationException | RuntimeException | LinkageError error) {
                    android.util.Log.w("Extera", "Cannot resolve plugin drawable aliases", error);
                    return provider;
                }
            }
            return shared;
        }
    }

    private static boolean needsAliases(Object dex) {
        if (dex instanceof ByteBuffer[]) {
            for (ByteBuffer buffer : (ByteBuffer[]) dex) {
                if (needsAliases(buffer)) return true;
            }
        }
        if (!(dex instanceof ByteBuffer)) return false;
        ByteBuffer buffer = (ByteBuffer) dex;
        int end = buffer.limit() - PREFIX.length();
        for (int i = buffer.position(); i <= end; i++) {
            if (buffer.get(i) != 'd') continue;
            int j = 1;
            while (j < PREFIX.length() && buffer.get(i + j) == PREFIX.charAt(j)) j++;
            if (j == PREFIX.length()) return true;
        }
        return false;
    }

    private static ClassLoader create(ClassLoader provider) throws ReflectiveOperationException {
        Class<?> host = provider.loadClass(DRAWABLE);
        Map<String, Integer> ids = new HashMap<>();
        for (Field field : host.getFields()) {
            if (field.getType() == int.class && Modifier.isStatic(field.getModifiers())) {
                ids.put(field.getName(), field.getInt(null));
            }
        }
        int originalSize = ids.size();
        for (String state : new String[]{"off", "on"}) {
            Integer icon = ids.get("proxy_" + state + "_solar");
            if (icon != null) ids.putIfAbsent(PREFIX + state, icon);
        }
        if (ids.size() == originalSize) return provider;

        DexMaker maker = new DexMaker();
        TypeId<?> type = TypeId.get("Lorg/telegram/messenger/R$drawable;");
        maker.declare(type, "R.java", Modifier.PUBLIC | Modifier.FINAL, TypeId.OBJECT);
        for (Map.Entry<String, Integer> entry : ids.entrySet()) {
            maker.declare(type.getField(TypeId.INT, entry.getKey()),
                    Modifier.PUBLIC | Modifier.STATIC | Modifier.FINAL, entry.getValue());
        }
        // The boot parent prevents delegation back to the host's unmodified R class.
        ClassLoader isolated = new InMemoryDexClassLoader(
                ByteBuffer.wrap(maker.generate()), Object.class.getClassLoader());
        return new PluginDrawables(provider, isolated.loadClass(DRAWABLE));
    }
}
