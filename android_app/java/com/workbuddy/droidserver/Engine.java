package com.workbuddy.droidserver;

/**
 * JNI bridge to the Rust engine (libphonelink_engine.so, arm64-v8a).
 *
 * All wire-format work lives in Rust: 9-byte video stream header, JPEG encode
 * (engine thread, off the UI thread), [4B len][JPEG] frame pump, CTL control
 * line reader, audio "-@pcm" handshake and PCM packet writer.
 *
 * fd ownership: callers pass a socket fd obtained via
 * ParcelFileDescriptor.fromSocket(sock).detachFd() - a dup of the socket;
 * the Java Socket object stays open and closes normally.
 */
public abstract class Engine {

    static {
        System.loadLibrary("phonelink_engine");
    }

    /** role: PC dialed us (we already read the CMD line in Java). */
    public static final int ROLE_SERVER = 0;
    /** role: we dialed the PC's WiFi Server; the engine writes the CMD. */
    public static final int ROLE_CLIENT = 1;

    /** Real dup(); caller must close its own socket copy. -1 on failure. */
    public static native int dupFd(int fd);

    public static native long startVideo(int fd, int role, int cam, int w, int h, int q,
            int rot, Callback cb);

    /** Update clockwise NV21 rotation (0/90/180/270) while a session is live. */
    public static native void setRotation(long slot, int rot);

    /** Save the most recent encoded JPEG to path; returns false when none. */
    public static native boolean saveSnapshot(long slot, String path);

    public static native long startAudio(int fd, int role, Callback cb);

    /** Non-blocking; returns false when the pipeline is full (frame dropped). */
    public static native boolean pushFrame(long slot, byte[] nv21, int len);

    /** Blocking socket write; called from the mic worker thread only. */
    public static native boolean pushAudio(long slot, byte[] pcm, int len);

    public static native void stopSlot(long slot);

    /** Upcalls from Rust engine threads; default no-ops. */
    public static abstract class Callback {
        public void onCtl(String cmd) { }
        public void onVideoEnd(String why) { }
        public void onAudioEnd(String why) { }

        /** Periodic video stats line, matching the PC client status bar. */
        public void onStats(String line) { }

        /** Debug trace from Rust engine threads -> logcat (PLEngine tag). */
        public void onDebug(String msg) {
            android.util.Log.i("PLEngine", msg);
        }
    }
}
