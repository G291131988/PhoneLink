package com.workbuddy.droidserver;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.graphics.SurfaceTexture;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

/**
 * Foreground service that keeps PhoneLink alive while the Activity is in the
 * background (Home / app switch / screen off), on EMUI as well as stock Android.
 *
 * - Persistent notification with a PL icon (required for camera/mic FGS on
 *   Android 12+ and prevents EMUI background kill).
 * - PARTIAL_WAKE_LOCK + WIFI_MODE_FULL_HIGH_PERF so CPU / Wi-Fi do not sleep
 *   mid-stream.
 * - Owns a SurfaceTexture that the camera is rebound to when the Activity's
 *   TextureView goes away, so EMUI keeps delivering NV21 preview callbacks.
 */
public class PhoneLinkService extends Service {

    public static final String ACTION_START = "com.workbuddy.droidserver.START";
    public static final String ACTION_STOP = "com.workbuddy.droidserver.STOP";
    private static final String CHANNEL_ID = "phonelink_live";
    private static final int NOTIF_ID = 4747;

    private static volatile boolean running;
    private static volatile SurfaceTexture keepAliveSurface;
    private PowerManager.WakeLock wakeLock;
    private WifiManager.WifiLock wifiLock;

    public static boolean isRunning() {
        return running;
    }

    /** Detached SurfaceTexture used while the UI TextureView is gone. */
    public static SurfaceTexture surface() {
        SurfaceTexture st = keepAliveSurface;
        if (st == null) {
            synchronized (PhoneLinkService.class) {
                st = keepAliveSurface;
                if (st == null) {
                    st = new SurfaceTexture(0);
                    st.setDefaultBufferSize(640, 480);
                    keepAliveSurface = st;
                }
            }
        }
        return st;
    }

    public static void start(Context ctx) {
        Intent i = new Intent(ctx, PhoneLinkService.class);
        i.setAction(ACTION_START);
        if (Build.VERSION.SDK_INT >= 26) {
            ctx.startForegroundService(i);
        } else {
            ctx.startService(i);
        }
    }

    public static void stop(Context ctx) {
        Intent i = new Intent(ctx, PhoneLinkService.class);
        i.setAction(ACTION_STOP);
        ctx.startService(i);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        android.content.SharedPreferences p =
                getSharedPreferences("phonelink", MODE_PRIVATE);
        if (p.getBoolean("exited", false)) {
            // Explicitly quit by the user: never auto-restart in background.
            releaseLocks();
            running = false;
            stopForeground(true);
            stopSelf();
            // If Android respawns the service process after our kill, exit
            // immediately so no cached empty process lingers behind.
            android.os.Process.killProcess(android.os.Process.myPid());
            return START_NOT_STICKY;
        }
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            releaseLocks();
            running = false;
            stopForeground(true);
            stopSelf();
            return START_NOT_STICKY;
        }
        running = true;
        Notification n = buildNotification();
        startForeground(NOTIF_ID, n);
        acquireLocks();
        return START_STICKY;
    }

    private Notification buildNotification() {
        NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (Build.VERSION.SDK_INT >= 26 && nm != null) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL_ID, "PhoneLink", NotificationManager.IMPORTANCE_LOW);
            ch.setDescription("PhoneLink background camera service");
            ch.setShowBadge(false);
            nm.createNotificationChannel(ch);
        }
        Intent open = new Intent(this, MainActivity.class);
        open.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT);
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= 23) piFlags |= PendingIntent.FLAG_IMMUTABLE;
        PendingIntent pi = PendingIntent.getActivity(this, 0, open, piFlags);
        String title = "PhoneLink v" + MainActivity.APP_VERSION;
        String text = MainActivity.L("Running in background", "后台运行中");
        Notification.Builder b;
        if (Build.VERSION.SDK_INT >= 26) {
            b = new Notification.Builder(this, CHANNEL_ID);
        } else {
            b = new Notification.Builder(this);
        }
        b.setContentTitle(title)
         .setContentText(text)
         .setSmallIcon(R.drawable.ic_stat_pl)
         .setContentIntent(pi)
         .setOngoing(true)
         .setCategory(Notification.CATEGORY_SERVICE);
        if (Build.VERSION.SDK_INT >= 21) {
            b.setVisibility(Notification.VISIBILITY_PUBLIC);
        }
        return b.build();
    }

    private void acquireLocks() {
        PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
        if (pm != null && wakeLock == null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PhoneLink::stream");
            wakeLock.setReferenceCounted(false);
            wakeLock.acquire();
        }
        WifiManager wm = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wm != null && wifiLock == null) {
            int flags = Build.VERSION.SDK_INT >= 27
                    ? WifiManager.WIFI_MODE_FULL_HIGH_PERF
                    : WifiManager.WIFI_MODE_FULL;
            wifiLock = wm.createWifiLock(flags, "PhoneLink::stream");
            wifiLock.setReferenceCounted(false);
            wifiLock.acquire();
        }
    }

    private void releaseLocks() {
        if (wakeLock != null && wakeLock.isHeld()) wakeLock.release();
        wakeLock = null;
        if (wifiLock != null && wifiLock.isHeld()) wifiLock.release();
        wifiLock = null;
    }

    @Override
    public void onDestroy() {
        releaseLocks();
        running = false;
        SurfaceTexture st = keepAliveSurface;
        if (st != null) {
            try { st.release(); } catch (Exception ignored) { }
            keepAliveSurface = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
