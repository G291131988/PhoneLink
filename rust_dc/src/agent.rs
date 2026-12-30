//! Agent / automation interface for PhoneLink.
//!
//! Two machine-readable frontends share the same runtime state:
//!   * `--mcp`          MCP server over stdio (JSON-RPC 2.0, newline-delimited)
//!   * `--api [addr]`   local HTTP JSON API (default 127.0.0.1:4748)
//!
//! Both bind to the local machine only. No cloud service, no telemetry.
//! The camera/microphone stream itself still goes to the installed virtual
//! drivers, so any desktop app (including an AI client) can consume it.

use crate::{adb_forward, audio, video};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Minimal JSON support (no extra crate dependency)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self { Json::Str(s) => Some(s.as_str()), _ => None }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self { Json::Bool(b) => Some(*b), _ => None }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self { Json::Num(n) => Some(*n), _ => None }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
    pub fn obj(pairs: Vec<(&str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    pub fn string(s: impl Into<String>) -> Json { Json::Str(s.into()) }
    pub fn num(n: impl Into<f64>) -> Json { Json::Num(n.into()) }
    pub fn uint(n: u64) -> Json { Json::Num(n as f64) }
    pub fn boolean(b: bool) -> Json { Json::Bool(b) }
}

pub fn parse_json(input: &str) -> Result<Json, String> {
    let b = input.as_bytes();
    let mut p = JsonParser { b, i: 0 };
    let v = p.value()?;
    p.skip_ws();
    if p.i != b.len() {
        return Err(format!("trailing characters at {}", p.i));
    }
    Ok(v)
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.i).copied()
    }
    fn value(&mut self) -> Result<Json, String> {
        match self.peek().ok_or_else(|| "unexpected EOF".to_string())? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => { self.lit("true")?; Ok(Json::Bool(true)) }
            b'f' => { self.lit("false")?; Ok(Json::Bool(false)) }
            b'n' => { self.lit("null")?; Ok(Json::Null) }
            b'-' | b'0'..=b'9' => self.number(),
            c => Err(format!("unexpected byte '{}' at {}", c as char, self.i)),
        }
    }
    fn lit(&mut self, s: &str) -> Result<(), String> {
        if self.b[self.i..].starts_with(s.as_bytes()) {
            self.i += s.len();
            Ok(())
        } else {
            Err(format!("expected {} at {}", s, self.i))
        }
    }
    fn number(&mut self) -> Result<Json, String> {
        let start = self.i;
        while self.i < self.b.len()
            && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|e| e.to_string())?;
        let n = s.parse::<f64>().map_err(|e| e.to_string())?;
        Ok(Json::Num(n))
    }
    fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') { return Err("expected string".into()); }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = *self.b.get(self.i).ok_or_else(|| "unterminated escape".to_string())?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.i + 4 > self.b.len() { return Err("short unicode escape".into()); }
                            let hex = std::str::from_utf8(&self.b[self.i..self.i + 4])
                                .map_err(|e| e.to_string())?;
                            let code = u32::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                            self.i += 4;
                        }
                        _ => return Err(format!("bad escape \\{}", e as char)),
                    }
                }
                _ => {
                    let ch = std::str::from_utf8(&self.b[self.i - 1..self.i])
                        .map_err(|e| e.to_string())?;
                    out.push_str(ch);
                }
            }
        }
        Err("unterminated string".into())
    }
    fn array(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            if self.peek() == Some(b']') { self.i += 1; return Ok(Json::Arr(items)); }
            items.push(self.value()?);
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => { self.i += 1; return Ok(Json::Arr(items)); }
                _ => return Err("expected ',' or ']'".into()),
            }
        }
    }
    fn object(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut pairs = Vec::new();
        loop {
            if self.peek() == Some(b'}') { self.i += 1; return Ok(Json::Obj(pairs)); }
            let k = self.string()?;
            if self.peek() != Some(b':') { return Err("expected ':'".into()); }
            self.i += 1;
            let v = self.value()?;
            pairs.push((k, v));
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => { self.i += 1; return Ok(Json::Obj(pairs)); }
                _ => return Err("expected ',' or '}'".into()),
            }
        }
    }
}

