package ua.lezneve.pluginguard;
import android.os.ParcelFileDescriptor;
interface IAnalyzer {
    oneway void analyze(in ParcelFileDescriptor module, in ParcelFileDescriptor input, in ParcelFileDescriptor output, int engine);
}
