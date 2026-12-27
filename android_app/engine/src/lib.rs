//! PhoneLink Android engine — Rust core loaded into the APK via JNI.
//!
//! Responsibilities (all wire-format work lives here, mirroring the DroidCam
//! protocol we reverse-engineered):
//!   * video: 9-byte stream header [w u16 BE][h u16 BE][fmt 0x21][magic 0x307fe8f5 LE]
//!            then per frame [4B len LE][JPEG], JPEG encoded in Rust on the
//!            engine thread (main thread only copies NV21 into the queue)
//!   * ctl:   dup'd fd reader thread, "CTL <name>\n" lines upcalled to Java
//!   * audio: "-@pcm" + subframes(2) 6-byte reply, then raw 1280-byte packets
//!
//! Java keeps what EMUI forces it to keep: Camera API lifecycle, TextureView
//! surface binding, AudioRecord. Camera callbacks push raw NV21 frames into
//! the engine through `pushFrame`.

use jni::objects::{GlobalRef, JClass, JObject, JPrimitiveArray, JString, JValue};
use jni::sys::{jboolean, jbyte, jint, jlong};
use jni::JNIEnv;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::io::FromRawFd;
#[cfg(windows)]
use std::os::windows::io::FromRawFd;

const ROLE_SERVER: jint = 0; // PC dialed us; Java already read the CMD line
const ROLE_CLIENT: jint = 1; // we dialed the PC's WiFi Server; engine writes CMD
const FRAME_TIMEOUT: Duration = Duration::from_millis(8000);

#[cfg(unix)]
extern "C" {
    fn dup(fd: i32) -> i32;
}
#[cfg(windows)]
extern "C" {
    fn _dup(fd: i32) -> i32;
}
fn dup_fd(fd: i32) -> i32 {
    #[cfg(unix)]
    {
        unsafe { dup(fd) }
    }
    #[cfg(windows)]
    {
        unsafe { _dup(fd) }
    }
}

// ------------------------------------------------------------ slot registry