pub fn json_to_string(v: &Json) -> String {
    let mut out = String::new();
    write_json(v, &mut out);
    out
}

fn write_json(v: &Json, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Num(n) => {
            if n.fract() == 0.0 && n.is_finite() && n.abs() < 1e15 {
                out.push_str(&format!("{}", *n as i64));
            } else {
                out.push_str(&format!("{}", n));
            }
        }
        Json::Str(s) => write_json_str(s, out),
        Json::Arr(items) => {
            out.push('[');
            for (i, it) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                write_json(it, out);
            }
            out.push(']');
        }
        Json::Obj(pairs) => {
            out.push('{');
            for (i, (k, val)) in pairs.iter().enumerate() {
                if i > 0 { out.push(','); }
                write_json_str(k, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

// ---------------------------------------------------------------------------
// Shared runtime state
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct RuntimeConfig {
    pub host: String,
    pub port: u16,
    pub width: u16,
    pub height: u16,
    pub camera: Option<String>,
    pub quality: u16,
    pub bgr: bool,
    pub boost: i32,
    pub rate: u32,
    pub video: bool,
    pub audio: bool,
    pub usb: bool,
    pub dry_run: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            host: "192.168.0.101".into(),
            port: 4747,
            width: 640,
            height: 480,
            camera: None,
            quality: 85,
            bgr: true,
            boost: 100,
            rate: 16_000,
            video: true,
            audio: true,
            usb: false,
            dry_run: false,
        }
    }
}

pub struct Agent {
    pub cfg: Mutex<RuntimeConfig>,
    pub running: AtomicBool,
    pub stop: Mutex<Option<Arc<AtomicBool>>>,
    pub threads: Mutex<Vec<JoinHandle<()>>>,
    pub preview: video::PreviewSlot,
    pub video_status: video::StatusSlot,
    pub audio_status: video::StatusSlot,
    pub ctl: video::CtlSlot,
    pub last_error: Mutex<Option<String>>,
}

impl Agent {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cfg: Mutex::new(RuntimeConfig::default()),
            running: AtomicBool::new(false),
            stop: Mutex::new(None),
            threads: Mutex::new(Vec::new()),
            preview: Arc::new(Mutex::new(None)),
            video_status: Arc::new(Mutex::new(String::new())),
            audio_status: Arc::new(Mutex::new(String::new())),
            ctl: Arc::new(Mutex::new(None)),
            last_error: Mutex::new(None),
        })
    }

    pub fn apply_config(&self, j: &Json) -> Result<(), String> {
        let mut cfg = self.cfg.lock().unwrap();
        if let Some(v) = j.get("host").and_then(Json::as_str) { cfg.host = v.to_string(); cfg.usb = false; }
        if let Some(v) = j.get("port").and_then(Json::as_f64) { cfg.port = v as u16; }
        if let Some(v) = j.get("width").and_then(Json::as_f64) { cfg.width = v as u16; }
        if let Some(v) = j.get("height").and_then(Json::as_f64) { cfg.height = v as u16; }
        if let Some(v) = j.get("quality").and_then(Json::as_f64) { cfg.quality = (v as u16).clamp(30, 95); }
        if let Some(v) = j.get("camera").and_then(Json::as_str) { cfg.camera = Some(v.to_string()); }
        if let Some(v) = j.get("video").and_then(Json::as_bool) { cfg.video = v; }
        if let Some(v) = j.get("audio").and_then(Json::as_bool) { cfg.audio = v; }
        if let Some(v) = j.get("usb").and_then(Json::as_bool) { cfg.usb = v; }
        if let Some(v) = j.get("boost").and_then(Json::as_f64) { cfg.boost = v as i32; }
        if !cfg.video && !cfg.audio { return Err("video and audio cannot both be disabled".into()); }
        Ok(())
    }

    pub fn start(&self) -> Result<(), String> {
        if self.running.load(Ordering::Relaxed) {
            return Err("already running (call stop first)".into());
        }
        let cfg = self.cfg.lock().unwrap().clone();
        let mut host = cfg.host.clone();
        if cfg.usb {
            adb_forward(cfg.port)?;
            host = "127.0.0.1".into();
        }
        *self.preview.lock().unwrap() = None;
        *self.video_status.lock().unwrap() = String::new();
        *self.audio_status.lock().unwrap() = String::new();
        *self.last_error.lock().unwrap() = None;
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.lock().unwrap() = Some(stop.clone());
        let mut handles = Vec::new();
        if cfg.video {
            let vcfg = video::VideoConfig {
                host: host.clone(),
                port: cfg.port,
                width: cfg.width,
                height: cfg.height,
                bgr: cfg.bgr,
                camera: cfg.camera.clone(),
                quality: cfg.quality,
                dry_run: cfg.dry_run,
                preview_path: None,
                preview_slot: Some(self.preview.clone()),
                status_slot: Some(self.video_status.clone()),
                ctl_slot: Some(self.ctl.clone()),
            };
            let s = stop.clone();
            handles.push(std::thread::spawn(move || {
                if let Err(e) = video::run(vcfg, s) {
                    eprintln!("[video] fatal: {}", e);
                }
            }));
        }
        if cfg.audio {
            let acfg = audio::AudioConfig {
                host: host.clone(),
                port: cfg.port,
                boost: cfg.boost,
                rate: cfg.rate,
                dry_run: cfg.dry_run,
                wav_path: None,
                status_slot: Some(self.audio_status.clone()),
            };
            let s = stop.clone();
            handles.push(std::thread::spawn(move || {
                if let Err(e) = audio::run(acfg, s) {
                    eprintln!("[audio] fatal: {}", e);
                }
            }));
        }
        *self.threads.lock().unwrap() = handles;
        self.running.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(s) = self.stop.lock().unwrap().as_ref() {
            s.store(true, Ordering::Relaxed);
        }
        let handles = std::mem::take(&mut *self.threads.lock().unwrap());
        for h in handles {
            let _ = h.join();
        }
        *self.ctl.lock().unwrap() = None;
        self.running.store(false, Ordering::Relaxed);
    }

    pub fn status_json(&self) -> Json {
        let cfg = self.cfg.lock().unwrap().clone();
        // Detect threads that exited on their own (e.g. phone disconnected).
        let mut running = self.running.load(Ordering::Relaxed);
        if running {
            let th = self.threads.lock().unwrap();
            if !th.is_empty() && th.iter().all(|h| h.is_finished()) {
                running = false;
                self.running.store(false, Ordering::Relaxed);
            }
        }
        let frame = self.preview.lock().unwrap().clone();
        let (fw, fh, fseq, fbytes) = match frame {
            Some(f) => (f.w, f.h, f.seq, f.jpeg.len()),
            None => (0, 0, 0, 0),
        };
        let vs = self.video_status.lock().unwrap().clone();
        let aus = self.audio_status.lock().unwrap().clone();
        let err = self.last_error.lock().unwrap().clone();
        Json::obj(vec![
            ("running", Json::boolean(running)),
            ("version", Json::string(env!("PHONELINK_VERSION"))),
            ("host", Json::string(cfg.host)),
            ("port", Json::num(cfg.port)),
            ("width", Json::num(cfg.width)),
            ("height", Json::num(cfg.height)),
            ("camera", cfg.camera.map(Json::string).unwrap_or(Json::Str("back".into()))),
            ("quality", Json::num(cfg.quality)),
            ("video_enabled", Json::boolean(cfg.video)),
            ("audio_enabled", Json::boolean(cfg.audio)),
            ("usb", Json::boolean(cfg.usb)),
            ("has_frame", Json::boolean(fseq > 0)),
            ("frame_width", Json::num(fw)),
            ("frame_height", Json::num(fh)),
            ("frame_seq", Json::uint(fseq)),
            ("frame_bytes", Json::uint(fbytes as u64)),
            ("video_status", Json::string(vs)),
            ("audio_status", Json::string(aus)),
            ("error", err.map(Json::string).unwrap_or(Json::Null)),
        ])
    }

    pub fn capture_frame_json(&self) -> Result<(Vec<u8>, Json), String> {
        let f = self.preview.lock().unwrap().clone()
            .ok_or_else(|| "no frame available yet (start streaming first)".to_string())?;
        let meta = Json::obj(vec![
            ("mime", Json::string("image/jpeg")),
            ("width", Json::num(f.w)),
            ("height", Json::num(f.h)),
            ("seq", Json::uint(f.seq)),
            ("bytes", Json::uint(f.jpeg.len() as u64)),
            ("base64", Json::string(base64(&f.jpeg))),
        ]);
        Ok((f.jpeg.clone(), meta))
    }

    pub fn set_camera(&self, camera: &str) -> Result<(), String> {
        {
            let mut cfg = self.cfg.lock().unwrap();
            cfg.camera = Some(camera.to_string());
        }
        if self.running.load(Ordering::Relaxed) {
            self.stop();
            self.start()?;
        }
        Ok(())
    }

    pub fn ctl(&self, cmd: &str) -> Result<(), String> {
        video::ctl_send(&self.ctl, cmd).map_err(|e| e.to_string())
    }

    pub fn dispatch(&self, name: &str, args: &Json) -> Result<Json, String> {
        match name {
            "phonelink_status" => Ok(self.status_json()),
            "phonelink_start" => {
                self.apply_config(args)?;
                self.start()?;
                Ok(self.status_json())
            }
            "phonelink_stop" => {
                self.stop();
                Ok(self.status_json())
            }
            "phonelink_capture_frame" => {
                let (_, meta) = self.capture_frame_json()?;
                Ok(meta)
            }
            "phonelink_set_camera" => {
                let cam = args.get("camera").and_then(Json::as_str)
                    .ok_or_else(|| "missing 'camera'".to_string())?;
                self.set_camera(cam)?;
                Ok(self.status_json())
            }
            "phonelink_ctl" => {
                let cmd = args.get("cmd").and_then(Json::as_str)
                    .ok_or_else(|| "missing 'cmd'".to_string())?;
                self.ctl(cmd)?;
                Ok(Json::obj(vec![("sent", Json::string(cmd))]))
            }
            _ => Err(format!("unknown tool: {}", name)),
        }
    }
}

