package com.workbuddy.droidserver;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.ContentValues;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.res.Configuration;
import android.graphics.ImageFormat;
import android.hardware.Camera;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.provider.MediaStore;
import android.util.Log;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.net.ServerSocket;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.URL;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * PhoneLink phone app - local TCP capture server, Rust engine edition.
 *
 * Division of labor:
 *   Java (this file): activity/UI, camera lifecycle (EMUI requires the main
 *     looper + a real TextureView surface), AudioRecord, socket accept/dial
 *     and CMD-line dispatch. Pushes raw NV21 frames / PCM packets to Rust.
 *   Rust (Engine JNI): stream headers, NV21 rotation + JPEG encode off the UI
 *     thread, frame pump, CTL control-line reader, audio packets. See Engine.java.
 *
 * Wire protocol (PhoneLink LAN / USB):
 *   Video: "CMD /v2/video.4/WxH" -> 9B header [w BE][h BE][0x21][magic LE]
 *          then per frame [4B len LE][JPEG]
 *   Audio: "CMD /v2/audio" -> 6B "-@pcm" + subframes(2)
 *          then raw subframes*640-byte packets (2 x 20 ms, 16 kHz mono s16le)
 *   Stop:  "CMD /v1/stop" -> close session
 *   CTL:   "CTL <name>\n" lines multiplexed on the video socket.
 */
public class MainActivity extends Activity {

    public static final int PORT = 4747;
    public static final int REQ_WIDTH = 640;
    public static final int REQ_HEIGHT = 480;
    public static final int JPEG_QUALITY = 85;
    public static final int SAMPLE_RATE = 16000;
    public static final String APP_VERSION = "1.2.8";

    // ------------------------------------------------------------ i18n / theme
    /** UI language: 0 = English, 1 = Chinese. Persisted in prefs. */
    static int lang;
    /** Dark theme flag. Persisted in prefs. */
    static boolean dark;

    private static android.content.SharedPreferences prefs;

    /** Inline bilingual string table: returns the entry for the active language. */
    static String L(String en, String zh) {
        return lang == 0 ? en : zh;
    }

    // iOS / SwiftUI semantic palette (light / dark), matched with the PC client
    private static final int COLOR_BG_LIGHT = 0xFFFFFFFF;      // systemBackground
    private static final int COLOR_BG_DARK = 0xFF1C1C1E;
    private static final int COLOR_SECOND_LIGHT = 0xFFF2F2F7;  // secondarySystemBackground
    private static final int COLOR_SECOND_DARK = 0xFF2C2C2E;
    private static final int COLOR_FILL_LIGHT = 0xFFE5E5EA;    // tertiarySystemFill
    private static final int COLOR_FILL_DARK = 0xFF3A3A3C;
    private static final int COLOR_TEXT_LIGHT = 0xFF000000;    // label
    private static final int COLOR_TEXT_DARK = 0xFFFFFFFF;
    private static final int COLOR_SUB_LIGHT = 0xFF6E6E73;     // secondaryLabel
    private static final int COLOR_SUB_DARK = 0xFF9C9CA3;
    private static final int COLOR_ACCENT_LIGHT = 0xFF007AFF;  // systemBlue
    private static final int COLOR_ACCENT_DARK = 0xFF0A84FF;
    private static final int COLOR_PREVIEW = 0xFF000000;       // video surface card

    // UI controls (fields so applyLang/applyTheme can restyle them)
    private TextView tvTitle, tvStatus, tvIp, tvStats, tvProLabel, tvUpdate;
    private Button bSnap, bExit, bStar, bUpdate, bZoomOut, bZoomIn, bLed, bAf, bSwitch, bReconnect, bSettings;
    private Button bAwake, bBright, bLandscape, bLang, bTheme, pcBtn;
    private CheckBox cbVideo, cbAudio, cbAutoUpdate;
    private EditText pcIp;
    private LinearLayout root, proRow, setRow, pcRow, settingsPanel, actionRow, linkRow, checkRow, phoneProRow;
    private ScrollView scroller;
    private FrameLayout previewCard;
    private android.view.TextureView textureView;

    // Runtime state is static so a recreated Activity (EMUI background
    // recreation) reattaches to the live foreground-service session instead
    // of opening a second server / losing the camera slots.
    private static final Handler ui = new Handler(Looper.getMainLooper());

    private static volatile ServerSocket server;
    private static Thread serverThread;
    private static volatile boolean inPcMode;
    private static Thread discoverThread;

    // User-selected stream gates + auto-update (persisted in prefs).
    private static volatile boolean enableVideo = true;
    private static volatile boolean enableAudio = true;
    private static volatile boolean autoUpdate = false;
    private static volatile boolean exiting = false;
    private static volatile MainActivity current;
    private static final Runnable autoUpdateTick = new Runnable() {
        @Override public void run() {
            MainActivity a = current;
            if (a == null || !autoUpdate || exiting) return;
            a.checkUpdate(true);
            ui.postDelayed(this, 30 * 60 * 1000L);
        }
    };

    // camera state, guarded by camLock
    private static final Object camLock = new Object();
    private static Camera camera;
    private static int previewW = REQ_WIDTH;
    private static int previewH = REQ_HEIGHT;
    private static volatile int camRot = 90; // clockwise degrees to make NV21 upright
    private static volatile int previewRot = 90; // TextureView rotation for the local preview
    private static int curCamId = 0;
    private static volatile boolean capturing;

    // Rust engine slots (0 = none)
    private static volatile long videoSlot;
    private static volatile long audioSlot;

    private static final Object micLock = new Object();
    private static AudioRecord audioRecord;
    private static volatile int frameCount;
    private static int lastFrameSample;
    private static long lastFpsTick = System.currentTimeMillis();
    private static String lastStats = "";

    // camera controls (Pro Controls toolbar) + per-session JPEG quality
    private static volatile int jpegQuality = JPEG_QUALITY;
    private static int curCamReq = -1; // -1 back, -2 front, >=0 explicit camera id

    // phone-side Pro settings
    private boolean setAwake;
    private boolean setBright;
    private boolean setLandscape;

    static volatile java.io.File dbgFile;

