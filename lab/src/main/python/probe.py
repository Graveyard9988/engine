import time,json,os
from org.telegram.messenger import ApplicationLoader
from android.content import Context
from extera_utils import plugin_loader as L

def run(root,update):
    ctx=ApplicationLoader.applicationContext
    manager=ctx.getSystemService(Context.NOTIFICATION_SERVICE)
    pid='observed_activity'
    path=os.path.join(root,pid+'.plugin')
    stream=ctx.getAssets().open('observed_activity.plugin')
    with open(path,'wb') as f:
        while True:
            b=stream.read()
            if b<0: break
            f.write(bytes([b]))
    stream.close()
    assert L.read_metadata(path)['category']=='tools'
    result=json.loads(L.load_plugin(path,pid))
    assert result['ok'],result
    p=L.plugins[pid].instance
    data={'user_ids':'42','notify_0_42':True}
    p.get_setting=data.get
    p.set_setting=lambda k,v,**kw:data.update({k:v})
    assert len(json.loads(L.get_settings_json(pid)))==16
    assert manager.areNotificationsEnabled()
    for i in range(2):
        L.call_update_hook(pid,0,'TL_updateUserStatus',update)
        time.sleep(.8)
        assert p._last_error=='—',p._last_error
        assert len(p._read(0)['42'])==1
        active=manager.getActiveNotifications()
        assert len(active)==1,len(active)
        n=active[0].getNotification()
        assert n.getChannelId()==pid
        assert '42' in str(n.extras.getString('android.title'))
        assert 'онлайн' in str(n.extras.getCharSequence('android.text'))
    manager.cancelAll()
    L.unload_plugin(pid)
    assert pid not in L.plugins