struct SlotHandle {
    stop: Arc<AtomicBool>,
    /// clockwise degrees applied to raw NV21 before JPEG encoding (0/90/180/270)
    rot: Arc<AtomicU16>,
    /// most recent encoded JPEG, for the phone-side Snap button
    last_jpeg: Arc<Mutex<Option<Vec<u8>>>>,
    /// clone of the live socket; used to force-wake threads from stopSlot
    sock: TcpStream,
    tx: Option<SyncSender<Vec<u8>>>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static SLOTS: OnceLock<Mutex<HashMap<u64, Arc<SlotHandle>>>> = OnceLock::new();

fn slots() -> &'static Mutex<HashMap<u64, Arc<SlotHandle>>> {
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

// ------------------------------------------------------------ callback shim

struct Callbacks {
    vm: jni::JavaVM,
    obj: GlobalRef,
}

impl Callbacks {
    /// Fire-and-forget string upcall; exceptions from Java are cleared.
    fn upcall_string(&self, method: &str, value: &str) {
        let Ok(mut env) = self.vm.attach_current_thread() else {
            return;
        };
        let jstr: JObject = match env.new_string(value) {
            Ok(s) => s.into(),
            Err(_) => return,
        };
        let sig = "(Ljava/lang/String;)V";
        if env
            .call_method(&self.obj, method, sig, &[JValue::Object(&jstr)])
            .is_err()
        {
            let _ = env.exception_clear();
        }
    }
}

// ------------------------------------------------------------ JPEG encoding

/// NV21 (Y plane + interleaved VU at half res) -> full-res interleaved
/// Y (Cb, Cr) triplets as jpeg-encoder's ColorType::Ycbcr expects.
/// Chroma is 2x nearest-neighbor upscaled; the encoder subsamples it back.
fn nv21_to_ycc(nv21: &[u8], w: usize, h: usize, out: &mut Vec<u8>) -> bool {
    let y_len = w * h;
    let cw = (w + 1) / 2;
    let ch = (h + 1) / 2;
    if nv21.len() < y_len + cw * ch * 2 {
        return false;
    }
    out.resize(y_len * 3, 0);
    // Y plane, strided
    for i in 0..y_len {
        out[3 * i] = nv21[i];
    }
    let chroma = &nv21[y_len..y_len + cw * ch * 2]; // NV21: V,U interleaved
    // chroma upscale: two source samples advance every two output pixels;
    // pixel layout is [Y][Cb][Cr] so chroma lands on base+1 / base+2
    for row in 0..h {
        let cbase = (row >> 1) * cw;
        let mut base = 3 * row * w;
        let mut ci = cbase;
        let mut col = 0;
        while col < w {
            let cb = chroma[2 * ci + 1]; // U = Cb
            let cr = chroma[2 * ci]; // V = Cr
            out[base + 1] = cb;
            out[base + 2] = cr;
            if col + 1 < w {
                out[base + 4] = cb;
                out[base + 5] = cr;
            }
            base += 6;
            ci += 1;
            col += 2;
        }
    }
    true
}

/// NV21 -> YCbCr with an optional clockwise rotation (0/90/180/270).
/// Returns the output (width, height). Rotation maps destination pixels back
/// to source coordinates; chroma is nearest-neighbor subsampled as before.
fn nv21_to_ycc_rot(
    nv21: &[u8], w: usize, h: usize, rot: u16, out: &mut Vec<u8>,
) -> Option<(usize, usize)> {
    let y_len = w * h;
    let cw = (w + 1) / 2;
    let ch = (h + 1) / 2;
    if nv21.len() < y_len + cw * ch * 2 {
        return None;
    }
    let (dw, dh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
    if rot == 0 {
        if !nv21_to_ycc(nv21, w, h, out) {
            return None;
        }
        return Some((dw, dh));
    }
    let chroma = &nv21[y_len..y_len + cw * ch * 2]; // NV21: V,U interleaved
    out.resize(dw * dh * 3, 0);
    for dy in 0..dh {
        for dx in 0..dw {
            let (sx, sy) = match rot {
                90 => (dy, h - 1 - dx),
                180 => (w - 1 - dx, h - 1 - dy),
                _ => (w - 1 - dy, dx), // 270
            };
            let di = (dy * dw + dx) * 3;
            out[di] = nv21[sy * w + sx];
            let ci = (sy >> 1) * cw + (sx >> 1);
            out[di + 1] = chroma[2 * ci + 1]; // U = Cb
            out[di + 2] = chroma[2 * ci];     // V = Cr
        }
    }
    Some((dw, dh))
}

/// Encode NV21 to JPEG with an optional clockwise rotation (scalar path on
/// aarch64; engine thread, off-UI). Returns encoded (width, height).
fn encode_jpeg(
    nv21: &[u8], w: usize, h: usize, rot: u16, quality: u8,
    ycc: &mut Vec<u8>, out: &mut Vec<u8>,
) -> Option<(usize, usize)> {
    let (dw, dh) = nv21_to_ycc_rot(nv21, w, h, rot, ycc)?;
    out.clear();
    let mut enc = jpeg_encoder::Encoder::new(out, quality.min(100));
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
    enc.set_density(jpeg_encoder::Density::None);
    enc.encode(ycc, dw as u16, dh as u16, jpeg_encoder::ColorType::Ycbcr)
        .ok()
        .map(|_| (dw, dh))
}

fn write_frame(sock: &mut TcpStream, jpeg: &[u8]) -> std::io::Result<()> {
    let len = (jpeg.len() as u32).to_le_bytes();
    sock.write_all(&len)?;
    sock.write_all(jpeg)?;
    sock.flush()
}

// ------------------------------------------------------------ video session

fn video_thread(
    cbs: Arc<Callbacks>,
    slot: Arc<SlotHandle>,
    mut sock: TcpStream,
    mut ctl: TcpStream,
    rx: Receiver<Vec<u8>>,
    role: jint,
    w: jint,
    h: jint,
    q: jint,
    rot: Arc<AtomicU16>,
    last_jpeg: Arc<Mutex<Option<Vec<u8>>>>,
) {
    let _ = sock.set_nodelay(true);
    let _ = sock.set_write_timeout(Some(Duration::from_secs(3)));
    let _ = ctl.set_read_timeout(Some(Duration::from_millis(500)));
    let r0 = rot.load(Ordering::Relaxed);
    let (ow, oh) = if r0 == 90 || r0 == 270 { (h, w) } else { (w, h) };
    cbs.upcall_string("onDebug", &format!("[pl-video] up role={} w={} h={} q={} rot={} out={}x{}", role, w, h, q, r0, ow, oh));

    // 1) handshake: client role writes the CMD request, both roles send the header
    if role == ROLE_CLIENT {
        let cmd = format!("CMD /v2/video.4/{}x{}?q={}\r\n\r\n", ow, oh, q);
        if sock.write_all(cmd.as_bytes()).is_err() {
            cbs.upcall_string("onVideoEnd", "send request failed");
            return;
        }
        let _ = sock.flush();
    }
    let mut hdr = [0u8; 9];
    hdr[0] = ((ow as u32) >> 8) as u8;
    hdr[1] = (ow & 0xff) as u8;
    hdr[2] = ((oh as u32) >> 8) as u8;
    hdr[3] = (oh & 0xff) as u8;
    hdr[4] = 0x21;
    hdr[5] = 0xf5;
    hdr[6] = 0xe8;
    hdr[7] = 0x7f;
    hdr[8] = 0x30;
    cbs.upcall_string("onDebug", "[pl-video] writing header");
    if let Err(e) = sock.write_all(&hdr) {
        cbs.upcall_string("onDebug", &format!("[pl-video] header write FAILED {}", e));
        cbs.upcall_string("onVideoEnd", "header write failed");
        return;
    }
    let _ = sock.flush();
    cbs.upcall_string("onDebug", "[pl-video] header sent");

    // 2) CTL reader thread watches the dup'd fd for Pro Controls lines and
    //    client disconnects
    //    client disconnects
    let ctl_cbs = cbs.clone();
    let ctl_stop = slot.stop.clone();
    let ctl_reader = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut acc: Vec<u8> = Vec::with_capacity(256);
        loop {
            if ctl_stop.load(Ordering::Relaxed) {
                break;
            }
            match ctl.read(&mut buf) {
                Ok(0) => {
                    ctl_cbs.upcall_string("onDebug", "[pl-ctl] PC closed connection (EOF)");
                    break; // PC disconnected
                }
                Ok(n) => {
                    acc.extend_from_slice(&buf[..n]);
                    while let Some(pos) = acc.iter().position(|&c| c == b'\n') {
                        let line: Vec<u8> = acc.drain(..=pos).collect();
                        let s = String::from_utf8_lossy(&line).trim().to_string();
                        if let Some(cmd) = s.strip_prefix("CTL ") {
                            ctl_cbs.upcall_string("onCtl", cmd.trim());
                        }
                    }
                    if acc.len() > 512 {
                        acc.clear();
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    ctl_cbs.upcall_string("onDebug", &format!("[pl-ctl] read error {}", e));
                    break;
                }
            }
        }
        ctl_stop.store(true, Ordering::Relaxed);
        ctl_cbs.upcall_string("onDebug", "[pl-ctl] reader exit");
    });

    // 3) frame pump: NV21 in from Java camera callbacks, JPEG out to the PC
    let quality = q.clamp(30, 100) as u8;
    let (uw, uh) = (w.max(1) as usize, h.max(1) as usize);
    let mut ycc: Vec<u8> = Vec::with_capacity(uw * uh * 3);
    let mut jpeg_buf: Vec<u8> = Vec::with_capacity(uw * uh / 4);
    let mut last_frame = Instant::now();
    let mut frames_sent: u64 = 0;
    let mut rep_frames: u64 = 0;
    let mut rep_bytes: u64 = 0;
    let mut last_report = Instant::now();
    loop {
        if slot.stop.load(Ordering::Relaxed) {
            cbs.upcall_string("onDebug", "[pl-video] stop flag set, pump exit");
            break;
        }
        match rx.recv_timeout(Duration::from_millis(1000)) {
            Ok(nv21) => {
                if nv21.is_empty() {
                    break; // poison: engine asked to stop
                }
                let cur_rot = rot.load(Ordering::Relaxed);
                let dims = encode_jpeg(&nv21, uw, uh, cur_rot, quality, &mut ycc, &mut jpeg_buf);
                let Some((jw, jh)) = dims else {
                    cbs.upcall_string("onDebug", &format!("[pl-video] encode failed len={} want={}", nv21.len(), uw * uh * 3 / 2));
                    continue;
                };
                if write_frame(&mut sock, &jpeg_buf).is_err() {
                    cbs.upcall_string("onDebug", &format!("[pl-video] write failed after {} frames", frames_sent));
                    break;
                }
                *last_jpeg.lock().unwrap() = Some(jpeg_buf.clone());
                frames_sent += 1;
                rep_frames += 1;
                rep_bytes += jpeg_buf.len() as u64;
                if frames_sent == 1 {
                    cbs.upcall_string("onDebug", &format!("[pl-video] first frame sent {} bytes ({}x{})", jpeg_buf.len(), jw, jh));
                }
                if last_report.elapsed() >= Duration::from_secs(2) {
                    let secs = last_report.elapsed().as_secs_f64();
                    cbs.upcall_string("onStats", &format!(
                        "[video] {:.1} fps, {} frames, {:.1} KB/s, last {}x{}",
                        rep_frames as f64 / secs, rep_frames, rep_bytes as f64 / secs / 1024.0, jw, jh
                    ));
                    rep_frames = 0;
                    rep_bytes = 0;
                    last_report = Instant::now();
                }
                last_frame = Instant::now();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if last_frame.elapsed() > FRAME_TIMEOUT {
                    cbs.upcall_string("onDebug", "[pl-video] frame timeout");
                    break;
                }
            }
            Err(_) => break,
        }
    }
    cbs.upcall_string("onDebug", &format!("[pl-video] exit frames={}", frames_sent));
    slot.stop.store(true, Ordering::Relaxed);
    let _ = sock.shutdown(Shutdown::Both);
    let _ = ctl_reader.join();
    cbs.upcall_string("onVideoEnd", "session ended");
}

/// Java: Engine.dupFd(fd) -> a real dup the engine exclusively owns.
/// Java must close its own socket copy afterwards; the two fds are then
/// fully independent (close/GC on either side cannot kill the other).
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_dupFd<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
) -> jint {
    if fd < 0 {
        return -1;
    }
    let d = dup_fd(fd);
    if d < 0 {
        return -1;
    }
    // verify the dup is real: same local/peer endpoints as the original.
    // a bogus "dup" (wrong symbol resolution) would close the socket when
    // Java closes its copy, sending FIN mid-session.
    let orig = unsafe { std::mem::ManuallyDrop::new(TcpStream::from_raw_fd(fd)) };
    let dup = unsafe { std::mem::ManuallyDrop::new(TcpStream::from_raw_fd(d)) };
    let same = (orig.local_addr().ok(), orig.peer_addr().ok())
        == (dup.local_addr().ok(), dup.peer_addr().ok());
    if !same {
        return -1;
    }
    d
}

