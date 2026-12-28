package com.exteragram.messenger;

import android.content.Context;
import desu.inugram.InuConfig;
import desu.inugram.helpers.dialogs.DrawerHelper;
import org.telegram.ui.LaunchActivity;
import android.content.SharedPreferences;

import org.telegram.messenger.AndroidUtilities;
import org.telegram.messenger.ApplicationLoader;

import app.exteraless.plugins.PluginsController;

public class ExteraConfig {
    public static boolean getPluginsSafeMode() {
        return PluginsController.getInstance().isSafeMode();
    }

    public static boolean getPluginsDevMode() {
        return PluginsController.getInstance().isDeveloperMode();
    }

    public static float getAvatarCorners() {
        return AndroidUtilities.dp(100f) / 2f;
    }

    public static void setAvatarCorners(float value) {
    }

    public static int getAvatarCorners(float size) {
        return getAvatarCorners(size, false);
    }

    public static int getAvatarCorners(float size, boolean inPixels) {
        float value = inPixels ? size : AndroidUtilities.dp(size);
        return Math.round(value / 2f);
    }

    public static int getAvatarCorners(float size, boolean inPixels, boolean forum) {
        return getAvatarCorners(size, inPixels);
    }

    public static int getAvatarCorners(float size, boolean inPixels, boolean forum, boolean hasStories) {
        return getAvatarCorners(size, inPixels);
    }

    public static SharedPreferences getPreferences() {
        return ApplicationLoader.applicationContext.getSharedPreferences("exteraconfig", Context.MODE_PRIVATE);
    }

    // entiny: the app has nothing behind the settings below, they only keep what a plugin writes
    public static void ensureSettingsVisibility() {
    }

    public static IconPackType getIconPack() {
        return IconPackType.DEFAULT;
    }

    public static DividerStyle getDividerStyle() {
        int id = getPreferences().getInt("dividerStyle", DividerStyle.LINE.getPrefId());
        for (DividerStyle style : DividerStyle.values()) {
            if (style.getPrefId() == id) return style;
        }
        return DividerStyle.LINE;
    }

    public static void setDividerStyle(DividerStyle value) {
        getPreferences().edit().putInt("dividerStyle", value.getPrefId()).apply();
    }

    public static boolean getSectionsSeparatedHeaders() {
        return getDividerStyle() == DividerStyle.SEGMENTS || getPreferences().getBoolean("sectionsSeparatedHeaders", true);
    }

    public static void setSectionsSeparatedHeaders(boolean value) {
        getPreferences().edit().putBoolean("sectionsSeparatedHeaders", value).apply();
    }

    public static float getSectionRadius() {
        return getPreferences().getFloat("sectionRadius", 20f);
    }

    public static void setSectionRadius(float value) {
        getPreferences().edit().putFloat("sectionRadius", value).apply();
    }

    public static int getSectionRadiusDp() {
        return Math.round(Math.max(0f, Math.min(28f, getSectionRadius())));
    }

    public static boolean getHideDialogsSearchBar() {
        return InuConfig.BOTTOM_TABS_HIDE_TOP_SEARCH.getValue();
    }

    public static void setHideDialogsSearchBar(boolean value) {
        InuConfig.BOTTOM_TABS_HIDE_TOP_SEARCH.setValue(value);
    }

    public static boolean getNavigationDrawer() {
        return InuConfig.NAVIGATION_DRAWER.getValue();
    }

    public static void setNavigationDrawer(boolean value) {
        if (getNavigationDrawer() == value) return;
        LaunchActivity activity = LaunchActivity.instance;
        if (activity != null && android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            DrawerHelper.INSTANCE.setEnabled(activity.getActionBarLayout(), value);
        } else {
            InuConfig.NAVIGATION_DRAWER.setValue(value);
        }
    }

    public static boolean getNewFabStyle() {
        return getPreferences().getBoolean("newFabStyle", false);
    }

    public static void setNewFabStyle(boolean value) {
        getPreferences().edit().putBoolean("newFabStyle", value).apply();
    }

    public static boolean getSquareFab() {
        return getPreferences().getBoolean("squareFab", true);
    }

    public static void setSquareFab(boolean value) {
        getPreferences().edit().putBoolean("squareFab", value).apply();
    }
}