    static synchronized void dbg(String s) {
        java.io.File f = dbgFile;
        if (f == null) return;
        try (java.io.FileOutputStream fo = new java.io.FileOutputStream(f, true)) {
            fo.write((System.currentTimeMillis() % 100000 + " " + s + "\n").getBytes("US-ASCII"));
        } catch (Exception ignored) { }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        prefs = getSharedPreferences("phonelink", MODE_PRIVATE);
        // EMUI respawns a just-killed foreground Activity; bail out instead of
        // reviving the service, camera and port 4747 after an explicit exit.
        if (prefs.getBoolean("exited", false)
                && System.currentTimeMillis() - prefs.getLong("exit_at", 0L) < 5000L) {
            finish();
            android.os.Process.killProcess(android.os.Process.myPid());
            return;
        }
        dbgFile = new java.io.File(getExternalFilesDir(null), "engine.log");
        dbg("app started");
        lang = prefs.getInt("lang", 0);
        dark = prefs.getBoolean("dark", false);
        setAwake = prefs.getBoolean("awake", false);
        setBright = prefs.getBoolean("bright", false);
        setLandscape = prefs.getBoolean("landscape", false);
        enableVideo = prefs.getBoolean("enable_video", true);
        enableAudio = prefs.getBoolean("enable_audio", true);
        autoUpdate = prefs.getBoolean("auto_update", false);
        exiting = false;
        current = this;
        // User launched the app again: clear the explicit-quit guard.
        prefs.edit().putBoolean("exited", false).commit();
        if (setLandscape) {
            setRequestedOrientation(android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        } // else: follow the system orientation (no forced lock)
        setTitle("PhoneLink v" + APP_VERSION);

        final LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(16), dp(16), dp(16), dp(16));
        this.root = root;

        // Title row: application name + version (matches the PC window title)
        tvTitle = new TextView(this);
        tvTitle.setTextSize(20);
        tvTitle.setTypeface(android.graphics.Typeface.DEFAULT_BOLD);
        root.addView(tvTitle);

        // Status + address captions (secondaryLabel, 2 lines wrap)
        tvStatus = new TextView(this);
        tvStatus.setTextSize(13);
        LinearLayout.LayoutParams statusLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        statusLp.topMargin = dp(4);
        root.addView(tvStatus, statusLp);

        tvIp = new TextView(this);
        tvIp.setTextSize(12);
        LinearLayout.LayoutParams ipCapLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        ipCapLp.topMargin = dp(2);
        ipCapLp.bottomMargin = dp(8);
        root.addView(tvIp, ipCapLp);

        // preview card: rounded black surface (TextureView itself cannot take
        // a background - the FrameLayout card provides it and clips the corner)
        previewCard = new FrameLayout(this);
        LinearLayout.LayoutParams tvp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(260));
        tvp.topMargin = dp(4);
        textureView = new android.view.TextureView(this);
        previewCard.addView(textureView, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        if (android.os.Build.VERSION.SDK_INT >= 21) {
            previewCard.setClipToOutline(true);
        }
        root.addView(previewCard, tvp);

        // re-bind the camera when the surface is (re)created, e.g. rotation;
        // without this the preview stalls and the frame pump times out.
        textureView.setSurfaceTextureListener(new android.view.TextureView.SurfaceTextureListener() {
            @Override public void onSurfaceTextureAvailable(android.graphics.SurfaceTexture st,
                    int w, int h) {
                synchronized (camLock) {
                    if (capturing && camera != null) {
                        try {
                            camera.setPreviewTexture(st);
                            camera.startPreview();
                            dbg("surface re-bound after recreate");
                        } catch (Throwable t) {
                            dbg("surface rebind FAILED " + t);
                        }
                    }
                }
            }
            @Override public void onSurfaceTextureSizeChanged(android.graphics.SurfaceTexture st,
                    int w, int h) { }
            @Override public boolean onSurfaceTextureDestroyed(android.graphics.SurfaceTexture st) {
                return true;
            }
            @Override public void onSurfaceTextureUpdated(android.graphics.SurfaceTexture st) { }
        });

        // Action row: Snap / Exit. Streaming itself is controlled solely by the PC.
        actionRow = new LinearLayout(this);
        actionRow.setOrientation(LinearLayout.HORIZONTAL);
        bSnap = new Button(this);
        bExit = new Button(this);
        bSnap.setTextSize(15);
        bExit.setTextSize(15);
        LinearLayout.LayoutParams actLp =
                new LinearLayout.LayoutParams(0, dp(40), 1f);
        actionRow.addView(bSnap, actLp);
        LinearLayout.LayoutParams actLp2 =
                new LinearLayout.LayoutParams(0, dp(40), 1f);
        actLp2.leftMargin = dp(8);
        actionRow.addView(bExit, actLp2);
        bSnap.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { snap(); }
        });
        bExit.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { exitApp(); }
        });
        LinearLayout.LayoutParams actRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        actRowLp.topMargin = dp(16);
        root.addView(actionRow, actRowLp);

        // GitHub row: Star project / check for updates
        linkRow = new LinearLayout(this);
        linkRow.setOrientation(LinearLayout.HORIZONTAL);
        bStar = new Button(this);
        bUpdate = new Button(this);
        bStar.setTextSize(13);
        bUpdate.setTextSize(13);
        LinearLayout.LayoutParams linkLp = new LinearLayout.LayoutParams(0, dp(36), 1f);
        linkRow.addView(bStar, linkLp);
        LinearLayout.LayoutParams linkLp2 = new LinearLayout.LayoutParams(0, dp(36), 1f);
        linkLp2.leftMargin = dp(8);
        linkRow.addView(bUpdate, linkLp2);
        bStar.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { openGitHub(); }
        });
        bUpdate.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { checkUpdate(false); }
        });
        LinearLayout.LayoutParams linkRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        linkRowLp.topMargin = dp(8);
        root.addView(linkRow, linkRowLp);

        // Dedicated update message row (never overwritten by live stream stats)
        tvUpdate = new TextView(this);
        tvUpdate.setTextSize(12);
        tvUpdate.setVisibility(View.GONE);
        LinearLayout.LayoutParams tvUpdateLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        tvUpdateLp.topMargin = dp(6);
        root.addView(tvUpdate, tvUpdateLp);

        // Stream gates + auto-update checkbox row
        checkRow = new LinearLayout(this);
        checkRow.setOrientation(LinearLayout.HORIZONTAL);
        cbVideo = new CheckBox(this);
        cbAudio = new CheckBox(this);
        cbAutoUpdate = new CheckBox(this);
        cbVideo.setTextSize(12);
        cbAudio.setTextSize(12);
        cbAutoUpdate.setTextSize(12);
        cbVideo.setChecked(enableVideo);
        cbAudio.setChecked(enableAudio);
        cbAutoUpdate.setChecked(autoUpdate);
        cbVideo.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override public void onCheckedChanged(CompoundButton b, boolean on) {
                enableVideo = on;
                prefs.edit().putBoolean("enable_video", on).apply();
                if (!on) stopVideoOnly();
                tvStatus.setText(L("Video ", "视频") + (on ? L("enabled", "已开启") : L("disabled", "已关闭")));
            }
        });
        cbAudio.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override public void onCheckedChanged(CompoundButton b, boolean on) {
                enableAudio = on;
                prefs.edit().putBoolean("enable_audio", on).apply();
                if (!on) stopAudioOnly();
                tvStatus.setText(L("Audio ", "音频") + (on ? L("enabled", "已开启") : L("disabled", "已关闭")));
            }
        });
        cbAutoUpdate.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override public void onCheckedChanged(CompoundButton b, boolean on) {
                autoUpdate = on;
                prefs.edit().putBoolean("auto_update", on).apply();
                ui.removeCallbacks(autoUpdateTick);
                if (on) ui.postDelayed(autoUpdateTick, 3000L);
                tvStatus.setText(L("Auto-update ", "自动更新") + (on ? L("enabled", "已开启") : L("disabled", "已关闭")));
            }
        });
        LinearLayout.LayoutParams cbLp = new LinearLayout.LayoutParams(0, dp(36), 1f);
        checkRow.addView(cbVideo, cbLp);
        LinearLayout.LayoutParams cbLp2 = new LinearLayout.LayoutParams(0, dp(36), 1f);
        checkRow.addView(cbAudio, cbLp2);
        LinearLayout.LayoutParams cbLp3 = new LinearLayout.LayoutParams(0, dp(36), 1f);
        checkRow.addView(cbAutoUpdate, cbLp3);
        LinearLayout.LayoutParams checkRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        checkRowLp.topMargin = dp(4);
        root.addView(checkRow, checkRowLp);

        // Pro Controls: same strip as PC, acting directly on the local camera
        tvProLabel = new TextView(this);
        tvProLabel.setTextSize(13);
        LinearLayout.LayoutParams proLblLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        proLblLp.topMargin = dp(14);
        root.addView(tvProLabel, proLblLp);

        proRow = new LinearLayout(this);
        proRow.setOrientation(LinearLayout.HORIZONTAL);
        bZoomOut = new Button(this);
        bZoomIn = new Button(this);
        bLed = new Button(this);
        bAf = new Button(this);
        bSwitch = new Button(this);
        bReconnect = new Button(this);
        bSettings = new Button(this);
        Button[] pro = { bZoomOut, bZoomIn, bLed, bAf, bSwitch, bReconnect, bSettings };
        for (int i = 0; i < pro.length; i++) {
            pro[i].setTextSize(12);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, dp(34), 1f);
            if (i > 0) lp.leftMargin = dp(4);
            proRow.addView(pro[i], lp);
        }
        LinearLayout.LayoutParams proRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        proRowLp.topMargin = dp(8);
        root.addView(proRow, proRowLp);

        bZoomOut.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { applyControl("zoomout"); }
        });
        bZoomIn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { applyControl("zoomin"); }
        });
        bLed.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { applyControl("torch"); }
        });
        bAf.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { applyControl("af"); }
        });
        bSwitch.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { applyControl("switch"); }
        });
        bReconnect.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { reconnect(); }
        });
        bSettings.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                settingsPanel.setVisibility(
                        settingsPanel.getVisibility() == View.GONE ? View.VISIBLE : View.GONE);
                updatePreviewCard();
            }
        });

        // Status line: [video] stats + local preview fps (matches PC bottom line)
        tvStats = new TextView(this);
        tvStats.setTextSize(12);
        LinearLayout.LayoutParams statsLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        statsLp.topMargin = dp(10);
        tvStats.setMinHeight(dp(34));
        root.addView(tvStats, statsLp);

        // Collapsible settings panel (phone-specific Pro options / language / PC mode)
        settingsPanel = new LinearLayout(this);
        settingsPanel.setOrientation(LinearLayout.VERTICAL);
        settingsPanel.setVisibility(View.GONE);
        LinearLayout.LayoutParams panelLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        panelLp.topMargin = dp(8);
        root.addView(settingsPanel, panelLp);

        phoneProRow = new LinearLayout(this);
        phoneProRow.setOrientation(LinearLayout.HORIZONTAL);
        bAwake = makeProToggle("Awake", "常亮", setAwake, new ProToggle() {
            @Override public boolean onToggle(boolean on) {
                setAwake = on;
                prefs.edit().putBoolean("awake", on).apply();
                if (on) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                else getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                return true;
            }
        }, new LinearLayout.LayoutParams(0, dp(36), 1f));
        phoneProRow.addView(bAwake);
        bBright = makeProToggle("Bright", "高亮", setBright, new ProToggle() {
            @Override public boolean onToggle(boolean on) {
                setBright = on;
                prefs.edit().putBoolean("bright", on).apply();
                WindowManager.LayoutParams lp = getWindow().getAttributes();
                lp.screenBrightness = on
                        ? WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_FULL
                        : WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
                getWindow().setAttributes(lp);
                return true;
            }
        }, new LinearLayout.LayoutParams(0, dp(36), 1f));
        LinearLayout.LayoutParams gap1 = new LinearLayout.LayoutParams(0, dp(36), 1f);
        gap1.leftMargin = dp(8);
        phoneProRow.addView(bBright, gap1);
        bLandscape = makeProToggle("Landscape", "横屏", setLandscape, new ProToggle() {
            @Override public boolean onToggle(boolean on) {
                setLandscape = on;
                prefs.edit().putBoolean("landscape", on).apply();
                setRequestedOrientation(on
                        ? android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                        : android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
                return true;
            }
        }, new LinearLayout.LayoutParams(0, dp(36), 1f));
        LinearLayout.LayoutParams gap2 = new LinearLayout.LayoutParams(0, dp(36), 1f);
        gap2.leftMargin = dp(8);
        phoneProRow.addView(bLandscape, gap2);
        settingsPanel.addView(phoneProRow);

        // appearance row: language / theme
        setRow = new LinearLayout(this);
        setRow.setOrientation(LinearLayout.HORIZONTAL);
        bLang = new Button(this);
        bLang.setTextSize(14);
        bLang.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                lang = (lang == 0) ? 1 : 0;
                prefs.edit().putInt("lang", lang).apply();
                applyLang();
            }
        });
        setRow.addView(bLang, new LinearLayout.LayoutParams(0, dp(36), 1f));
        bTheme = new Button(this);
        bTheme.setTextSize(14);
        bTheme.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                dark = !dark;
                prefs.edit().putBoolean("dark", dark).apply();
                applyTheme();
                applyLang();
            }
        });
        LinearLayout.LayoutParams themeLp = new LinearLayout.LayoutParams(0, dp(36), 1f);
        themeLp.leftMargin = dp(8);
        setRow.addView(bTheme, themeLp);
        LinearLayout.LayoutParams setRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        setRowLp.topMargin = dp(8);
        settingsPanel.addView(setRow, setRowLp);

        // PC client mode row: phone dials the PC's "WiFi Server" listener
        pcRow = new LinearLayout(this);
        pcRow.setOrientation(LinearLayout.HORIZONTAL);
        pcIp = new EditText(this);
        pcIp.setTextSize(15);
        pcIp.setSingleLine(true);
        pcIp.setPadding(dp(12), 0, dp(12), 0);
        LinearLayout.LayoutParams ipLp = new LinearLayout.LayoutParams(0, dp(40), 1f);
        pcRow.addView(pcIp, ipLp);
        pcBtn = new Button(this);
        pcBtn.setTextSize(15);
        LinearLayout.LayoutParams pcBtnLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(40));
        pcBtnLp.leftMargin = dp(8);
        pcRow.addView(pcBtn, pcBtnLp);
        LinearLayout.LayoutParams pcRowLp =
                new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                        LinearLayout.LayoutParams.WRAP_CONTENT);
        pcRowLp.topMargin = dp(8);
        settingsPanel.addView(pcRow, pcRowLp);
        pcBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                final String ip = pcIp.getText().toString().trim();
                if (ip.isEmpty()) {
                    tvStatus.setText(L("Enter the PC IP first", "请先输入 PC 的 IP"));
                    return;
                }
                prefs.edit().putString("pcip", ip).apply();
                connectToPc(ip);
            }
        });
        pcIp.setText(prefs.getString("pcip", ""));

        // scrollable root so nothing is cut off in landscape
        scroller = new ScrollView(this);
        scroller.addView(root);
        setContentView(scroller);

        applyTheme();
        applyLang();
        tvIp.setText(L("IP: ", "IP：") + findIp() + L("   Port: ", "   端口：") + PORT);
        boolean live = server != null && !server.isClosed();
        tvStatus.setText(live
                ? L("Background service active - waiting for PC...", "后台服务运行中 - 等待电脑连接...")
                : L("Auto-ready - waiting for PC...", "自动就绪 - 等待电脑连接..."));
        root.post(new Runnable() { public void run() { updatePreviewCard(); } });

        if (setAwake) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (android.os.Build.VERSION.SDK_INT >= 23) {
            java.util.ArrayList<String> perms = new java.util.ArrayList<String>();
            if (enableVideo) perms.add(android.Manifest.permission.CAMERA);
            if (enableAudio) perms.add(android.Manifest.permission.RECORD_AUDIO);
            if (!perms.isEmpty()) {
                requestPermissions(perms.toArray(new String[0]), 1);
            }
        }
        // Foreground service keeps camera / socket / Rust engine alive when
        // the user presses Home or switches apps (EMUI background kill guard).
        PhoneLinkService.start(this);
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            try {
                requestPermissions(
                        new String[]{ android.Manifest.permission.POST_NOTIFICATIONS }, 2);
            } catch (Exception ignored) { }
        }
        // Zero-touch: always listen for PC connections, and auto-discover a PC
        // that is waiting in "WiFi Server" mode.
        startServer();
        startAutoDiscover();
        if (autoUpdate) ui.postDelayed(autoUpdateTick, 3000L);
    }

    /** Re-apply every UI text for the active language. */
    private void applyLang() {
        tvTitle.setText("PhoneLink v" + APP_VERSION);
        tvProLabel.setText(L("Pro Controls:", "专业控制："));
        bSnap.setText(L("Snap", "截图"));
        bExit.setText(L("Exit", "退出"));
        bStar.setText(L("Star on GitHub", "★ GitHub 点星"));
        bUpdate.setText(L("Check Update", "检查更新"));
        cbVideo.setText(L("Video", "视频"));
        cbAudio.setText(L("Audio", "音频"));
        cbAutoUpdate.setText(L("Auto-upd", "自动更新"));
        bZoomOut.setText("-");
        bZoomIn.setText("+");
        bLed.setText("LED");
        bAf.setText("AF");
        bSwitch.setText(L("Cam", "切镜"));
        bReconnect.setText(L("Re", "重连"));
        bSettings.setText("...");
        bLang.setText(lang == 0 ? "EN" : "中文");
        bTheme.setText(dark
                ? L("Theme: Dark", "主题：深色")
                : L("Theme: Light", "主题：浅色"));
        pcBtn.setText(L("PC Mode", "PC 模式"));
        pcIp.setHint(L("PC IP for Server mode", "服务器模式的 PC IP"));
        tvIp.setText(L("IP: ", "IP：") + findIp() + L("   Port: ", "   端口：") + PORT);
        refreshToggleText(bAwake, setAwake, "Awake", "常亮");
        refreshToggleText(bBright, setBright, "Bright", "高亮");
        refreshToggleText(bLandscape, setLandscape, "Landscape", "横屏");
        setTip(bSnap, "Snap: save a still frame from the stream", "截图：保存一帧当前画面");
        setTip(bExit, "Exit: stop the background service and quit completely", "退出：停止后台服务并彻底退出");
        setTip(bStar, "Open the GitHub repo and press Star", "打开 GitHub 项目页帮忙点 Star");
        setTip(bUpdate, "Check GitHub Releases and install the latest APK", "从 GitHub Releases 获取并安装最新版");
        setTip(bZoomOut, "Zoom out", "缩小（变焦 -）");
        setTip(bZoomIn, "Zoom in", "放大（变焦 +）");
        setTip(bLed, "LED / Torch: toggle the phone flash light", "LED / 手电筒：开关手机闪光灯");
        setTip(bAf, "AF / Autofocus: trigger one focus cycle", "AF / 自动对焦：触发一次对焦");
        setTip(bSwitch, "Cam: switch front / back camera", "切镜：切换前后摄像头");
        setTip(bReconnect, "Reconnect: restart the session", "重连：重新建立连接");
        setTip(bSettings, "Open settings", "打开设置");
        refreshStats();
    }

    /** Attach a hover-style tooltip (API 26+) plus a long-press toast fallback. */
    private void setTip(final Button b, final String en, final String zh) {
        final String txt = L(en, zh);
        if (android.os.Build.VERSION.SDK_INT >= 26) b.setTooltipText(txt);
        b.setOnLongClickListener(new View.OnLongClickListener() {
            @Override public boolean onLongClick(View v) {
                Toast.makeText(MainActivity.this, L(en, zh), Toast.LENGTH_SHORT).show();
                return true;
            }
        });
    }

    /** Re-set a Pro toggle button caption from its stored on/off state. */
    private void refreshToggleText(Button b, boolean on, String en, String zh) {
        String name = L(en, zh);
        b.setText(on ? name + " \u2713" : name);
    }

    /** Re-apply all colors for the active theme (light / dark). */
    private void applyTheme() {
        int bg = dark ? COLOR_BG_DARK : COLOR_BG_LIGHT;
        int second = dark ? COLOR_SECOND_DARK : COLOR_SECOND_LIGHT;
        int fill = dark ? COLOR_FILL_DARK : COLOR_FILL_LIGHT;
        int text = dark ? COLOR_TEXT_DARK : COLOR_TEXT_LIGHT;
        int sub = dark ? COLOR_SUB_DARK : COLOR_SUB_LIGHT;

        scroller.setBackgroundColor(bg);
        root.setBackgroundColor(bg);
        settingsPanel.setBackgroundColor(bg);
        phoneProRow.setBackgroundColor(bg);
        setRow.setBackgroundColor(bg);
        pcRow.setBackgroundColor(bg);
        tvTitle.setTextColor(text);
        tvStatus.setTextColor(sub);
        tvIp.setTextColor(sub);
        tvStats.setTextColor(sub);
        tvProLabel.setTextColor(sub);
        tvUpdate.setTextColor(sub);
        pcIp.setTextColor(text);
        pcIp.setHintTextColor(sub);
        pcIp.setBackground(rounded(second, dp(12)));
        // NOTE: TextureView does not support backgrounds (setBackground throws),
        // the preview card (FrameLayout wrapper) provides the rounded surface
        previewCard.setBackground(rounded(COLOR_PREVIEW, dp(12)));
        if (android.os.Build.VERSION.SDK_INT >= 21) {
            getWindow().setStatusBarColor(bg);
            getWindow().setNavigationBarColor(bg);
        }
        styleButton(bSnap, fill, text, 10, 15);
        styleButton(bExit, fill, text, 10, 15);
        styleButton(bStar, fill, text, 10, 12);
        styleButton(bUpdate, fill, text, 10, 12);
        cbVideo.setTextColor(text);
        cbAudio.setTextColor(text);
        cbAutoUpdate.setTextColor(text);
        styleButton(bZoomOut, fill, text, 10, 12);
        styleButton(bZoomIn, fill, text, 10, 12);
        styleButton(bLed, fill, text, 10, 12);
        styleButton(bAf, fill, text, 10, 12);
        styleButton(bSwitch, fill, text, 10, 12);
        styleButton(bReconnect, fill, text, 10, 12);
        styleButton(bSettings, fill, text, 10, 12);
        styleButton(pcBtn, fill, text, 10, 15);
        styleButton(bLang, fill, text, 10, 14);
        styleButton(bTheme, fill, text, 10, 14);
        styleToggle(bAwake, fill, text);
        styleToggle(bBright, fill, text);
        styleToggle(bLandscape, fill, text);
        getWindow().getDecorView().setBackgroundColor(bg);
    }

    /** px -> dp */
    private int dp(float v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    /**
     * Clockwise degrees needed to rotate raw sensor NV21 frames upright on
     * the current display, following the Android Camera.setDisplayOrientation
     * formula. Camera.setDisplayOrientation stays 0 (EMUI rotates the NV21
     * callback buffer too), so the Rust engine applies this angle to encoded
     * frames and the local TextureView rotates by the same angle.
     */
    private int computeRotation(int camId) {
        android.hardware.Camera.CameraInfo info = new android.hardware.Camera.CameraInfo();
        Camera.getCameraInfo(camId, info);
        int degrees = 0;
        switch (getWindowManager().getDefaultDisplay().getRotation()) {
            case android.view.Surface.ROTATION_90: degrees = 90; break;
            case android.view.Surface.ROTATION_180: degrees = 180; break;
            case android.view.Surface.ROTATION_270: degrees = 270; break;
            default: degrees = 0; break;
        }
        // Raw-buffer rotation (no mirroring): sensor orientation minus the
        // display's clockwise rotation. The stock front-camera formula adds a
        // (360 - rot) flip to compensate preview mirroring, which we do NOT
        // apply (TextureView only rotates), so use the same math for both
        // cameras. On this device front sensor=270 -> rot=270 (upright);
        // the mirrored formula would give 90 -> 180 deg upside down.
        return (info.orientation - degrees + 360) % 360;
    }

    /**
     * Rotation for the local TextureView preview only. EMUI's front-camera
     * preview buffer is mirrored relative to the raw NV21 callback (selfie
     * path), so the stock display formula (with the (360-rot) flip) is the
     * correct compensation there; the encoded stream keeps using
     * computeRotation. Both agree for the back camera.
     */
    private int computePreviewRotation(int camId) {
        android.hardware.Camera.CameraInfo info = new android.hardware.Camera.CameraInfo();
        Camera.getCameraInfo(camId, info);
        int degrees = 0;
        switch (getWindowManager().getDefaultDisplay().getRotation()) {
            case android.view.Surface.ROTATION_90: degrees = 90; break;
            case android.view.Surface.ROTATION_180: degrees = 180; break;
            case android.view.Surface.ROTATION_270: degrees = 270; break;
            default: degrees = 0; break;
        }
        if (info.facing == android.hardware.Camera.CameraInfo.CAMERA_FACING_FRONT) {
            int rot = (info.orientation + degrees) % 360;
            return (360 - rot) % 360;
        }
        return (info.orientation - degrees + 360) % 360;
    }

    /** Size the preview card to the rotated frame's aspect ratio. */
    private void updatePreviewCard() {
        if (previewCard == null || root == null) return;
        int availW = root.getWidth() - dp(32);
        if (availW <= 0) availW = getResources().getDisplayMetrics().widthPixels - dp(32);
        if (availW < dp(160)) availW = dp(160);
        boolean turned = (previewRot == 90 || previewRot == 270);
        int fw = turned ? previewH : previewW;
        int fh = turned ? previewW : previewH;
        int maxH = Math.round(getResources().getDisplayMetrics().heightPixels * 0.46f);
        int h = Math.round(availW * (float) fh / Math.max(1, fw));
        int w = availW;
        if (h > maxH) {
            h = maxH;
            w = Math.round(maxH * (float) fw / Math.max(1, fh));
        }
        LinearLayout.LayoutParams lp =
                new LinearLayout.LayoutParams(Math.max(dp(160), w), Math.max(dp(160), h));
        lp.topMargin = dp(4);
        lp.gravity = android.view.Gravity.CENTER_HORIZONTAL;
        previewCard.setLayoutParams(lp);
        previewCard.post(new Runnable() { public void run() { applyPreviewRotation(); } });
    }

    /** Rotate the local TextureView itself (not the camera) so the NV21
     *  callback buffer stays in raw sensor orientation for the Rust encoder.
     *  EMUI applies Camera.setDisplayOrientation to preview callbacks too,
     *  which would otherwise rotate the encoded stream twice (180 deg). */
    private void applyPreviewRotation() {
        if (textureView == null || previewCard == null) return;
        int cw = previewCard.getWidth(), ch = previewCard.getHeight();
        if (cw <= 0 || ch <= 0) return;
        boolean turned = (previewRot == 90 || previewRot == 270);
        int vw = turned ? ch : cw;
        int vh = turned ? cw : ch;
        textureView.setLayoutParams(new FrameLayout.LayoutParams(
                Math.max(1, vw), Math.max(1, vh), android.view.Gravity.CENTER));
        textureView.setRotation(previewRot);
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        int rot = computeRotation(curCamId);
        camRot = rot;
        previewRot = computePreviewRotation(curCamId);
        synchronized (camLock) {
            if (camera != null) {
                try { camera.setDisplayOrientation(0); } catch (Exception ignored) { }
            }
        }
        long vs = videoSlot;
        if (vs > 0) Engine.setRotation(vs, rot);
        dbg("orientation changed rot=" + rot);
        ui.post(new Runnable() {
            public void run() {
                updatePreviewCard();
                applyPreviewRotation();
                applyLang();
            }
        });
    }

    /** Rounded solid-color drawable (SwiftUI RoundedRectangle). */
    private android.graphics.drawable.GradientDrawable rounded(int color, float radiusPx) {
        android.graphics.drawable.GradientDrawable d = new android.graphics.drawable.GradientDrawable();
        d.setShape(android.graphics.drawable.GradientDrawable.RECTANGLE);
        d.setColor(color);
        d.setCornerRadius(radiusPx);
        return d;
    }

    /** Flat rounded button: no default shadow, no all-caps. radiusDp in dp. */
    private void styleButton(Button b, int bg, int fg, float radiusDp, float textSp) {
        if (android.os.Build.VERSION.SDK_INT >= 21) b.setStateListAnimator(null);
        b.setAllCaps(false);
        b.setTextSize(textSp);
        b.setTextColor(fg);
        b.setBackground(rounded(bg, dp(radiusDp)));
        b.setPadding(dp(8), 0, dp(8), 0);
    }

    /** Pro toggle: tinted capsule; the \u2713 suffix shows the on-state. */
    private void styleToggle(Button b, int bg, int fg) {
        if (android.os.Build.VERSION.SDK_INT >= 21) b.setStateListAnimator(null);
        b.setAllCaps(false);
        b.setTextSize(14);
        b.setTextColor(fg);
        b.setBackground(rounded(bg, dp(10)));
        b.setPadding(dp(8), 0, dp(8), 0);
    }

    private interface ProToggle {
        boolean onToggle(boolean on);
    }

    private Button makeProToggle(String en, String zh, boolean initialOn, final ProToggle t,
            LinearLayout.LayoutParams lp) {
        final Button b = new Button(this);
        b.setTextSize(14);
        final boolean[] on = { initialOn };
        t.onToggle(initialOn);
        refreshToggleText(b, initialOn, en, zh);
        b.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                on[0] = !on[0];
                boolean ok = t.onToggle(on[0]);
                if (ok) {
                    refreshToggleText(b, on[0], en, zh);
                }
            }
        });
        b.setLayoutParams(lp);
        return b;
    }

    private static String findIp() {
        try {
            Enumeration<NetworkInterface> nis = NetworkInterface.getNetworkInterfaces();
            for (NetworkInterface ni : Collections.list(nis)) {
                if (!ni.isUp() || ni.isLoopback()) continue;
                Enumeration<InetAddress> addrs = ni.getInetAddresses();
                for (InetAddress a : Collections.list(addrs)) {
                    if (!a.isLoopbackAddress() && a.getAddress().length == 4) {
                        return a.getHostAddress();
                    }
                }
            }
        } catch (Exception ignored) { }
        return "unknown";
    }

    // ------------------------------------------------------------ local actions

    private void snap() {
        long slot = videoSlot;
        if (slot <= 0) {
            tvStatus.setText(L("No active stream to snapshot", "当前无画面可截图"));
            return;
        }
        java.io.File dir = new java.io.File(getExternalFilesDir(Environment.DIRECTORY_PICTURES), "PhoneLink");
        if (!dir.exists()) dir.mkdirs();
        String name = "pl_" + new java.text.SimpleDateFormat("yyyyMMdd_HHmmss",
                java.util.Locale.US).format(new java.util.Date()) + ".jpg";
        java.io.File f = new java.io.File(dir, name);
        if (Engine.saveSnapshot(slot, f.getAbsolutePath())) {
            tvStatus.setText(L("Snapshot saved: ", "截图已保存：") + name);
        } else {
            tvStatus.setText(L("Snapshot failed", "截图失败"));
        }
    }

    private void stopCurrentSession() {
        stopCameraSync();
        stopMic();
        long vs = videoSlot, as = audioSlot;
        videoSlot = 0;
        audioSlot = 0;
        if (vs > 0) Engine.stopSlot(vs);
        if (as > 0) Engine.stopSlot(as);
    }

    private void stopVideoOnly() {
        stopCameraSync();
        long vs = videoSlot;
        videoSlot = 0;
        if (vs > 0) Engine.stopSlot(vs);
    }

    private void stopAudioOnly() {
        stopMic();
        long as = audioSlot;
        audioSlot = 0;
        if (as > 0) Engine.stopSlot(as);
    }

    /** Quit completely: release service, wake/wifi locks, sockets and UI. */
    private void exitApp() {
        exiting = true;
        // commit() (not apply()) so the guard survives an EMUI process respawn.
        prefs.edit().putBoolean("exited", true)
                .putLong("exit_at", System.currentTimeMillis()).commit();
        ui.removeCallbacks(autoUpdateTick);
        stopCurrentSession();
        if (discoverThread != null) discoverThread.interrupt();
        stopServer();
        try { PhoneLinkService.stop(this); } catch (Exception ignored) { }
        finishAndRemoveTask();
        // Do not killProcess() here: EMUI auto-restarts a killed foreground app,
        // which previously revived the foreground service and port 4747.
    }

    private static final String GITHUB_REPO = "https://github.com/G291131988/PhoneLink";

    private void openGitHub() {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(GITHUB_REPO)));
        } catch (Exception e) {
            Toast.makeText(this, L("No browser available", "没有可用浏览器"), Toast.LENGTH_SHORT).show();
        }
    }

    private static int versionToCode(String v) {
        try {
            String[] p = v.split("\\.");
            if (p.length != 3) return 0;
            return Integer.parseInt(p[0]) * 10000
                    + Integer.parseInt(p[1]) * 100 + Integer.parseInt(p[2]);
        } catch (Exception e) {
            return 0;
        }
    }

    private static String readText(java.io.InputStream in) throws IOException {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        int n;
        while ((n = in.read(buf)) > 0) bos.write(buf, 0, n);
        return new String(bos.toByteArray(), "UTF-8");
    }

    private static byte[] readBytes(java.io.InputStream in) throws IOException {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        byte[] buf = new byte[16384];
        int n;
        while ((n = in.read(buf)) > 0) bos.write(buf, 0, n);
        return bos.toByteArray();
    }

    /** Update feedback on its own row so live stream stats never hide it. */
    private void showUpdateMsg(final String msg) {
        Log.i("DroidServer", "[update] " + msg);
        ui.post(new Runnable() { public void run() {
            tvUpdate.setText(msg);
            tvUpdate.setVisibility(View.VISIBLE);
        }});
    }

    /** Write the downloaded APK into the public Downloads folder. */
    private boolean saveApkToDownloads(final byte[] apk, final String ver) {
        String name = "PhoneLink-v" + ver + ".apk";
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                ContentValues cv = new ContentValues();
                cv.put(MediaStore.Downloads.DISPLAY_NAME, name);
                cv.put(MediaStore.Downloads.MIME_TYPE, "application/vnd.android.package-archive");
                cv.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS);
                Uri uri = getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, cv);
                if (uri == null) return false;
                OutputStream out = getContentResolver().openOutputStream(uri);
                try { out.write(apk); out.flush(); } finally { out.close(); }
            } else {
                java.io.File dir = Environment.getExternalStoragePublicDirectory(
                        Environment.DIRECTORY_DOWNLOADS);
                if (!dir.exists()) dir.mkdirs();
                OutputStream out = new java.io.FileOutputStream(new java.io.File(dir, name));
                try { out.write(apk); out.flush(); } finally { out.close(); }
            }
            return true;
        } catch (Exception e) {
            Log.e("DroidServer", "[update] save APK to Downloads failed", e);
            return false;
        }
    }

    private void installApk(final byte[] apk) throws IOException {
        PackageInstaller pi = getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        int sid = pi.createSession(params);
        PackageInstaller.Session session = pi.openSession(sid);
        try {
            OutputStream out = session.openWrite("PhoneLink.apk", 0, apk.length);
            try {
                out.write(apk);
                out.flush();
                session.fsync(out);
            } finally {
                out.close();
            }
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= 23) flags |= PendingIntent.FLAG_IMMUTABLE;
            PendingIntent pending = PendingIntent.getActivity(
                    this, sid, new Intent(this, MainActivity.class), flags);
            session.commit(pending.getIntentSender());
        } finally {
            session.close();
        }
    }

    /** Install silently if allowed, otherwise save the APK for manual install. */
    private void installOrSaveApk(final byte[] apk, final String ver) {
        boolean canInstall = Build.VERSION.SDK_INT < 26
                || getPackageManager().canRequestPackageInstalls();
        if (canInstall) {
            try {
                installApk(apk);
                showUpdateMsg(L("Update v" + ver + " ready - confirm install",
                        "新版 v" + ver + " 已就绪，请确认安装"));
                return;
            } catch (Exception e) {
                Log.e("DroidServer", "[update] PackageInstaller failed", e);
            }
        }
        if (saveApkToDownloads(apk, ver)) {
            showUpdateMsg(L("Update v" + ver + " saved to Downloads/PhoneLink-v" + ver
                    + ".apk - tap to install",
                    "新版 v" + ver + " 已存到「下载/PhoneLink-v" + ver
                    + ".apk」，点开安装即可；也可在系统设置中允许安装未知应用后点检查更新"));
        } else {
            showUpdateMsg(L("Update v" + ver + " downloaded but cannot install",
                    "新版 v" + ver + " 已下载，但无法自动安装，请手动授权安装"));
        }
    }

    /** Query the latest GitHub Release, download its APK via reachable mirrors, and install. */
    private void checkUpdate(final boolean silent) {
        if (!silent) {
            bUpdate.setEnabled(false);
            bUpdate.setText(L("Checking...", "检查中..."));
            showUpdateMsg(L("Checking GitHub for updates...", "正在检查 GitHub 更新..."));
        }
        new Thread(new Runnable() {
            @Override public void run() {
                try {
                    HttpURLConnection conn = (HttpURLConnection) new URL(
                            "https://api.github.com/repos/G291131988/PhoneLink/releases/latest")
                            .openConnection();
                    conn.setConnectTimeout(10000);
                    conn.setReadTimeout(15000);
                    conn.setRequestProperty("Accept", "application/vnd.github+json");
                    conn.setRequestProperty("User-Agent", "PhoneLink-Android");
                    if (conn.getResponseCode() != 200) throw new IOException("HTTP " + conn.getResponseCode());
                    JSONObject rel = new JSONObject(readText(conn.getInputStream()));
                    conn.disconnect();
                    String tag = rel.optString("tag_name", "");
                    final String ver = tag.startsWith("v") ? tag.substring(1) : tag;
                    int remoteCode = versionToCode(ver);
                    int localCode = getPackageManager().getPackageInfo(getPackageName(), 0).versionCode;
                    if (remoteCode <= localCode) {
                        ui.post(new Runnable() { public void run() {
                            bUpdate.setEnabled(true);
                            applyLang();
                        }});
                        if (!silent) showUpdateMsg(L("Already up to date", "已是最新版"));
                        return;
                    }
                    String apkUrl = null;
                    long assetId = 0;
                    JSONArray assets = rel.optJSONArray("assets");
                    if (assets != null) {
                        for (int i = 0; i < assets.length(); i++) {
                            JSONObject a = assets.getJSONObject(i);
                            if (a.optString("name", "").endsWith(".apk")) {
                                apkUrl = a.optString("browser_download_url", "");
                                assetId = a.optLong("id", 0);
                                break;
                            }
                        }
                    }
                    if (apkUrl == null || apkUrl.isEmpty()) throw new IOException("no APK asset in release");
                    // GitHub release CDN (github.com) can be unreachable on some networks;
                    // the official API asset endpoint usually works there, with a mirror fallback.
                    String[] sources = {
                        assetId > 0 ? "https://api.github.com/repos/G291131988/PhoneLink/releases/assets/"
                                + assetId : "",
                        apkUrl,
                        "https://ghproxy.net/" + apkUrl
                    };
                    showUpdateMsg(L("Downloading v" + ver + "...", "正在下载 v" + ver + "..."));
                    byte[] apk = null;
                    IOException lastErr = null;
                    for (String u : sources) {
                        if (u == null || u.isEmpty()) continue;
                        try {
                            HttpURLConnection dl = (HttpURLConnection) new URL(u).openConnection();
                            dl.setConnectTimeout(12000);
                            dl.setReadTimeout(30000);
                            dl.setInstanceFollowRedirects(true);
                            dl.setRequestProperty("User-Agent", "PhoneLink-Android");
                            if (u.startsWith("https://api.github.com/"))
                                dl.setRequestProperty("Accept", "application/octet-stream");
                            if (dl.getResponseCode() != 200)
                                throw new IOException("download HTTP " + dl.getResponseCode());
                            byte[] b = readBytes(dl.getInputStream());
                            dl.disconnect();
                            if (b.length < 50000) throw new IOException("APK too small: " + b.length);
                            apk = b;
                            break;
                        } catch (IOException e) {
                            lastErr = e;
                            Log.w("DroidServer", "[update] source failed: " + u, e);
                        }
                    }
                    if (apk == null) throw lastErr;
                    installOrSaveApk(apk, ver);
                    ui.post(new Runnable() { public void run() {
                        bUpdate.setEnabled(true);
                        applyLang();
                    }});
                } catch (final Exception e) {
                    Log.e("DroidServer", "[update] checkUpdate failed", e);
                    ui.post(new Runnable() { public void run() {
                        bUpdate.setEnabled(true);
                        applyLang();
                    }});
                    if (!silent) showUpdateMsg(L("Update failed: ", "更新失败：") + e.getMessage());
                }
            }
        }, "phonelink-update").start();
    }

    private void reconnect() {
        stopCurrentSession();
        startServer();
        startAutoDiscover();
        tvStatus.setText(L("Reconnecting...", "正在重连..."));
        applyLang();
    }

    private void refreshStats() {
        if (tvStats == null || lastStats.isEmpty()) return;
        long now = System.currentTimeMillis();
        double fps = 0;
        if (now > lastFpsTick) fps = (frameCount - lastFrameSample) * 1000.0 / (now - lastFpsTick);
        lastFrameSample = frameCount;
        lastFpsTick = now;
        tvStats.setText(lastStats + " | " + L(
                String.format(java.util.Locale.US, "preview %.1f fps", fps),
                String.format(java.util.Locale.US, "预览 %.1f fps", fps)));
    }

    // ------------------------------------------------------------ server

    private void startServer() {
        if (serverThread != null && server != null && !server.isClosed()) return;
        serverThread = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    server = new ServerSocket();
                    server.setReuseAddress(true);
                    server.bind(new InetSocketAddress(PORT));
                    ui.post(new Runnable() {
                        public void run() {
                            tvStatus.setText(L("Listening on ", "监听端口 ") + PORT
                                    + L(" - waiting for PC", " - 等待电脑连接"));
                        }
                    });
                    while (!server.isClosed()) {
                        final Socket s = server.accept();
                        new Thread(new Runnable() {
                            public void run() { handleConnection(s); }
                        }, "droidserver-conn").start();
                    }
                } catch (Exception e) {
                    ui.post(new Runnable() {
                        public void run() {
                            tvStatus.setText(L("Auto-start failed: ", "自动启动失败：") + e.getMessage());
                        }
                    });
                }
            }
        }, "droidserver-accept");
        serverThread.start();
    }

    private void stopServer() {
        try { if (server != null) server.close(); } catch (Exception ignored) { }
        stopCameraSync();
        stopMic();
        long vs = videoSlot, as = audioSlot;
        videoSlot = 0;
        audioSlot = 0;
        if (vs > 0) Engine.stopSlot(vs);
        if (as > 0) Engine.stopSlot(as);
        serverThread = null;
        ui.post(new Runnable() {
            public void run() {
                tvStatus.setText(L("Restarting auto service...", "正在恢复自动服务..."));
            }
        });
    }

    @Override
    protected void onStop() {
        super.onStop();
        boolean fg = PhoneLinkService.isRunning();
        dbg("activity onStop fg=" + fg + " capturing=" + capturing);
        if (fg) {
            // TextureView's SurfaceTexture is released when the Activity stops;
            // move the camera preview target to the service-owned SurfaceTexture
            // so EMUI keeps pushing NV21 frames to the Rust encoder.
            ui.post(new Runnable() {
                public void run() {
                    synchronized (camLock) {
                        if (capturing && camera != null) {
                            try {
                                camera.setPreviewTexture(PhoneLinkService.surface());
                                camera.startPreview();
                                dbg("camera rebound to service surface");
                            } catch (Throwable t) {
                                dbg("service surface rebind failed " + t);
                            }
                        }
                    }
                }
            });
        }
    }

    @Override
    protected void onDestroy() {
        if (exiting || !PhoneLinkService.isRunning()) {
            if (discoverThread != null) discoverThread.interrupt();
            stopServer();
        } else {
            dbg("activity destroyed, service keeps streaming");
        }
        if (current == this) current = null;
        super.onDestroy();
    }

    /** Periodically broadcasts a UDP discover packet; when a PC in "WiFi
     *  Server" mode answers, dial it automatically (zero-touch pairing). */
    private void startAutoDiscover() {
        if (discoverThread != null) return;
        discoverThread = new Thread(new Runnable() {
            @Override
            public void run() {
                while (!Thread.currentThread().isInterrupted()) {
                    if (inPcMode) {
                        try { Thread.sleep(400); } catch (InterruptedException ignored) { break; }
                        continue;
                    }
                    java.net.DatagramSocket ds = null;
                    try {
                        ds = new java.net.DatagramSocket();
                        ds.setBroadcast(true);
                        ds.setSoTimeout(600);
                        byte[] req = "PHONELINK_DISCOVER".getBytes("US-ASCII");
                        ds.send(new java.net.DatagramPacket(req, req.length,
                                java.net.InetAddress.getByName("255.255.255.255"), 4748));
                        byte[] buf = new byte[128];
                        java.net.DatagramPacket pkt = new java.net.DatagramPacket(buf, buf.length);
                        ds.receive(pkt);
                        String resp = new String(pkt.getData(), 0, pkt.getLength(), "US-ASCII");
                        ds.close();
                        ds = null;
                        if (resp.startsWith("PHONELINK_PC_SERVER")) {
                            final String ip = pkt.getAddress().getHostAddress();
                            dbg("auto-discovered PC " + ip);
                            ui.post(new Runnable() {
                                public void run() { connectToPc(ip); }
                            });
                            Thread.sleep(2000);
                        }
                    } catch (Exception e) {
                        try { Thread.sleep(1500); } catch (InterruptedException ignored) { break; }
                    } finally {
                        if (ds != null) ds.close();
                    }
                }
            }
        }, "droidserver-discover");
        discoverThread.start();
    }

    // ------------------------------------------------------------ PC client mode
    // Phone dials a PC that is waiting with "Create WiFi Server": one connection
    // for video, one for audio. The engine writes the CMD lines (ROLE_CLIENT).

    private void connectToPc(final String ip) {
        if (inPcMode) return;
        inPcMode = true;
        stopServer();
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    ui.post(new Runnable() {
                        public void run() {
                            tvStatus.setText(L("Dialing PC ", "正在拨号 PC ") + ip + ":" + PORT + " ...");
                        }
                    });
                    if (enableAudio) {
                        Socket a = new Socket(ip, PORT);
                        a.setTcpNoDelay(true);
                        startAudioSlot(a, Engine.ROLE_CLIENT);
                    }
                    if (enableVideo) {
                        Socket v = new Socket(ip, PORT);
                        v.setTcpNoDelay(true);
                        handleVideo(v, curCamReq < 0 ? -1 : curCamReq, REQ_WIDTH, REQ_HEIGHT,
                                Engine.ROLE_CLIENT);
                    }
                } catch (Exception e) {
                    ui.post(new Runnable() {
                        public void run() {
                            tvStatus.setText(L("PC connect failed; check PC listener",
                                    "PC 连接失败，请检查 PC 端监听"));
                        }
                    });
                } finally {
                    inPcMode = false;
                    // resume auto-listening so WiFi / USB PC modes keep working
                    startServer();
                }
            }
        }, "droidserver-pc").start();
    }

    private void handleConnection(Socket s) {
        try {
            s.setTcpNoDelay(true);
            String cmd = readCommand(s.getInputStream());
            dbg("got cmd [" + cmd.trim() + "]");
            android.util.Log.i("DroidServer", "got cmd: [" + cmd.replace("\r", "\\r").replace("\n", "\\n") + "]");
            if (cmd.contains("/v1/stop")) {
                stopCameraSync();
                stopMic();
                long vs = videoSlot, as = audioSlot;
                videoSlot = 0;
                audioSlot = 0;
                if (vs > 0) Engine.stopSlot(vs);
                if (as > 0) Engine.stopSlot(as);
                try { s.close(); } catch (Exception ignored) { }
            } else if (cmd.contains("/v2/video")) {
                if (!enableVideo) {
                    try { s.close(); } catch (Exception ignored) { }
                    ui.post(new Runnable() { public void run() {
                        tvStatus.setText(L("Video disabled on phone", "手机端已关闭视频"));
                    }});
                    return;
                }
                int cam = parseCamera(cmd);
                int[] wh = parseSize(cmd, REQ_WIDTH, REQ_HEIGHT);
                jpegQuality = parseQuality(cmd, jpegQuality);
                curCamReq = cam;
                handleVideo(s, cam, wh[0], wh[1], Engine.ROLE_SERVER);
            } else if (cmd.contains("/v2/audio")) {
                if (!enableAudio) {
                    try { s.close(); } catch (Exception ignored) { }
                    ui.post(new Runnable() { public void run() {
                        tvStatus.setText(L("Audio disabled on phone", "手机端已关闭音频"));
                    }});
                    return;
                }
                // startAudioSlot hands ownership to the mic thread
                startAudioSlot(s, Engine.ROLE_SERVER);
            } else {
                try { s.close(); } catch (Exception ignored) { }
            }
        } catch (Exception e) {
            try { s.close(); } catch (Exception ignored) { }
        }
    }

    // "CMD /v2/video.4/640x480?cam=back" style query params.
    // cam: back (default) | front | legacy camera index (0..N-1)
    private static int parseCamera(String cmd) {
        int q = cmd.indexOf("cam=");
        if (q < 0) return -1; // default: first back camera
        String v = cmd.substring(q + 4);
        int end = v.length();
        for (int i = 0; i < v.length(); i++) {
            char ch = v.charAt(i);
            if (!(Character.isLetterOrDigit(ch) || ch == '-')) { end = i; break; }
        }
        v = v.substring(0, end).toLowerCase();
        if ("front".equals(v)) return -2;
        if ("back".equals(v)) return -1;
        try {
            int id = Integer.parseInt(v.replaceAll("[^0-9]", ""));
            if (id >= 0 && id < Camera.getNumberOfCameras()) return id;
        } catch (Exception ignored) { }
        return -1;
    }

    private static int[] parseSize(String cmd, int defW, int defH) {
        try {
            int dot = cmd.indexOf("/v2/video.4/");
            if (dot < 0) return new int[] { defW, defH };
            String rest = cmd.substring(dot + "/v2/video.4/".length());
            int x = rest.indexOf('x');
            if (x <= 0) return new int[] { defW, defH };
            String ws = rest.substring(0, x);
            String hs = rest.substring(x + 1);
            StringBuilder hb = new StringBuilder();
            for (char ch : hs.toCharArray()) {
                if (Character.isDigit(ch)) hb.append(ch); else break;
            }
            int w = Integer.parseInt(ws.replaceAll("[^0-9]", ""));
            int h = Integer.parseInt(hb.toString());
            if (w >= 160 && w <= 7680 && h >= 120 && h <= 4320) return new int[] { w, h };
        } catch (Exception ignored) { }
        return new int[] { defW, defH };
    }

    private static int parseQuality(String cmd, int def) {
        int q = cmd.indexOf("q=");
        if (q < 0) return def;
        StringBuilder qb = new StringBuilder();
        for (char ch : cmd.substring(q + 2).toCharArray()) {
            if (Character.isDigit(ch)) qb.append(ch); else break;
        }
        try {
            int v = Integer.parseInt(qb.toString());
            if (v >= 30 && v <= 95) return v;
        } catch (Exception ignored) { }
        return def;
    }

    private static String readCommand(java.io.InputStream in) throws IOException {
        StringBuilder sb = new StringBuilder();
        long deadline = System.currentTimeMillis() + 400;
        while (sb.length() < 256 && System.currentTimeMillis() < deadline) {
            int n = in.available();
            if (n > 0) {
                byte[] buf = new byte[Math.min(n, 256 - sb.length())];
                int got = in.read(buf);
                if (got <= 0) break;
                sb.append(new String(buf, 0, got, "US-ASCII"));
                deadline = System.currentTimeMillis() + 80;
            } else {
                try { Thread.sleep(10); } catch (InterruptedException ignored) { }
            }
        }
        return sb.toString();
    }

    // ------------------------------------------------------------ camera (looper thread)

    private void openCameraLocked(int camReq, int reqW, int reqH) throws Exception {
        synchronized (camLock) {
            int camId = camReq;
            if (camId < 0) {
                int wantFacing = (camId == -2)
                        ? android.hardware.Camera.CameraInfo.CAMERA_FACING_FRONT
                        : android.hardware.Camera.CameraInfo.CAMERA_FACING_BACK;
                camId = 0;
                android.hardware.Camera.CameraInfo info = new android.hardware.Camera.CameraInfo();
                for (int i = 0; i < Camera.getNumberOfCameras(); i++) {
                    Camera.getCameraInfo(i, info);
                    if (info.facing == wantFacing) { camId = i; break; }
                }
            }
            camera = Camera.open(camId);
            curCamId = camId;
            android.hardware.Camera.CameraInfo oinfo = new android.hardware.Camera.CameraInfo();
            Camera.getCameraInfo(camId, oinfo);
            camRot = computeRotation(camId);
            previewRot = computePreviewRotation(camId);
            // Keep the sensor's raw NV21 orientation: EMUI also rotates preview
            // callback buffers when setDisplayOrientation != 0, which would
            // double-rotate the Rust-encoded stream. The TextureView is
            // rotated instead (applyPreviewRotation).
            camera.setDisplayOrientation(0);
            Camera.Parameters p = camera.getParameters();
            List<Camera.Size> ss = p.getSupportedPreviewSizes();
            Camera.Size best = null;
            for (Camera.Size c0 : ss) {
                if (c0.width == reqW && c0.height == reqH) { best = c0; break; }
            }
            if (best == null) {
                // closest by total pixels without exceeding the request
                long req = (long) reqW * reqH;
                long bestDiff = Long.MAX_VALUE;
                for (Camera.Size c0 : ss) {
                    long px = (long) c0.width * c0.height;
                    long diff = Math.abs(px - req);
                    if (diff < bestDiff) { bestDiff = diff; best = c0; }
                }
            }
            if (best == null) best = ss.get(0);
            p.setPreviewSize(best.width, best.height);
            p.setPreviewFormat(ImageFormat.NV21);
            camera.setParameters(p);
            previewW = best.width;
            previewH = best.height;
            ui.post(new Runnable() { public void run() { updatePreviewCard(); } });
            android.util.Log.i("DroidServer", "camera " + camId + " facing="
                    + (oinfo.facing == android.hardware.Camera.CameraInfo.CAMERA_FACING_FRONT
                        ? "front" : "back")
                    + " sensor=" + oinfo.orientation + " opened "
                    + previewW + "x" + previewH + " rot=" + camRot);
        }
    }

    private void startStreamingLocked() throws Exception {
        synchronized (camLock) {
            capturing = true;
            final int w = previewW, h = previewH;
            final int bufsize = w * h * 3 / 2;
            // bind the real TextureView surface: EMUI legacy camera only pushes
            // preview-callback frames when a real display target consumes the stream
            boolean bound = false;
            if (textureView != null && textureView.isAvailable()) {
                camera.setPreviewTexture(textureView.getSurfaceTexture());
                bound = true;
            } else if (PhoneLinkService.isRunning()) {
                // TextureView not yet available (EMUI recreation / surface lost):
                // bind the service-owned SurfaceTexture so EMUI still delivers NV21.
                camera.setPreviewTexture(PhoneLinkService.surface());
                bound = true;
            }
            android.util.Log.i("DroidServer", "surface bound=" + bound + " tvAvailable=" + (textureView != null && textureView.isAvailable()));
            Camera.PreviewCallback cb = new Camera.PreviewCallback() {
                @Override
                public void onPreviewFrame(byte[] data, Camera c) {
                    // main thread: copy NV21 into the Rust engine queue only;
                    // rotation + JPEG encoding happens on the engine thread in Rust.
                    long slot = videoSlot;
                    if (capturing && slot > 0) {
                        Engine.pushFrame(slot, data, data.length);
                        frameCount++;
                    }
                    if (capturing && camera != null) {
                        camera.addCallbackBuffer(data);
                    } else if (c != null) {
                        try { c.setPreviewCallbackWithBuffer(null); } catch (Exception ignored) { }
                    }
                }
            };
            camera.setPreviewCallbackWithBuffer(cb);
            for (int i = 0; i < 4; i++) camera.addCallbackBuffer(new byte[bufsize]);
            camera.startPreview();
            android.util.Log.i("DroidServer", "preview started");
        }
    }

    private void stopCameraSync() {
        synchronized (camLock) {
            capturing = false;
            Camera c = camera;
            camera = null;
            if (c != null) {
                try { c.stopPreview(); } catch (Exception ignored) { }
                try { c.setPreviewCallbackWithBuffer(null); } catch (Exception ignored) { }
                try { c.setPreviewTexture(null); } catch (Exception ignored) { }
                try { c.release(); } catch (Exception ignored) { }
                android.util.Log.i("DroidServer", "camera released");
            }
        }
    }

    // ------------------------------------------------------------ camera controls
    // Runs on the main looper; camera state guarded by camLock (reentrant).

    private void applyControl(String c) {
        synchronized (camLock) {
            if (camera == null) {
                if (c.equals("switch")) {
                    curCamReq = (curCamReq == -2) ? -1 : -2;
                    tvStatus.setText(L("Camera selected for next session", "已选择下次连接的摄像头"));
                }
                return;
            }
            try {
                if (c.equals("zoomin") || c.equals("zoomout")) {
                    Camera.Parameters p = camera.getParameters();
                    if (p.isZoomSupported()) {
                        int max = p.getMaxZoom();
                        int step = Math.max(1, max / 10);
                        int z = p.getZoom() + (c.equals("zoomin") ? step : -step);
                        p.setZoom(Math.max(0, Math.min(max, z)));
                        camera.setParameters(p);
                    }
                } else if (c.equals("torch")) {
                    Camera.Parameters p = camera.getParameters();
                    java.util.List<String> fm = p.getSupportedFlashModes();
                    if (fm != null && fm.contains(Camera.Parameters.FLASH_MODE_TORCH)) {
                        if (Camera.Parameters.FLASH_MODE_TORCH.equals(p.getFlashMode())) {
                            p.setFlashMode(Camera.Parameters.FLASH_MODE_OFF);
                        } else {
                            p.setFlashMode(Camera.Parameters.FLASH_MODE_TORCH);
                        }
                        camera.setParameters(p);
                    }
                } else if (c.equals("af")) {
                    camera.autoFocus(new Camera.AutoFocusCallback() {
                        @Override
                        public void onAutoFocus(boolean ok, Camera cc) { }
                    });
                } else if (c.equals("switch")) {
                    switchCameraLocked();
                }
            } catch (Throwable t) {
                android.util.Log.e("DroidServer", "ctl " + c + " error", t);
            }
        }
    }

    // Live front/back switch on an active session: same requested size, so the
    // already-sent stream header stays valid; frames carry per-frame lengths.
    private void switchCameraLocked() throws Exception {
        int next;
        if (curCamReq >= 0) {
            android.hardware.Camera.CameraInfo info = new android.hardware.Camera.CameraInfo();
            Camera.getCameraInfo(curCamReq, info);
            next = (info.facing == android.hardware.Camera.CameraInfo.CAMERA_FACING_FRONT)
                    ? -1 : -2;
        } else {
            next = (curCamReq == -2) ? -1 : -2;
        }
        if (capturing) {
            camera.stopPreview();
            camera.setPreviewCallbackWithBuffer(null);
            try { camera.setPreviewTexture(null); } catch (Exception ignored) { }
            camera.release();
            camera = null;
            openCameraLocked(next, previewW, previewH);
            curCamReq = next;
            long vs = videoSlot;
            if (vs > 0) Engine.setRotation(vs, camRot);
            startStreamingLocked();
            ui.post(new Runnable() {
                public void run() { tvStatus.setText(L("Camera switched", "摄像头已切换")); }
            });
        } else {
            curCamReq = next;
            ui.post(new Runnable() {
                public void run() { tvStatus.setText(L("Camera switched", "摄像头已切换")); }
            });
        }
    }

    // ------------------------------------------------------------ video session

    /**
     * Take exclusive ownership of the socket for the Rust engine: dup the fd
     * via the engine, then close Java's copy. The engine now holds a fully
     * independent fd - Java GC/finalizer/close can never kill the stream.
     * Returns -1 if the socket was already lost.
     */
    private static int takeFd(Socket s) {
        try {
            android.os.ParcelFileDescriptor pfd = android.os.ParcelFileDescriptor.fromSocket(s);
            int fd = pfd.detachFd(); // wraps the socket's ORIGINAL fd
            int dup = Engine.dupFd(fd);
            dbg("takeFd orig=" + fd + " dup=" + dup + " remote=" + s.getPort());
            // close Java's copy either way: on dup success the engine owns an
            // independent fd; on dup failure we abort the session entirely
            // rather than falling back to shared-ownership fds
            try { s.close(); } catch (Exception ignored) { }
            return dup;
        } catch (Exception e) {
            dbg("takeFd FAILED " + e);
            return -1;
        }
    }

    /**
     * Open the camera (main looper - EMUI requirement), hand the socket fd to
     * the Rust engine which writes the stream header and pumps frames, then
     * keep this thread parked until the session ends.
     */
    private void handleVideo(final Socket s, final int camReq, final int reqW, final int reqH,
                             final int role) {
        final java.util.concurrent.CountDownLatch opened = new java.util.concurrent.CountDownLatch(1);
        final boolean[] ok = { false };
        ui.post(new Runnable() {
            public void run() {
                try {
                    openCameraLocked(camReq, reqW, reqH);
                    ok[0] = true;
                } catch (Throwable t) {
                    dbg("camera open FAILED " + t);
                    android.util.Log.e("DroidServer", "open camera error", t);
                } finally {
                    opened.countDown();
                }
            }
        });
        try { opened.await(); } catch (InterruptedException ignored) { }
        if (!ok[0]) {
            ui.post(new Runnable() { public void run() { stopCameraSync(); } });
            return;
        }

        // take exclusive ownership BEFORE the slow camera open: the engine
        // dup is independent of Java's socket lifetime from this point on
        final int rustFd = takeFd(s);
        if (rustFd < 0) {
            dbg("takeFd failed, aborting video session");
            ui.post(new Runnable() { public void run() { stopCameraSync(); } });
            return;
        }

        final int w, h;
        synchronized (camLock) { w = previewW; h = previewH; }
        // session end latch: the parked thread below must wait for the real
        // engine session end (NOT the global `capturing` flag, which is set
        // by a main-thread post and races the park's first check)
        final java.util.concurrent.CountDownLatch done = new java.util.concurrent.CountDownLatch(1);
        final Engine.Callback cb = new Engine.Callback() {
            @Override
            public void onDebug(String m) { dbg("R: " + m); }
            @Override
            public void onStats(String line) {
                lastStats = line;
                ui.post(new Runnable() { public void run() { refreshStats(); } });
            }
            @Override
            public void onCtl(String c) {
                ui.post(new Runnable() {
                    public void run() { applyControl(c); }
                });
            }
            @Override
            public void onVideoEnd(String why) {
                ui.post(new Runnable() {
                    public void run() {
                        stopCameraSync();
                        long vs = videoSlot;
                        videoSlot = 0;
                        if (vs > 0) Engine.stopSlot(vs);
                        tvStatus.setText(L("Video ended (", "视频已结束 (") + why + ")");
                        done.countDown();
                    }
                });
            }
        };
        try {
            videoSlot = Engine.startVideo(rustFd, role, camReq, w, h, jpegQuality, camRot, cb);
        } catch (Throwable t) {
            dbg("engine start failed " + t);
            android.util.Log.e("DroidServer", "engine start failed", t);
            ui.post(new Runnable() { public void run() { stopCameraSync(); } });
            Engine.stopSlot(videoSlot);
            return;
        }

        // register callback + start preview on the main thread
        ui.post(new Runnable() {
            public void run() {
                try { startStreamingLocked(); } catch (Throwable t) {
                    android.util.Log.e("DroidServer", "start streaming error", t);
                }
                boolean turned = (camRot == 90 || camRot == 270);
                tvStatus.setText(L("Streaming video ", "正在推流视频 ")
                        + (turned ? h : w) + "x" + (turned ? w : h));
            }
        });

        // park until the session ends; if the engine slot failed to start
        // (slot <= 0) there is no Rust thread to report an end, so skip.
        if (videoSlot > 0) {
            try { done.await(); } catch (InterruptedException ignored) { }
        }
        long vs = videoSlot;
        videoSlot = 0;
        if (vs > 0) Engine.stopSlot(vs);
        done.countDown();
    }

    // ------------------------------------------------------------ audio

    /** Hand the socket to the Rust engine and run the mic reader loop. */
    private void startAudioSlot(final Socket s, final int role) {
        stopMic();
        final Engine.Callback cb = new Engine.Callback() {
            @Override
            public void onDebug(String m) { dbg("R: " + m); }
            @Override
            public void onAudioEnd(String why) {
                ui.post(new Runnable() {
                    public void run() { tvStatus.setText(L("Audio ended", "音频已结束")); }
                });
            }
        };
        final int rustFd = takeFd(s);
        if (rustFd < 0) return;
        final long slot;
        try {
            slot = Engine.startAudio(rustFd, role, cb);
        } catch (Throwable t) {
            dbg("audio engine failed " + t);
            android.util.Log.e("DroidServer", "audio engine failed", t);
            return;
        }
        audioSlot = slot;
        new Thread(new Runnable() {
            public void run() { micLoop(slot); }
        }, "droidserver-mic").start();
    }

    private void micLoop(long slot) {
        try {
            int minBuf = AudioRecord.getMinBufferSize(SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
            AudioRecord rec = new AudioRecord(MediaRecorder.AudioSource.MIC, SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
                    Math.max(minBuf, 8192));
            synchronized (micLock) { audioRecord = rec; }
            rec.startRecording();

            ui.post(new Runnable() {
                public void run() { tvStatus.setText(L("Streaming audio 16kHz", "正在推流音频 16kHz")); }
            });

            // packet = 2 subframes x 640 bytes = 1280 bytes = 2 x 20 ms
            byte[] pkt = new byte[1280];
            while (true) {
                int off = 0;
                while (off < pkt.length) {
                    int n = rec.read(pkt, off, pkt.length - off);
                    if (n < 0) throw new IOException("mic stopped");
                    off += n;
                }
                if (!Engine.pushAudio(slot, pkt, pkt.length)) break;
            }
        } catch (Exception e) {
            ui.post(new Runnable() {
                public void run() { tvStatus.setText(L("Audio ended", "音频已结束")); }
            });
        } finally {
            stopMic();
            Engine.stopSlot(slot);
            if (audioSlot == slot) audioSlot = 0;
        }
    }

    private void stopMic() {
        synchronized (micLock) {
            AudioRecord r = audioRecord;
            audioRecord = null;
            if (r != null) {
                try { r.stop(); } catch (Exception ignored) { }
                try { r.release(); } catch (Exception ignored) { }
            }
        }
    }
}
