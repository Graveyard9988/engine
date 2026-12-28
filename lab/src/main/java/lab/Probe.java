package lab;
import android.app.*;
import android.os.Bundle;
import android.util.Log;
import com.chaquo.python.*;
import com.chaquo.python.android.AndroidPlatform;
public class Probe extends Activity {
 public static class TL_userStatusOnline {}
 public static class Update {
    public long user_id=42;
    public TL_userStatusOnline status=new TL_userStatusOnline();
 }
 public void onCreate(Bundle b){
    super.onCreate(b);
    org.telegram.messenger.ApplicationLoader.applicationContext=getApplicationContext();
    new Thread(()->{
      try {
        Python.start(new AndroidPlatform(this));
        Python.getInstance().getModule("probe").callAttr("run",getFilesDir().getAbsolutePath(),new Update());
        Log.i("ActivityProbe","PASS");
      } catch(Throwable t){Log.e("ActivityProbe","FAIL",t);}
    }).start();
 }
}
