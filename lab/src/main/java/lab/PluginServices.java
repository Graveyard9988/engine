package app.exteraless.plugins;
import android.os.*;
import com.chaquo.python.PyObject;
public class PluginServices {
 public static void runOnUiThread(PyObject task, int delay) {
  new Handler(Looper.getMainLooper()).postDelayed(()->task.call(),delay);
 }
}
