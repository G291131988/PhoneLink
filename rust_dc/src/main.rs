//! PhoneLink: free local phone-camera client (Rust), using the installed virtual drivers.
//!
//! Video: CMD /v2/video.4/WxH -> 9B header + 4B len + MJPEG -> packed 24bpp -> virtual camera shm
//! Audio: CMD /v2/audio -> "-@v02" / "-@pcm" subframes -> PCM -> virtual microphone shm

mod agent;
mod audio;
mod protocol;
mod ui;
mod video;
mod winapi;

use std::env;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

struct Cli {
    host: String,
    port: u16,
    width: u16,
    height: u16,
    bgr: bool,
    boost: i32,
    rate: u32,
    video_only: bool,
    audio_only: bool,
    dry_run: bool,
    preview: Option<String>,
    wav: Option<String>,
    camera: Option<String>,
    usb: bool,
    quality: u16,
    mcp: bool,
    api: Option<String>,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            host: "192.168.0.101".into(),
            port: 4747,
            width: 640,
            height: 480,
            bgr: true,
            boost: 100,
            rate: 16_000,
            video_only: false,
            audio_only: false,
            dry_run: false,
            preview: None,
            wav: None,
            camera: None,
            usb: false,
            quality: 85,
            mcp: false,
            api: None,
        }
    }
}

fn parse_args() -> Result<Cli, String> {
    let mut c = Cli::default();
    let args: Vec<String> = env::args().collect();
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let next = |i: &mut usize| -> Result<String, String> {
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| format!("missing value for {}", a))
        };
        match a {
            "--host" => c.host = next(&mut i)?,
            "--port" => c.port = next(&mut i)?.parse().map_err(|_| "bad port".to_string())?,
            "--width" => c.width = next(&mut i)?.parse().map_err(|_| "bad width".to_string())?,
            "--height" => c.height = next(&mut i)?.parse().map_err(|_| "bad height".to_string())?,
            "--boost" => c.boost = next(&mut i)?.parse().map_err(|_| "bad boost".to_string())?,
            "--rate" => c.rate = next(&mut i)?.parse().map_err(|_| "bad rate".to_string())?,
            "--preview" => c.preview = Some(next(&mut i)?),
            "--wav" => c.wav = Some(next(&mut i)?),
            "--camera" => c.camera = Some(next(&mut i)?),
            "--usb" => c.usb = true,
            "--quality" => c.quality = next(&mut i)?.parse().unwrap_or(85),
            "--rgb" => c.bgr = false,
            "--bgr" => c.bgr = true,
            "--video-only" => c.video_only = true,
            "--audio-only" => c.audio_only = true,
            "--dry-run" => c.dry_run = true,
            "--mcp" => c.mcp = true,
            "--api" => {
                let mut addr = "127.0.0.1:4748".to_string();
                if let Some(next) = args.get(i + 1) {
                    if !next.starts_with("--") {
                        addr = next.clone();
                        i += 1;
                    }
                }
                c.api = Some(addr);
            }
            "-h" | "--help" => {
                println!(
                    "PhoneLink [options]\n\
                     \x20 --host IP         phone IP (default 192.168.0.101)\n\
                     \x20 --port N          phone port (default 4747)\n\
                     \x20 --width N         video width (default 640)\n\
                     \x20 --height N        video height (default 480)\n\
                     \x20 --camera CAM    back (default) / front / camera index 0..N\n\
                     \x20 --usb             connect over USB (adb forward)\n\
                     \x20 --quality N     phone-side JPEG quality 30-95 (default 85)\n\
                     \x20 --bgr | --rgb     shared-memory channel order (default bgr)\n\
                     \x20 --boost N         audio boost percent (default 100)\n\
                     \x20 --rate N          Speex rate 8000/16000/32000 (default 16000)\n\
                     \x20 --video-only      only video stream\n\
                     \x20 --audio-only      only audio stream\n\
                     \x20 --dry-run         decode only, do not write shared memory\n\
                     \x20 --preview PATH    save first video frame as BMP\n\
                     \x20 --wav PATH        save first audio packet as WAV\n\
                     \x20 --mcp             MCP server over stdio (for AI agents)\n\
                     \x20 --api [ADDR]      local HTTP JSON API (default 127.0.0.1:4748)\n\
                     \x20 Press Enter or Ctrl+C to stop (CLI mode)."
                );
                std::process::exit(0);
            }
            _ => return Err(format!("unknown option: {}", a)),
        }
        i += 1;
    }
    Ok(c)
}


