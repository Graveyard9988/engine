package com.exteragram.messenger.config;

import desu.inugram.InuConfig;

public final class BottomNavigationBar {
    private static final int SHOW = 0;
    private static final int HIDE = 1;
    private static final int FLOATING = 2;

    public static int getMode() {
        if (InuConfig.BOTTOM_TABS_HIDE.getValue()) return HIDE;
        return InuConfig.BOTTOM_TABS_V2.getValue() ? FLOATING : SHOW;
    }

    public static void setMode(int value) {
        if (value < SHOW || value > FLOATING) return;
        if (value != HIDE) InuConfig.BOTTOM_TABS_V2.setValue(value == FLOATING);
        InuConfig.BOTTOM_TABS_HIDE.setValue(value == HIDE);
    }

    public static boolean visible() {
        return getMode() != HIDE;
    }
}
