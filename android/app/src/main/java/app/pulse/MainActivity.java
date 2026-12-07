package app.pulse;

import android.Manifest;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;

/** Hosts the Rust app (libpulse_app.so, see the manifest's lib_name). */
public class MainActivity extends NativeActivity {
    static final int PICK_BACKUP = 41;

    // the screen going off / on: only with the screen off does Android's player take the song
    // (leaving Pulse with the screen on, e.g. for the keyboard's voice typing, keeps Pulse's own)
    private final android.content.BroadcastReceiver screen = new android.content.BroadcastReceiver() {
        @Override public void onReceive(android.content.Context c, Intent i) {
            String cmd = Intent.ACTION_SCREEN_OFF.equals(i.getAction()) ? "screen-off" : "screen-on";
            try { MediaBridge.nativeCommand(cmd); } catch (Throwable ignored) {}
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        android.content.IntentFilter f = new android.content.IntentFilter(Intent.ACTION_SCREEN_OFF);
        f.addAction(Intent.ACTION_SCREEN_ON);
        // Android 13+ wants to know; system broadcasts still arrive with NOT_EXPORTED
        if (Build.VERSION.SDK_INT >= 33) registerReceiver(screen, f, android.content.Context.RECEIVER_NOT_EXPORTED);
        else registerReceiver(screen, f);
        // the music on the phone, and the playback notification (Android 13+ asks for both)
        if (Build.VERSION.SDK_INT >= 33) {
            String[] want = { Manifest.permission.READ_MEDIA_AUDIO, Manifest.permission.POST_NOTIFICATIONS };
            for (String p : want) {
                if (checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) { requestPermissions(want, 1); break; }
            }
        } else if (checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.READ_EXTERNAL_STORAGE }, 1);
        }
    }

    // back (button or gesture): Pulse closes what's open, one step at a time, and only goes to the
    // background (still playing) when nothing is left; it used to close the whole app
    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        try { MediaBridge.nativeCommand("back"); } catch (Throwable t) { moveTaskToBack(true); }
    }

    // the Rust side drops the text field's focus, so the keyboard doesn't come back on return
    @Override
    protected void onPause() {
        super.onPause();
        try { MediaBridge.nativeCommand("hidden"); } catch (Throwable ignored) {}
    }

    // the app left the screen / came back: in the background it draws nothing and slows down
    @Override
    protected void onStop() {
        super.onStop();
        try { MediaBridge.nativeCommand("background"); } catch (Throwable ignored) {}
    }

    @Override
    protected void onStart() {
        super.onStart();
        try { MediaBridge.nativeCommand("foreground"); } catch (Throwable ignored) {}
    }

    @Override
    protected void onDestroy() {
        try { unregisterReceiver(screen); } catch (Throwable ignored) {}
        super.onDestroy();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == PICK_BACKUP && resultCode == RESULT_OK && data != null && data.getData() != null) {
            MediaBridge.backupPicked(this, data.getData());
        }
    }
}
