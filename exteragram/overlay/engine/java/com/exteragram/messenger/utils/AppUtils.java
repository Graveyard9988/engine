package com.exteragram.messenger.utils;

public class AppUtils {
    private static volatile Object gson;

    public static ClassLoader pluginParent(ClassLoader parent) {
        return pluginParent(parent, null);
    }

    public static ClassLoader pluginParent(ClassLoader parent, Object dex) {
        ClassLoader provider = AppUtils.class.getClassLoader();
        if (parent == null || provider == null || provider.getParent() != parent) return parent;
        return PluginDrawables.parent(provider, dex);
    }

    public static void log(String message, Throwable error) {
        if (error == null) {
            org.telegram.messenger.FileLog.d(message);
        } else {
            org.telegram.messenger.FileLog.e(message, error);
        }
    }

    public static Object getGson() {
        Object value = gson;
        if (value == null) {
            try {
                value = Class.forName("com.google.gson.Gson").getDeclaredConstructor().newInstance();
            } catch (Exception e) {
                throw new IllegalStateException(e);
            }
            gson = value;
        }
        return value;
    }
}
