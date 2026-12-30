//! Video pipeline: TCP MJPEG -> JPEG decode -> packed 24-bit RGB/BGR -> virtual camera shm.

use crate::protocol::{cmd_video, send_cmd, VideoStream};
use crate::winapi::VideoIpc;
use jpeg_decoder::{Decoder, PixelFormat};
use std::io::{self, Cursor, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Latest decoded frame for GUI preview / snapshot. `data` is packed 24-bit,
/// channel order given by `bgr` (GDI wants BGR). Shared as Arc so the GUI can
/// grab a pointer cheaply instead of deep-copying a 3 MB frame under the lock.
#[derive(Clone)]
pub struct PreviewFrame {
    pub w: u32,
    pub h: u32,
    pub seq: u64,
    pub bgr: bool,
    pub data: Vec<u8>,
    /// Original JPEG bytes of this frame, for lossless snapshot saving.
    pub jpeg: Vec<u8>,
}

pub type PreviewSlot = Arc<Mutex<Option<Arc<PreviewFrame>>>>;
pub type StatusSlot = Arc<Mutex<String>>;
/// Live video socket clone, so the GUI can send camera control commands.
pub type CtlSlot = Arc<Mutex<Option<TcpStream>>>;

#[derive(Clone)]
pub struct VideoConfig {
    pub host: String,
    pub port: u16,
    pub width: u16,
    pub height: u16,
    pub bgr: bool,
    pub camera: Option<String>,
    pub quality: u16,
    pub dry_run: bool,
    pub preview_path: Option<String>,
    pub preview_slot: Option<PreviewSlot>,
    pub status_slot: Option<StatusSlot>,
    pub ctl_slot: Option<CtlSlot>,
}

/// Send a "CTL <cmd>" line on the live video connection.
pub fn ctl_send(slot: &CtlSlot, cmd: &str) -> io::Result<()> {
    let g = slot.lock().unwrap();
    let s = g.as_ref().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotConnected, "no active video session")
    })?;
    let mut s = s.try_clone()?;
    s.write_all(format!("CTL {}\n", cmd).as_bytes())?;
    s.flush()
}

fn connect(cfg: &VideoConfig) -> io::Result<TcpStream> {
    let s = TcpStream::connect((cfg.host.as_str(), cfg.port))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    send_cmd(&mut s.try_clone()?, &cmd_video(cfg.width, cfg.height, cfg.camera.as_deref(), Some(cfg.quality)))?;
    Ok(s)
}

pub fn save_bmp(path: &str, rgb: &[u8], w: u32, h: u32) -> io::Result<()> {
    // 24-bit bottom-up BMP, input is top-down RGB24.
    let stride = ((w * 3 + 3) / 4) * 4;
    let img_size = stride * h;
    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"BM")?;
    f.write_all(&(54 + img_size).to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&w.to_le_bytes())?;
    f.write_all(&h.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&24u16.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&img_size.to_le_bytes())?;
    f.write_all(&2835i32.to_le_bytes())?;
    f.write_all(&2835i32.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    let pad = vec![0u8; (stride - w * 3) as usize];
    for y in (0..h).rev() {
        let row = &rgb[(y * w * 3) as usize..((y + 1) * w * 3) as usize];
        let bgr_row: Vec<u8> = row.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0]]).collect();
        f.write_all(&bgr_row)?;
        f.write_all(&pad)?;
    }
    f.flush()
}

