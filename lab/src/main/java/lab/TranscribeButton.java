package org.telegram.ui.Components; import org.telegram.messenger.MessageObject; public class TranscribeButton {
    private static void transcribeLocally(MessageObject message, org.telegram.tgnet.RequestDelegate callback) {
        callback.run(null, null);
    }

}