/// Set up adb port forwarding for USB mode. Uses the adb.exe bundled beside
/// phonelink.exe first (so a fresh PC needs zero pre-installed adb), then PATH,
/// then a sibling adb/ folder in the current working directory.
pub fn adb_forward(local_port: u16) -> Result<(), String> {
    let exe_dir = env::current_exe().ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    let mut bundled = exe_dir.clone();
    bundled.push("adb");
    bundled.push("adb.exe");
    let mut cwd_adb = std::env::current_dir().unwrap_or_default();
    cwd_adb.push("adb");
    cwd_adb.push("adb.exe");
    let candidates = [
        bundled.to_string_lossy().into_owned(),
        "adb".to_string(),
        cwd_adb.to_string_lossy().into_owned(),
    ];
    let local = format!("tcp:{}", local_port);
    let mut errs: Vec<String> = Vec::new();
    let mut restart_adb: Option<String> = None;
    // A stale adb daemon (exit code 5 / unauthorized) is common after switching
    // WiFi -> USB: restart the adb server and retry with a short settle delay.
    for attempt in 0..3 {
        if attempt == 1 {
            if let Some(ref adb) = restart_adb {
                let _ = std::process::Command::new(adb).args(["kill-server"]).output();
                let _ = std::process::Command::new(adb).args(["start-server"]).output();
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        } else if attempt == 2 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        for a in candidates.iter() {
            let out = std::process::Command::new(a)
                .args(["forward", &local, "tcp:4747"])
                .output();
            match out {
                Ok(o) if o.status.success() => return Ok(()),
                Ok(o) => {
                    let msg = format!("{}: status={} out=[{}] err=[{}]", a, o.status,
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim());
                    ui::dbg_log(&format!("[adb_forward] attempt={} {}", attempt, msg));
                    errs.push(msg);
                    if restart_adb.is_none() { restart_adb = Some(a.clone()); }
                }
                Err(e) => { errs.push(format!("{}: {}", a, e)); }
            }
        }
    }
    let joined = errs.join(" | ");
    let low = joined.to_ascii_lowercase();
    if low.contains("unauthorized") || joined.contains("exit code: 5") {
        return Err("USB debugging not authorized / USB 调试未授权：请在手机上点“允许 USB 调试”并重新插拔 USB".to_string());
    }
    Err(format!("adb forward failed ({})", joined))
}

extern "system" {
    fn FreeConsole() -> i32;
}

fn main() {
    // No arguments -> GUI mode; any argument -> CLI / agent mode.
    if env::args().count() <= 1 {
        // GUI mode: drop the console window (double-click shows a black box)
        unsafe { FreeConsole(); }
        ui::run_gui();
        return;
    }
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            std::process::exit(2);
        }
    };
    let a = agent::Agent::new();
    {
        let mut ac = a.cfg.lock().unwrap();
        ac.host = cfg.host.clone();
        ac.port = cfg.port;
        ac.width = cfg.width;
        ac.height = cfg.height;
        ac.camera = cfg.camera.clone();
        ac.quality = cfg.quality;
        ac.bgr = cfg.bgr;
        ac.boost = cfg.boost;
        ac.rate = cfg.rate;
        ac.video = !cfg.audio_only;
        ac.audio = !cfg.video_only;
        ac.usb = cfg.usb;
        ac.dry_run = cfg.dry_run;
    }
    if cfg.mcp {
        if let Err(e) = agent::run_mcp(a) {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        return;
    }
    if let Some(ref bind) = cfg.api {
        if let Err(e) = agent::run_http(a, bind) {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        return;
    }
    let mut host = cfg.host.clone();
    if cfg.usb {
        if let Err(e) = adb_forward(cfg.port) {
            eprintln!("error: {}", e);
            std::process::exit(2);
        }
        println!("[usb] adb forward tcp:{} -> tcp:4747, connecting 127.0.0.1", cfg.port);
        host = "127.0.0.1".to_string();
    }
    println!(
        "PhoneLink {} | {}:{} | {}x{} | {} | boost={} | dry_run={}",
        env!("PHONELINK_VERSION"),
        host, cfg.port, cfg.width, cfg.height,
        if cfg.bgr { "BGR24" } else { "RGB24" }, cfg.boost, cfg.dry_run
    );

    let stop = Arc::new(AtomicBool::new(false));
    let stop_in = stop.clone();
    std::thread::spawn(move || {
        let mut s = String::new();
        loop {
            match io::stdin().read_line(&mut s) {
                Ok(0) => return, // EOF (e.g. non-interactive stdin): keep running
                Ok(_) => {
                    stop_in.store(true, Ordering::Relaxed);
                    return;
                }
                Err(_) => return,
            }
        }
    });

    let mut handles = Vec::new();
    if !cfg.audio_only {
        let vcfg = video::VideoConfig {
            host: host.clone(),
            port: cfg.port,
            width: cfg.width,
            height: cfg.height,
            bgr: cfg.bgr,
            camera: cfg.camera.clone(),
            quality: cfg.quality,
            ctl_slot: None,
            dry_run: cfg.dry_run,
            preview_path: cfg.preview.clone(),
            preview_slot: None,
            status_slot: None,
        };
        let s = stop.clone();
        handles.push(std::thread::spawn(move || {
            if let Err(e) = video::run(vcfg, s) {
                eprintln!("[video] fatal: {}", e);
            }
        }));
    }
    if !cfg.video_only {
        let acfg = audio::AudioConfig {
            host: host.clone(),
            port: cfg.port,
            boost: cfg.boost,
            rate: cfg.rate,
            dry_run: cfg.dry_run,
            wav_path: cfg.wav.clone(),
            status_slot: None,
        };
        let s = stop.clone();
        handles.push(std::thread::spawn(move || {
            if let Err(e) = audio::run(acfg, s) {
                eprintln!("[audio] fatal: {}", e);
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    println!("PhoneLink stopped.");
}