// ---------------------------------------------------------------------------
// MCP stdio front-end (JSON-RPC 2.0, newline-delimited)
// ---------------------------------------------------------------------------

const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
const DUPLICATE_SAME_ACCESS: u32 = 2;

extern "system" {
    fn GetStdHandle(nStdHandle: u32) -> isize;
    fn SetStdHandle(nStdHandle: u32, hHandle: isize) -> i32;
    fn GetCurrentProcess() -> isize;
    fn DuplicateHandle(
        hSourceProcessHandle: isize,
        hSourceHandle: isize,
        hTargetProcessHandle: isize,
        lpTargetHandle: *mut isize,
        dwDesiredAccess: u32,
        bInheritHandle: i32,
        dwOptions: u32,
    ) -> i32;
}

/// Detach stdout for MCP responses and redirect Rust's println! to stderr.
/// Returns the original stdout handle as a File the MCP loop writes to.
fn take_stdout_for_mcp() -> Option<File> {
    unsafe {
        let orig = GetStdHandle(STD_OUTPUT_HANDLE);
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if orig == 0 || orig == -1 || err == 0 || err == -1 { return None; }
        let mut dup: isize = 0;
        let ok = DuplicateHandle(
            GetCurrentProcess(), orig, GetCurrentProcess(), &mut dup,
            0, 0, DUPLICATE_SAME_ACCESS,
        );
        if ok == 0 { return None; }
        SetStdHandle(STD_OUTPUT_HANDLE, err);
        Some(File::from_raw_handle(dup as *mut std::ffi::c_void))
    }
}