/// Java: Engine.startVideo(fd, role, cam, w, h, q, callback) -> slot id
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_startVideo<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
    role: jint,
    _cam: jint,
    w: jint,
    h: jint,
    q: jint,
    rot: jint,
    callback: JObject<'local>,
) -> jlong {
    if fd < 0 {
        return -1;
    }
    let Ok(gref) = env.new_global_ref(&callback) else {
        return -2;
    };
    let vm = match env.get_java_vm() {
        Ok(v) => v,
        Err(_) => return -2,
    };

    let sock = unsafe { TcpStream::from_raw_fd(fd) };
    let ctl = unsafe { TcpStream::from_raw_fd(dup_fd(fd)) };
    let _ = sock.set_nodelay(true);

    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
    let stop = Arc::new(AtomicBool::new(false));
    let rot = Arc::new(AtomicU16::new(norm_rot(rot)));
    let last_jpeg = Arc::new(Mutex::new(None));
    let sock_for_slot = match sock.try_clone() {
        Ok(s) => s,
        Err(_) => return -3,
    };
    let handle = Arc::new(SlotHandle {
        stop: stop.clone(),
        rot: rot.clone(),
        last_jpeg: last_jpeg.clone(),
        sock: sock_for_slot,
        tx: Some(tx),
    });
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    slots().lock().unwrap().insert(id, handle.clone());

    let cbs = Arc::new(Callbacks { vm, obj: gref });
    cbs.upcall_string("onDebug", &format!("[pl-video] JNI start fd={} role={} rot={}", fd, role, rot.load(Ordering::Relaxed)));
    let _ = std::thread::Builder::new()
        .name("pl-video".into())
        .spawn(move || video_thread(cbs, handle, sock, ctl, rx, role, w, h, q, rot, last_jpeg));
    id as jlong
}

