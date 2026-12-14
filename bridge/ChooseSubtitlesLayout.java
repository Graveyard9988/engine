package com.exteragram.messenger.components;

import android.content.Context;
import android.view.View;
import org.telegram.messenger.LocaleController;
import org.telegram.messenger.R;
import org.telegram.ui.ActionBar.ActionBarMenuItem;
import org.telegram.ui.ActionBar.ActionBarMenuSubItem;
import org.telegram.ui.ActionBar.ActionBarPopupWindow.ActionBarPopupWindowLayout;
import org.telegram.ui.Components.PopupSwipeBackLayout;

public final class ChooseSubtitlesLayout implements View.OnClickListener {
    public final ActionBarPopupWindowLayout layout;
    private final ActionBarMenuSubItem disable, back;
    private final PopupSwipeBackLayout swipe;
    private final Runnable pick, clear;

    public ChooseSubtitlesLayout(Context context, PopupSwipeBackLayout swipe, Runnable pick, Runnable clear) {
        layout = new ActionBarPopupWindowLayout(context, 0, null);
        layout.setFitItems(true);
        this.swipe = swipe;
        this.pick = pick;
        this.clear = clear;
        back = item(R.drawable.msg_arrow_back, R.string.Back);
        disable = item(R.drawable.msg_close, R.string.VideoPlayerLiveCaptionsOff);
        disable.setVisibility(View.GONE);
        item(R.drawable.msg_add, R.string.AttachDocument);
    }

    private ActionBarMenuSubItem item(int icon, int label) {
        ActionBarMenuSubItem row = ActionBarMenuItem.addItem(layout, icon, LocaleController.getString(label), false, null);
        row.setColors(0xfffafafa, 0xfffafafa);
        row.setSelectorColor(0x0fffffff);
        row.setOnClickListener(this);
        return row;
    }

    @Override
    public void onClick(View view) {
        if (view == back) swipe.closeForeground();
        else if (view == disable) clear.run();
        else pick.run();
    }

    public void update(boolean active) {
        disable.setVisibility(active ? View.VISIBLE : View.GONE);
    }
}