fn tool_definitions() -> Json {
    Json::Arr(vec![
        Json::obj(vec![
            ("name", Json::string("phonelink_status")),
            ("description", Json::string("Get PhoneLink streaming state, FPS status, resolution and latest frame info.")),
            ("inputSchema", Json::obj(vec![("type", Json::string("object")), ("properties", Json::obj(vec![]))])),
        ]),
        Json::obj(vec![
            ("name", Json::string("phonelink_start")),
            ("description", Json::string("Connect to the phone and start pushing camera/microphone to the virtual drivers. Optional: host, port, width, height, camera(front/back/index), quality(30-95), video, audio, usb, boost.")),
            ("inputSchema", Json::obj(vec![
                ("type", Json::string("object")),
                ("properties", Json::obj(vec![
                    ("host", Json::obj(vec![("type", Json::string("string"))])),
                    ("port", Json::obj(vec![("type", Json::string("integer"))])),
                    ("width", Json::obj(vec![("type", Json::string("integer"))])),
                    ("height", Json::obj(vec![("type", Json::string("integer"))])),
                    ("camera", Json::obj(vec![("type", Json::string("string"))])),
                    ("quality", Json::obj(vec![("type", Json::string("integer"))])),
                    ("video", Json::obj(vec![("type", Json::string("boolean"))])),
                    ("audio", Json::obj(vec![("type", Json::string("boolean"))])),
                    ("usb", Json::obj(vec![("type", Json::string("boolean"))])),
                    ("boost", Json::obj(vec![("type", Json::string("integer"))])),
                ])),
            ])),
        ]),
        Json::obj(vec![
            ("name", Json::string("phonelink_stop")),
            ("description", Json::string("Stop streaming and release the camera/microphone.")),
            ("inputSchema", Json::obj(vec![("type", Json::string("object")), ("properties", Json::obj(vec![]))])),
        ]),
        Json::obj(vec![
            ("name", Json::string("phonelink_capture_frame")),
            ("description", Json::string("Return the latest camera frame as a base64 JPEG image for visual inspection by a multimodal model.")),
            ("inputSchema", Json::obj(vec![("type", Json::string("object")), ("properties", Json::obj(vec![]))])),
        ]),
        Json::obj(vec![
            ("name", Json::string("phonelink_set_camera")),
            ("description", Json::string("Switch camera (front / back / numeric index). Restarts the video stream if active.")),
            ("inputSchema", Json::obj(vec![
                ("type", Json::string("object")),
                ("properties", Json::obj(vec![("camera", Json::obj(vec![("type", Json::string("string"))]))])),
                ("required", Json::Arr(vec![Json::string("camera")])),
            ])),
        ]),
        Json::obj(vec![
            ("name", Json::string("phonelink_ctl")),
            ("description", Json::string("Send a CTL command on the active video socket (e.g. torch to toggle the phone flashlight).")),
            ("inputSchema", Json::obj(vec![
                ("type", Json::string("object")),
                ("properties", Json::obj(vec![("cmd", Json::obj(vec![("type", Json::string("string"))]))])),
                ("required", Json::Arr(vec![Json::string("cmd")])),
            ])),
        ]),
    ])
}

