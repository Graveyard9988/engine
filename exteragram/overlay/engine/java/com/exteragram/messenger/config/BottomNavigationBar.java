package com.exteragram.messenger.config;

import com.exteragram.messenger.ExteraConfig;

public final class BottomNavigationBar {
    private static final int SHOW = 0;
    private static final int HIDE = 1;
    private static final int FLOATING = 2;

    public static int getMode() {
        return Math.max(SHOW, Math.min(FLOATING, ExteraConfig.getPreferences().getInt("bottomNavigationBar", SHOW)));
    }

    public static void setMode(int value) {
        ExteraConfig.getPreferences().edit().putInt("bottomNavigationBar", value).apply();
    }

    public static boolean visible() {
        return getMode() != HIDE;
    }
}
