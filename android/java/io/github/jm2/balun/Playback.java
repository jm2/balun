package io.github.jm2.balun;

import android.app.Activity;
import android.app.Application;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.wifi.WifiManager;
import android.os.Bundle;
import android.os.IBinder;
import android.os.PowerManager;
import android.view.WindowManager;
import java.lang.ref.WeakReference;

/**
 * What playback needs from Android, driven by src/android.rs.
 *
 * <p>While a channel plays, this keeps the screen on and runs as a media service. Without one,
 * Android cuts Balun's network seconds after the user goes Home or locks the phone.
 */
public final class Playback extends Service {
    private static final String CHANNEL = "playback";
    private static final String STOP = "io.github.jm2.balun.STOP";
    private static final String STOP_LABEL = "io.github.jm2.balun.STOP_LABEL";

    /** All used on Android's main thread only. */
    private static boolean playing;
    private static boolean watchingActivities;
    /** The activity GTK shows now; Android may have replaced the one that started playback. */
    private static WeakReference<Activity> shown = new WeakReference<>(null);
    private static Playback service;

    private MediaSession session;
    private AudioFocusRequest focus;
    private PowerManager.WakeLock wakeLock;
    private WifiManager.WifiLock wifiLock;

    /** Unplugged headphones would move the sound to the speaker. */
    private final BroadcastReceiver noisy =
            new BroadcastReceiver() {
                @Override
                public void onReceive(Context context, Intent intent) {
                    stopPlayback();
                }
            };

    static {
        // GTK loaded the library already; this lets Java find stopPlayback() in it.
        System.loadLibrary("balun");
    }

    /** Stop playback on the GTK thread, which then calls setPlaying() with nulls. */
    private static native void stopPlayback();

    /** Called on the GTK thread when playback starts, with labels, and when it ends. */
    public static void setPlaying(Activity activity, String description, String stopLabel) {
        activity.runOnUiThread(
                () -> {
                    playing = description != null;
                    watchActivities(activity);
                    Activity current = shown.get();
                    keepScreenOn(current != null ? current : activity);
                    if (!playing) {
                        // A service that hasn't started yet sees `playing` when it does.
                        if (service != null) service.stopSelf();
                        return;
                    }
                    try {
                        activity.startForegroundService(
                                new Intent(activity, Playback.class)
                                        .putExtra(Intent.EXTRA_TEXT, description)
                                        .putExtra(STOP_LABEL, stopLabel));
                    } catch (IllegalStateException alreadyInBackground) {
                        // Too late to run in the background, so don't play there.
                        stopPlayback();
                    }
                });
    }

    private static void keepScreenOn(Activity activity) {
        if (playing) {
            activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    /**
     * Android recreates the activity for some settings changes, and GTK moves to the new one.
     * Both this and setPlaying() run on the UI thread, so whichever runs last decides.
     */
    private static void watchActivities(Activity activity) {
        if (watchingActivities) return;
        watchingActivities = true;
        shown = new WeakReference<>(activity);
        Application application = activity.getApplication();
        application.registerActivityLifecycleCallbacks(
                new Application.ActivityLifecycleCallbacks() {
                    @Override
                    public void onActivityCreated(Activity activity, Bundle state) {
                        shown = new WeakReference<>(activity);
                        keepScreenOn(activity);
                    }

                    @Override
                    public void onActivityStarted(Activity activity) {}

                    @Override
                    public void onActivityResumed(Activity activity) {}

                    @Override
                    public void onActivityPaused(Activity activity) {}

                    @Override
                    public void onActivityStopped(Activity activity) {}

                    @Override
                    public void onActivitySaveInstanceState(Activity activity, Bundle state) {}

                    @Override
                    public void onActivityDestroyed(Activity activity) {}
                });
    }

    @Override
    public void onCreate() {
        service = this;
        session = new MediaSession(this, "Balun");
        session.setCallback(
                new MediaSession.Callback() {
                    @Override
                    public void onPause() {
                        stopPlayback();
                    }

                    @Override
                    public void onStop() {
                        stopPlayback();
                    }
                });
        session.setPlaybackState(
                new PlaybackState.Builder()
                        .setActions(PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_STOP)
                        .setState(PlaybackState.STATE_PLAYING, 0, 1)
                        .build());
        session.setActive(true);
        registerReceiver(
                noisy,
                new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
                Context.RECEIVER_NOT_EXPORTED);

        wakeLock =
                getSystemService(PowerManager.class)
                        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "balun:playback");
        wakeLock.acquire();
        wifiLock =
                ((WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE))
                        .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "balun:playback");
        wifiLock.acquire();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (STOP.equals(intent.getAction())) {
            stopPlayback();
            // Nothing will call setPlaying() if playback had already ended.
            if (!playing) stopSelf();
            return START_NOT_STICKY;
        }
        String description = intent.getStringExtra(Intent.EXTRA_TEXT);
        session.setMetadata(
                new MediaMetadata.Builder()
                        .putString(MediaMetadata.METADATA_KEY_TITLE, description)
                        .build());
        getSystemService(NotificationManager.class)
                .createNotificationChannel(
                        new NotificationChannel(
                                CHANNEL, "Balun", NotificationManager.IMPORTANCE_LOW));
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        // Android 13 and later draw the session's controls; 12 shows this action.
        PendingIntent stop =
                PendingIntent.getService(
                        this,
                        0,
                        new Intent(this, Playback.class).setAction(STOP),
                        PendingIntent.FLAG_IMMUTABLE);
        startForeground(
                1,
                new Notification.Builder(this, CHANNEL)
                        .setSmallIcon(R.drawable.ic_notification)
                        .setContentTitle(description)
                        .setContentIntent(
                                PendingIntent.getActivity(
                                        this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                        .addAction(
                                new Notification.Action.Builder(
                                                Icon.createWithResource(
                                                        this, android.R.drawable.ic_media_pause),
                                                intent.getStringExtra(STOP_LABEL),
                                                stop)
                                        .build())
                        .setStyle(
                                new Notification.MediaStyle()
                                        .setMediaSession(session.getSessionToken())
                                        .setShowActionsInCompactView(0))
                        .build());
        // Android grants focus to a foreground service, so ask only now. Live TV
        // can't pause, so a call or another player that takes the sound stops it,
        // and so does a refusal, as during a call.
        if (focus == null) {
            AudioFocusRequest request =
                    new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                            .setAudioAttributes(
                                    new AudioAttributes.Builder()
                                            .setUsage(AudioAttributes.USAGE_MEDIA)
                                            .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                                            .build())
                            .setOnAudioFocusChangeListener(
                                    change -> {
                                        if (change == AudioManager.AUDIOFOCUS_LOSS
                                                || change
                                                        == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                                            stopPlayback();
                                        }
                                    })
                            .build();
            if (getSystemService(AudioManager.class).requestAudioFocus(request)
                    == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                focus = request;
            } else {
                stopPlayback();
            }
        }
        if (!playing) stopSelf();
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        service = null;
        unregisterReceiver(noisy);
        wifiLock.release();
        wakeLock.release();
        if (focus != null) getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
        session.release();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