fn mcp_result(agent: &Arc<Agent>, name: &str, args: &Json) -> Json {
    match agent.dispatch(name, args) {
        Ok(Json::Obj(pairs)) if name == "phonelink_capture_frame" => {
            // Return an MCP image content block plus text metadata.
            let mut data = String::new();
            let mut width = 0;
            let mut height = 0;
            let mut seq = 0;
            let mut bytes = 0;
            for (k, v) in &pairs {
                match k.as_str() {
                    "base64" => if let Some(s) = v.as_str() { data = s.to_string(); },
                    "width" => if let Some(n) = v.as_f64() { width = n as u64; },
                    "height" => if let Some(n) = v.as_f64() { height = n as u64; },
                    "seq" => if let Some(n) = v.as_f64() { seq = n as u64; },
                    "bytes" => if let Some(n) = v.as_f64() { bytes = n as u64; },
                    _ => {}
                }
            }
            let text = format!("frame seq={} {}x{} {} bytes (image/jpeg)", seq, width, height, bytes);
            Json::obj(vec![
                ("content", Json::Arr(vec![
                    Json::obj(vec![
                        ("type", Json::string("image")),
                        ("data", Json::string(data)),
                        ("mimeType", Json::string("image/jpeg")),
                    ]),
                    Json::obj(vec![("type", Json::string("text")), ("text", Json::string(text))]),
                ])),
                ("isError", Json::boolean(false)),
            ])
        }
        Ok(val) => {
            let text = json_to_string(&val);
            Json::obj(vec![
                ("content", Json::Arr(vec![
                    Json::obj(vec![("type", Json::string("text")), ("text", Json::string(text))]),
                ])),
                ("isError", Json::boolean(false)),
            ])
        }
        Err(e) => Json::obj(vec![
            ("content", Json::Arr(vec![
                Json::obj(vec![("type", Json::string("text")), ("text", Json::string(e))]),
            ])),
            ("isError", Json::boolean(true)),
        ]),
    }
}

