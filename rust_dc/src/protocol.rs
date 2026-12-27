//! DroidCam TCP wire protocol (verified against DroidCamApp 6.5.3 + live phone).

use std::io::{self, Read, Write};
use std::net::TcpStream;

pub const VIDEO_MAGIC_MASK: u32 = 0xe8f5;
pub const AUDIO_SUBFRAME_SIZE: usize = 70;
pub const AUDIO_HEADER_SPEEX: &[u8; 5] = b"-@v02";
/// droidcam-rs extension: raw 16kHz mono s16le PCM subframes (our own Android app).
pub const AUDIO_HEADER_PCM: &[u8; 5] = b"-@pcm";
pub const PCM_SUBFRAME_SIZE: usize = 640; // 320 samples * 2 bytes = 20 ms @ 16 kHz

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioMode {
    Speex,
    Pcm,
}

pub fn cmd_video(width: u16, height: u16, camera: Option<&str>, quality: Option<u16>) -> String {
    let mut params = Vec::new();
    if let Some(c) = camera {
        params.push(format!("cam={}", c));
    }
    if let Some(q) = quality {
        params.push(format!("q={}", q));
    }
    if params.is_empty() {
        format!("CMD /v2/video.4/{}x{}", width, height)
    } else {
        format!("CMD /v2/video.4/{}x{}?{}", width, height, params.join("&"))
    }
}

pub fn cmd_audio() -> &'static str {
    "CMD /v2/audio"
}

pub fn cmd_stop() -> &'static str {
    "CMD /v1/stop"
}

pub fn send_cmd(stream: &mut TcpStream, cmd: &str) -> io::Result<()> {
    stream.write_all(cmd.as_bytes())?;
    stream.flush()
}

pub fn read_exact(stream: &mut TcpStream, buf: &mut [u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let n = stream.read(&mut buf[off..])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stream closed"));
        }
        off += n;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct VideoFrameHeader {
    pub width: u16,
    pub height: u16,
    pub format: u8,
    pub magic: u32,
    pub frame_type: u8,
}

/// Stateful video frame reader.
/// On a fresh TCP connection the phone sends a single 9-byte stream header
/// (width u16 BE, height u16 BE, format u8, magic u32 LE) followed by frames of
/// `[4-byte payload_len LE][JPEG payload]`. Subsequent frames have NO 9-byte header.
pub struct VideoStream {
    pub header: Option<VideoFrameHeader>,
}

impl VideoStream {
    pub fn new() -> Self { Self { header: None } }

    pub fn read_frame(&mut self, stream: &mut TcpStream) -> io::Result<(VideoFrameHeader, Vec<u8>)> {
        if self.header.is_none() {
            let mut h = [0u8; 9];
            read_exact(stream, &mut h)?;
            if &h[0..4] == b"HTTP" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "phone returned HTTP error response (check resolution/codec)",
                ));
            }
            let width = u16::from_be_bytes([h[0], h[1]]);
            let height = u16::from_be_bytes([h[2], h[3]]);
            let format = h[4];
            let magic = u32::from_le_bytes([h[5], h[6], h[7], h[8]]);
            if (magic & VIDEO_MAGIC_MASK) != VIDEO_MAGIC_MASK {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Invalid data stream! magic={:#010x}", magic),
                ));
            }
            let frame_type = if (magic & 0xffff0000) == 0xd0b50000 { 1 } else { 0 };
            self.header = Some(VideoFrameHeader { width, height, format, magic, frame_type });
        }
        let hdr = self.header.unwrap();
        let mut len_buf = [0u8; 4];
        read_exact(stream, &mut len_buf)?;
        let payload_len = u32::from_le_bytes(len_buf);
        if payload_len == 0 || payload_len > 8 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("implausible JPEG payload length {}", payload_len),
            ));
        }
        let mut payload = vec![0u8; payload_len as usize];
        read_exact(stream, &mut payload)?;
        if !payload.starts_with(&[0xff, 0xd8]) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("JPEG SOI missing, first bytes {:02x?}", &payload[..payload.len().min(8)]),
            ));
        }
        Ok((hdr, payload))
    }
}

/// Stateful audio frame reader.
/// On a fresh TCP connection the phone sends a single 6-byte header identifying
/// the codec ("-@v02" Speex or "-@pc16" raw PCM, our extension) + subframes u8.
/// Thereafter it streams continuous blocks of `subframes * frame_size` bytes.
pub struct AudioStream {
    pub subframes: u8,
    pub mode: AudioMode,
}

impl AudioStream {
    pub fn new() -> Self { Self { subframes: 0, mode: AudioMode::Speex } }

    fn frame_size(&self) -> usize {
        match self.mode {
            AudioMode::Speex => AUDIO_SUBFRAME_SIZE,
            AudioMode::Pcm => PCM_SUBFRAME_SIZE,
        }
    }

    pub fn read_packet(&mut self, stream: &mut TcpStream) -> io::Result<Vec<u8>> {
        if self.subframes == 0 {
            let mut h = [0u8; 6];
            read_exact(stream, &mut h)?;
            if &h[0..5] == AUDIO_HEADER_SPEEX {
                self.mode = AudioMode::Speex;
            } else if &h[0..5] == AUDIO_HEADER_PCM {
                self.mode = AudioMode::Pcm;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected audio header {:02x?}", &h[0..5]),
                ));
            }
            self.subframes = h[5].max(1);
            println!(
                "[audio] stream header: {:?}, mode={:?}, subframes={}",
                &h[0..5], self.mode, self.subframes
            );
        }
        let total = self.subframes as usize * self.frame_size();
        let mut payload = vec![0u8; total];
        read_exact(stream, &mut payload)?;
        Ok(payload)
    }
}