fn norm_rot(deg: jint) -> u16 {
    match ((deg % 360) + 360) % 360 {
        90 => 90,
        180 => 180,
        270 => 270,
        _ => 0,
    }
}

/// Java: Engine.setRotation(slot, degrees) - update NV21 rotation mid-stream.
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_setRotation<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    slot: jlong,
    rot: jint,
) {
    if slot <= 0 {
        return;
    }
    if let Some(h) = slots().lock().unwrap().get(&(slot as u64)) {
        h.rot.store(norm_rot(rot), Ordering::Relaxed);
    }
}

/// Java: Engine.saveSnapshot(slot, path) -> write the last encoded JPEG.
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_saveSnapshot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    slot: jlong,
    path: JString<'local>,
) -> jboolean {
    if slot <= 0 {
        return 0;
    }
    let Ok(jstr) = env.get_string(&path) else {
        return 0;
    };
    let path: String = jstr.into();
    let Some(h) = slots().lock().unwrap().get(&(slot as u64)).cloned() else {
        return 0;
    };
    let jpg = h.last_jpeg.lock().unwrap().clone();
    match jpg {
        Some(data) => std::fs::write(path, data).is_ok() as jboolean,
        None => 0,
    }
}

fn copy_jarray(env: &JNIEnv, data: &JPrimitiveArray<jbyte>, len: jint) -> Option<Vec<u8>> {
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0i8; len as usize];
    env.get_byte_array_region(data, 0, &mut buf).ok()?;
    // reinterpret i8 -> u8 without copying
    Some(unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len()) }.to_vec())
}