pub fn run_mcp(agent: Arc<Agent>) -> io::Result<()> {
    let mut out = take_stdout_for_mcp().ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "cannot duplicate stdout handle")
    })?;
    eprintln!("PhoneLink MCP server v{} (stdio)", env!("PHONELINK_VERSION"));
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let line = match line { Ok(l) => l, Err(_) => break };
        let line = line.trim();
        if line.is_empty() { continue; }
        let req = match parse_json(line) {
            Ok(j) => j,
            Err(e) => {
                let resp = Json::obj(vec![
                    ("jsonrpc", Json::string("2.0")),
                    ("id", Json::Null),
                    ("error", Json::obj(vec![("code", Json::num(-32700)), ("message", Json::string(e))])),
                ]);
                let _ = writeln!(out, "{}", json_to_string(&resp));
                let _ = out.flush();
                continue;
            }
        };
        let method = req.get("method").and_then(Json::as_str).unwrap_or("").to_string();
        let id = req.get("id").cloned().unwrap_or(Json::Null);
        // Notifications have no id and expect no response.
        if id.is_null() && method.starts_with("notifications/") { continue; }
        let result: Option<Json> = match method.as_str() {
            "initialize" => Some(Json::obj(vec![
                ("protocolVersion", Json::string("2024-11-05")),
                ("capabilities", Json::obj(vec![("tools", Json::obj(vec![]))])),
                ("serverInfo", Json::obj(vec![
                    ("name", Json::string("phonelink")),
                    ("version", Json::string(env!("PHONELINK_VERSION"))),
                ])),
            ])),
            "ping" => Some(Json::obj(vec![])),
            "tools/list" => Some(Json::obj(vec![("tools", tool_definitions())])),
            "tools/call" => {
                let name = req.get("params").and_then(|p| p.get("name"))
                    .and_then(Json::as_str).unwrap_or("").to_string();
                let args = req.get("params").and_then(|p| p.get("arguments"))
                    .cloned().unwrap_or(Json::Obj(vec![]));
                Some(mcp_result(&agent, &name, &args))
            }
            _ => None,
        };
        let resp = match result {
            Some(r) => Json::obj(vec![
                ("jsonrpc", Json::string("2.0")),
                ("id", id),
                ("result", r),
            ]),
            None => Json::obj(vec![
                ("jsonrpc", Json::string("2.0")),
                ("id", id),
                ("error", Json::obj(vec![
                    ("code", Json::num(-32601)),
                    ("message", Json::string(format!("method not found: {}", method))),
                ])),
            ]),
        };
        writeln!(out, "{}", json_to_string(&resp))?;
        out.flush()?;
    }
    agent.stop();
    Ok(())
}

// ---------------------------------------------------------------------------
// Local HTTP JSON API front-end
// ---------------------------------------------------------------------------

