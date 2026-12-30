//! Audio pipeline: TCP "-@v02" Speex / "-@pcm" raw PCM -> 16 kHz mono s16le -> virtual microphone shm.

use crate::protocol::{cmd_audio, send_cmd, AudioMode, AudioStream};
use crate::winapi::AudioIpc;
use oxideav_speex::SpeexStreamDecoder;
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct AudioConfig {
    pub host: String,
    pub port: u16,
    pub rate: u32,
    pub boost: i32,
    pub dry_run: bool,
    pub wav_path: Option<String>,
    pub status_slot: Option<Arc<Mutex<String>>>,
}

fn connect(cfg: &AudioConfig) -> io::Result<TcpStream> {
    let s = TcpStream::connect((cfg.host.as_str(), cfg.port))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    send_cmd(&mut s.try_clone()?, cmd_audio())?;
    Ok(s)
}

fn save_wav(path: &str, samples: &[i16], rate: u32) -> io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 2).to_le_bytes())?; // rate * 1ch * 16bit
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    for s in samples {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()
}

pub fn run(cfg: AudioConfig, stop: Arc<AtomicBool>) -> io::Result<()> {
    let mut ipc = if cfg.dry_run {
        println!("[audio] DRY-RUN: no shared memory writes");
        None
    } else {
        println!("[audio] opening DroidCam_vad_mmap");
        Some(AudioIpc::open()?)
    };
    while !stop.load(Ordering::Relaxed) {
        let mut stream = match connect(&cfg) {
            Ok(s) => {
                let line = format!("[audio] connected {}:{}", cfg.host, cfg.port);
                println!("{}", line);
                if let Some(ref st) = cfg.status_slot {
                    *st.lock().unwrap() = line;
                }
                s
            }
            Err(e) => {
                eprintln!("[audio] connect failed: {}; retry in 1s", e);
                if stop.load(Ordering::Relaxed) { break; }
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };

        let _ = run_connected(stream, &cfg, &stop, &mut ipc);
        if !stop.load(Ordering::Relaxed) {
            eprintln!("[audio] stream ended, reconnect in 1s");
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

/// One audio session over an already-connected socket (WiFi Server mode).
pub fn run_connected(
    mut stream: TcpStream,
    cfg: &AudioConfig,
    stop: &Arc<AtomicBool>,
    ipc: &mut Option<AudioIpc>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut decoder = SpeexStreamDecoder::for_sample_rate(cfg.rate)
        .unwrap_or_else(|e| panic!("unsupported Speex rate {}: {:?}", cfg.rate, e));
    let mut packets: u64 = 0;
    let mut pcm_samples: u64 = 0;
    let mut last_report = Instant::now();
    let mut wav_saved = false;
    let mut first_logged = false;

    let mut astream = AudioStream::new();
    loop {
            if stop.load(Ordering::Relaxed) { break; }
            let payload = match astream.read_packet(&mut stream) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[audio] packet error: {}", e);
                    break;
                }
            };
            let subframes = astream.subframes;
            let wav_rate;
            let mut all_pcm: Vec<i16>;
            match astream.mode {
                AudioMode::Pcm => {
                    // Raw 16 kHz mono s16le straight from our own Android app.
                    all_pcm = payload
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    wav_rate = 16_000;
                }
                AudioMode::Speex => {
                    let mut pcm = Vec::new();
                    for chunk in payload.chunks_exact(70) {
                        match decoder.decode_packet_pcm_i16(chunk) {
                            Ok(p) => pcm.extend_from_slice(&p),
                            Err(e) => eprintln!("[audio] speex decode error: {}", e),
                        }
                    }
                    all_pcm = pcm;
                    wav_rate = cfg.rate;
                }
            }
            if all_pcm.is_empty() {
                continue;
            }

            // Audio Boost, matching original: s + s * boost / 100
            if cfg.boost != 100 {
                for s in &mut all_pcm {
                    let v = *s as i64 + (*s as i64 * cfg.boost as i64) / 100;
                    *s = v.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                }
            }

            if !first_logged {
                println!(
                    "[audio] first packet: mode={:?} subframes={} bytes={} samples={}",
                    astream.mode, subframes, payload.len(), all_pcm.len()
                );
                first_logged = true;
            }

            if !wav_saved {
                if let Some(ref p) = cfg.wav_path {
                    if let Err(e) = save_wav(p, &all_pcm, wav_rate) {
                        eprintln!("[audio] wav save error: {}", e);
                    } else {
                        println!("[audio] saved preview WAV -> {}", p);
                    }
                }
                wav_saved = true;
            }

            if let Some(ref mut ipc) = ipc {
                // Split decoded PCM into 160-sample (320-byte) frames for the ring buffer.
                let mut frames: Vec<[u8; AudioIpc::PCM_FRAME_SIZE]> = Vec::new();
                for pcm_chunk in all_pcm.chunks(320) {
                    let mut frame = [0u8; AudioIpc::PCM_FRAME_SIZE];
                    for (i, s) in pcm_chunk.iter().enumerate() {
                        if i * 2 + 2 <= frame.len() {
                            frame[i * 2..i * 2 + 2].copy_from_slice(&s.to_le_bytes());
                        }
                    }
                    frames.push(frame);
                }
                ipc.publish_pcm(&frames, subframes);
            }

            packets += 1;
            pcm_samples += all_pcm.len() as u64;
            if last_report.elapsed() >= Duration::from_secs(2) {
                let secs = last_report.elapsed().as_secs_f64();
                let line = format!(
                    "[audio] {:.1} packets/s, {:.0} samples/s, mode={:?}, last {} samples",
                    packets as f64 / secs, pcm_samples as f64 / secs, astream.mode, all_pcm.len()
                );
                println!("{}", line);
                if let Some(ref s) = cfg.status_slot {
                    *s.lock().unwrap() = line;
                }
                packets = 0;
                pcm_samples = 0;
                last_report = Instant::now();
            }
        }
    let _ = send_cmd(&mut stream, crate::protocol::cmd_stop());
    Ok(())
}