/// Java camera callback: push one raw NV21 preview frame. Non-blocking; the
/// frame is dropped when the encode+send pipeline is full (backpressure).
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_pushFrame<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    slot: jlong,
    data: JPrimitiveArray<'local, jbyte>,
    len: jint,
) -> jboolean {
    if slot <= 0 || len <= 0 {
        return 0;
    }
    let handle = match slots().lock().unwrap().get(&(slot as u64)) {
        Some(h) => h.clone(),
        None => return 0,
    };
    let Some(ref tx) = handle.tx else { return 0 };
    if handle.stop.load(Ordering::Relaxed) {
        return 0;
    }
    let Some(bytes) = copy_jarray(&env, &data, len) else {
        return 0;
    };
    match tx.try_send(bytes) {
        Ok(()) => 1,
        Err(_) => 0, // queue full -> frame dropped
    }
}

// ------------------------------------------------------------ audio session

/// Java: Engine.startAudio(fd, role, callback) -> slot id
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_startAudio<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
    role: jint,
    callback: JObject<'local>,
) -> jlong {
    if fd < 0 {
        return -1;
    }
    let Ok(gref) = env.new_global_ref(&callback) else { return -2; };
    let vm = match env.get_java_vm() { Ok(v) => v, Err(_) => return -2 };
    let mut sock = unsafe { TcpStream::from_raw_fd(fd) };
    let _ = sock.set_nodelay(true);
    let _ = sock.set_write_timeout(Some(Duration::from_secs(3)));
    {
        let vm2 = match env.get_java_vm() { Ok(v) => v, Err(_) => return -2 };
        let Ok(gref_dbg) = env.new_global_ref(&callback) else { return -2 };
        Callbacks { vm: vm2, obj: gref_dbg }
            .upcall_string("onDebug", &format!("[pl-audio] start fd={} role={}", fd, role));
    }

    // handshake. client role: we dialed the PC, write the CMD first. server
    // role: Java already read the CMD line off this socket.
    if role == ROLE_CLIENT {
        if sock.write_all(b"CMD /v2/audio\r\n\r\n").is_err() {
            return -4;
        }
        let _ = sock.flush();
    }
    // reply header: "-@pcm" + subframes(2)
    let hdr: [u8; 6] = [b'-', b'@', b'p', b'c', b'm', 2];
    if sock.write_all(&hdr).is_err() {
        return -4;
    }
    let _ = sock.flush();

    let stop = Arc::new(AtomicBool::new(false));
    let sock_for_slot = match sock.try_clone() {
        Ok(s) => s,
        Err(_) => return -3,
    };
    let handle = Arc::new(SlotHandle {
        stop: stop.clone(),
        rot: Arc::new(AtomicU16::new(0)),
        last_jpeg: Arc::new(Mutex::new(None)),
        sock: sock_for_slot,
        tx: None,
    });
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    slots().lock().unwrap().insert(id, handle.clone());

    let cbs = Arc::new(Callbacks { vm, obj: gref });
    let _ = std::thread::Builder::new()
        .name("pl-audio-watch".into())
        .spawn(move || {
            // watcher: detect PC disconnect so the Java side learns the socket died
            let mut probe = match sock.try_clone() {
                Ok(s) => s,
                Err(_) => return,
            };
            let _ = probe.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 64];
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match probe.read(&mut buf) {
                    Ok(0) => {
                        stop.store(true, Ordering::Relaxed);
                        let _ = sock.shutdown(Shutdown::Both);
                        cbs.upcall_string("onAudioEnd", "PC disconnected");
                        break;
                    }
                    Ok(_) => { /* PC may send stray bytes; ignore */ }
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => {
                        stop.store(true, Ordering::Relaxed);
                        cbs.upcall_string("onAudioEnd", "socket error");
                        break;
                    }
                }
            }
        });
    id as jlong
}