pub fn run_http(agent: Arc<Agent>, bind: &str) -> io::Result<()> {
    let listener = TcpListener::bind(bind)?;
    eprintln!("PhoneLink local API v{} listening on http://{}", env!("PHONELINK_VERSION"), bind);
    for stream in listener.incoming() {
        let stream = match stream { Ok(s) => s, Err(_) => continue };
        let a = agent.clone();
        std::thread::spawn(move || {
            let _ = handle_http(stream, &a);
        });
    }
    Ok(())
}

fn http_response(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: http://127.0.0.1\r\nConnection: close\r\n\r\n",
        status, ctype, body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn http_json(stream: &mut TcpStream, code: &str, v: &Json) -> io::Result<()> {
    http_response(stream, code, "application/json; charset=utf-8", json_to_string(v).as_bytes())
}

fn handle_http(mut stream: TcpStream, agent: &Arc<Agent>) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut content_len = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 { break; }
        if h == "\r\n" || h == "\n" { break; }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0).min(65536);
            }
        }
    }
    let mut body_bytes = vec![0u8; content_len];
    if content_len > 0 { reader.read_exact(&mut body_bytes)?; }
    let body_str = String::from_utf8_lossy(&body_bytes).to_string();
    let args = if body_str.trim().is_empty() {
        Json::Obj(vec![])
    } else {
        parse_json(&body_str).unwrap_or(Json::Obj(vec![]))
    };
    let route = path.split('?').next().unwrap_or("/");
    match (method.as_str(), route) {
        ("GET", "/" | "/tools") => {
            let help = Json::obj(vec![
                ("service", Json::string("PhoneLink local API")),
                ("version", Json::string(env!("PHONELINK_VERSION"))),
                ("endpoints", Json::Arr(vec![
                    Json::string("GET /status"),
                    Json::string("GET /frame.jpg"),
                    Json::string("GET /frame"),
                    Json::string("POST /start"),
                    Json::string("POST /stop"),
                    Json::string("POST /camera {\"camera\":\"front\"}"),
                    Json::string("POST /ctl {\"cmd\":\"torch\"}"),
                ])),
            ]);
            http_json(&mut stream, "200 OK", &help)
        }
        ("GET", "/status") => http_json(&mut stream, "200 OK", &agent.status_json()),
        ("GET", "/frame.jpg") => match agent.capture_frame_json() {
            Ok((jpeg, _)) => http_response(&mut stream, "200 OK", "image/jpeg", &jpeg),
            Err(e) => http_json(&mut stream, "503 Service Unavailable",
                &Json::obj(vec![("error", Json::string(e))])),
        },
        ("GET", "/frame") => match agent.capture_frame_json() {
            Ok((_, meta)) => http_json(&mut stream, "200 OK", &meta),
            Err(e) => http_json(&mut stream, "503 Service Unavailable",
                &Json::obj(vec![("error", Json::string(e))])),
        },
        ("POST", "/start") => match agent.dispatch("phonelink_start", &args) {
            Ok(v) => http_json(&mut stream, "200 OK", &v),
            Err(e) => http_json(&mut stream, "400 Bad Request",
                &Json::obj(vec![("error", Json::string(e))])),
        },
        ("POST", "/stop") => {
            agent.stop();
            http_json(&mut stream, "200 OK", &agent.status_json())
        }
        ("POST", "/camera") => match agent.dispatch("phonelink_set_camera", &args) {
            Ok(v) => http_json(&mut stream, "200 OK", &v),
            Err(e) => http_json(&mut stream, "400 Bad Request",
                &Json::obj(vec![("error", Json::string(e))])),
        },
        ("POST", "/ctl") => match agent.dispatch("phonelink_ctl", &args) {
            Ok(v) => http_json(&mut stream, "200 OK", &v),
            Err(e) => http_json(&mut stream, "400 Bad Request",
                &Json::obj(vec![("error", Json::string(e))])),
        },
        _ => http_json(&mut stream, "404 Not Found",
            &Json::obj(vec![("error", Json::string("unknown endpoint"))])),
    }
}
