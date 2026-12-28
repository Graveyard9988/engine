import json,os
from org.telegram.messenger import ApplicationLoader
from android.util import Log
from extera_utils import plugin_loader as L
from java.io import FileOutputStream

def run(root,update):
    assets=ApplicationLoader.applicationContext.getAssets()
    names=[str(n) for n in assets.list("") if str(n).endswith(".plugin")]
    assert len(names)==8,names
    passed=0
    for name in names:
        try:
            path=os.path.join(root,name)
            src=assets.open(name)
            dst=FileOutputStream(path)
            dst.write(src.readAllBytes())
            dst.close()
            src.close()
            pid=L.read_metadata(path)['id']
            result=json.loads(L.load_plugin(path,pid))
            if not result['ok']:
                Log.e('ActivityProbe',name+' '+str(result.get('error'))[-600:])
                continue
            try:
                if name=="classic_navigation.plugin":
                    import time
                    time.sleep(.5)
                    mod=L.plugins[pid].module
                    mod.write_state(True,1,True)
                    assert mod.read_current()==dict(drawer=True,bar_mode=1,hide_search=True)
                    mod.write_state(False,2,False)
                    assert mod.read_current()==dict(drawer=False,bar_mode=2,hide_search=False)
                    mod.write_state(False,0,False)
                    assert mod.read_current()==dict(drawer=False,bar_mode=0,hide_search=False)
                    Log.i('ActivityProbe','Navigation state round trip')
                if name=="nano_premium.plugin":
                    module=L.plugins[pid].module
                    module.find_method('org.telegram.ui.Components.TranscribeButton','transcribeLocally',['org.telegram.messenger.MessageObject','org.telegram.tgnet.RequestDelegate'])
                    module.find_method('com.exteragram.messenger.speech.VoiceRecognitionController','isCustomRecognitionEnabled',[])
                    Log.i('ActivityProbe','Speech hook signatures resolved')
                    for audio,hz in [('test.ogg',48000),('test.m4a',44100)]:
                        target=os.path.join(root,audio)
                        src=assets.open(audio)
                        dst=FileOutputStream(target)
                        dst.write(src.readAllBytes())
                        dst.close()
                        src.close()
                        pcm,rate=module.decode_to_pcm16k(target)
                        assert rate==hz and abs(len(pcm)-2*hz)<hz//4 and any(pcm),(len(pcm),rate)
                        Log.i('ActivityProbe',audio+' PCM '+str(rate)+' '+str(len(pcm)))
                    assert module.Nano.futures() is not None
                    Log.i('ActivityProbe','ML Kit client initialized')
                items=json.loads(L.get_settings_json(pid))
                assert isinstance(items,list) and items and 'create_settings() failed' not in str(items),str(items)[:120]
                Log.i('ActivityProbe',name+' settings='+str(len(items)))
            finally:
                L.unload_plugin(pid)
            assert pid not in L.plugins
            passed+=1
        except Exception as exc:
            Log.e('ActivityProbe',name+' '+str(exc)[:300])
    assert passed==8,passed