pub fn run(cfg: VideoConfig, stop: Arc<AtomicBool>) -> io::Result<()> {
    let mut ipc = if cfg.dry_run {
        println!("[video] DRY-RUN: no shared memory writes");
        None
    } else {
        println!("[video] opening DroidCam_vcd_mmap + Global\\DroidCam_vcd_* events");
        Some(VideoIpc::open()?)
    };

    while !stop.load(Ordering::Relaxed) {
        let mut stream = match connect(&cfg) {
            Ok(s) => {
                let line = format!("[video] connected {}:{}", cfg.host, cfg.port);
                println!("{}", line);
                if let Some(ref st) = cfg.status_slot {
                    *st.lock().unwrap() = line;
                }
                s
            }
            Err(e) => {
                eprintln!("[video] connect failed: {}; retry in 1s", e);
                if stop.load(Ordering::Relaxed) { break; }
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };

        let _ = run_connected(stream, &cfg, &stop, &mut ipc);
        if !stop.load(Ordering::Relaxed) {
            eprintln!("[video] stream ended, reconnect in 1s");
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

/// One video session over an already-connected socket. Used by the WiFi
/// Server mode (phone dials us) and by the reconnect loop in [`run`].
pub fn run_connected(
    mut stream: TcpStream,
    cfg: &VideoConfig,
    stop: &Arc<AtomicBool>,
    ipc: &mut Option<VideoIpc>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    // Expose the live socket so the GUI can send camera control commands.
    if let Some(ref slot) = cfg.ctl_slot {
        match stream.try_clone() {
            Ok(c) => { *slot.lock().unwrap() = Some(c); }
            Err(e) => { eprintln!("[video] ctl clone failed: {}", e); }
        }
    }
    let mut preview_saved = false;
    let mut frames: u64 = 0;
    let mut bytes: u64 = 0;
    let mut seq: u64 = 0;
    let mut last_report = Instant::now();
    let mut first_header_logged = false;

    let mut vstream = VideoStream::new();
    loop {
            if stop.load(Ordering::Relaxed) { break; }
            let (hdr, jpeg) = match vstream.read_frame(&mut stream) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[video] frame read error: {}", e);
                    break;
                }
            };
            if !first_header_logged {
                println!(
                    "[video] stream header: {}x{} fmt={:#04x} magic={:#010x} type={}",
                    hdr.width, hdr.height, hdr.format, hdr.magic, hdr.frame_type
                );
                first_header_logged = true;
            }
            let mut dec = Decoder::new(Cursor::new(&jpeg));
            let mut pixels = match dec.decode() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[video] jpeg decode error: {}", e);
                    continue;
                }
            };
            let info = match dec.info() {
                Some(i) => i,
                None => continue,
            };
            let w = info.width as usize;
            let h = info.height as usize;
            let expected = match info.pixel_format {
                PixelFormat::RGB24 => w * h * 3,
                PixelFormat::CMYK32 => w * h * 4,
                PixelFormat::L8 => w * h,
                PixelFormat::L16 => w * h * 2,
            };
            if info.pixel_format != PixelFormat::RGB24 || pixels.len() < expected {
                eprintln!("[video] unsupported JPEG pixel format {:?}", info.pixel_format);
                continue;
            }
            drop(dec);

            // Pack 3 bytes per pixel tightly for the shared-memory frame buffer.
            // In-place RGB->BGR swap (the old per-pixel extend_from_slice loop
            // cost ~15 ms/frame at 1080p).
            if cfg.bgr {
                for px in pixels[..expected].chunks_exact_mut(3) {
                    px.swap(0, 2);
                }
            }
            pixels.truncate(expected);

            if !preview_saved {
                if let Some(ref p) = cfg.preview_path {
                    // Always save visual RGB for color verification.
                    let mut visual = Vec::with_capacity(w * h * 3);
                    for px in pixels.chunks_exact(3) {
                        if cfg.bgr {
                            visual.extend_from_slice(&[px[2], px[1], px[0]]);
                        } else {
                            visual.extend_from_slice(&px[..3]);
                        }
                    }
                    if let Err(e) = save_bmp(p, &visual, w as u32, h as u32) {
                        eprintln!("[video] preview save error: {}", e);
                    } else {
                        println!("[video] saved preview BMP -> {}", p);
                    }
                }
                preview_saved = true;
            }

            if let Some(ref mut ipc) = ipc {
                ipc.publish_frame(&pixels);
            }

            let frame_len = jpeg.len();
            if let Some(ref slot) = cfg.preview_slot {
                seq += 1;
                // Move the buffers in (zero deep copies under the lock).
                *slot.lock().unwrap() = Some(Arc::new(PreviewFrame {
                    w: w as u32,
                    h: h as u32,
                    seq,
                    bgr: cfg.bgr,
                    data: pixels,
                    jpeg,
                }));
            }

            frames += 1;
            bytes += frame_len as u64;
            if last_report.elapsed() >= Duration::from_secs(2) {
                let secs = last_report.elapsed().as_secs_f64();
                let line = format!(
                    "[video] {:.1} fps, {} frames, {:.1} KB/s, last {}x{}",
                    frames as f64 / secs, frames, bytes as f64 / secs / 1024.0, w, h
                );
                println!("{}", line);
                if let Some(ref st) = cfg.status_slot {
                    *st.lock().unwrap() = line;
                }
                frames = 0;
                bytes = 0;
                last_report = Instant::now();
            }
        }
    // Graceful stop; release the control slot.
    let _ = send_cmd(&mut stream, crate::protocol::cmd_stop());
    if let Some(ref slot) = cfg.ctl_slot {
        *slot.lock().unwrap() = None;
    }
    Ok(())
}