/// Java mic worker: push one 1280-byte PCM packet; written to the socket
/// synchronously (called from a worker thread, never the UI thread).
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_pushAudio<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    slot: jlong,
    data: JPrimitiveArray<'local, jbyte>,
    len: jint,
) -> jboolean {
    if slot <= 0 || len <= 0 {
        return 0;
    }
    let handle = match slots().lock().unwrap().get(&(slot as u64)) {
        Some(h) => h.clone(),
        None => return 0,
    };
    if handle.stop.load(Ordering::Relaxed) {
        return 0;
    }
    let Some(bytes) = copy_jarray(&env, &data, len) else {
        return 0;
    };
    let mut sock = match handle.sock.try_clone() {
        Ok(s) => s,
        Err(_) => return 0,
    };
    if sock.write_all(&bytes).and_then(|_| sock.flush()).is_err() {
        return 0;
    }
    1
}

// ------------------------------------------------------------ lifecycle

/// Java: Engine.stopSlot(slot)
#[no_mangle]
pub extern "system" fn Java_com_workbuddy_droidserver_Engine_stopSlot<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    slot: jlong,
) {
    if slot <= 0 {
        return;
    }
    let handle = slots().lock().unwrap().remove(&(slot as u64));
    if let Some(h) = handle {
        h.stop.store(true, Ordering::Relaxed);
        let _ = h.sock.shutdown(Shutdown::Both);
    }
}
