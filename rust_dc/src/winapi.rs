//! Minimal Win32 wrappers for the named shared memory / events used by DroidCam.
//! No external crates: direct FFI to kernel32.dll.

use std::ffi::CString;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

const INVALID_HANDLE_VALUE: RawHandle = usize::MAX as RawHandle;
const PAGE_READWRITE: u32 = 0x04;
const FILE_MAP_ALL_ACCESS: u32 = 0x000F001F;
const WAIT_OBJECT_0: u32 = 0x00000000;
const WAIT_TIMEOUT: u32 = 0x00000102;

extern "system" {
    fn CreateFileMappingA(
        hFile: RawHandle,
        lpFileMappingAttributes: *const u8,
        flProtect: u32,
        dwMaximumSizeHigh: u32,
        dwMaximumSizeLow: u32,
        lpName: *const i8,
    ) -> RawHandle;
    fn OpenFileMappingA(dwDesiredAccess: u32, bInheritHandle: i32, lpName: *const i8) -> RawHandle;
    fn MapViewOfFile(
        hFileMappingObject: RawHandle,
        dwDesiredAccess: u32,
        dwFileOffsetHigh: u32,
        dwFileOffsetLow: u32,
        dwNumberOfBytesToMap: usize,
    ) -> *mut u8;
    fn UnmapViewOfFile(lpBaseAddress: *const u8) -> i32;
    fn CreateEventA(
        lpEventAttributes: *const u8,
        bManualReset: i32,
        bInitialState: i32,
        lpName: *const i8,
    ) -> RawHandle;
    fn OpenEventA(dwDesiredAccess: u32, bInheritHandle: i32, lpName: *const i8) -> RawHandle;
    fn ResetEvent(hEvent: RawHandle) -> i32;
    fn SetEvent(hEvent: RawHandle) -> i32;
    fn WaitForSingleObject(hHandle: RawHandle, dwMilliseconds: u32) -> u32;
    fn CloseHandle(hObject: RawHandle) -> i32;
    fn GetLastError() -> u32;
}

fn last_err() -> io::Error {
    io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
}

fn check_handle(h: RawHandle) -> io::Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(last_err())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }
}

/// A named file mapping plus its mapped view.
pub struct SharedMemory {
    _handle: OwnedHandle,
    ptr: *mut u8,
    len: usize,
}

impl SharedMemory {
    pub fn create_or_open(name: &str, size: usize) -> io::Result<Self> {
        let cname = CString::new(name).unwrap();
        let h = unsafe {
            CreateFileMappingA(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                size as u32,
                cname.as_ptr(),
            )
        };
        let handle = if h.is_null() {
            let h2 = unsafe { OpenFileMappingA(FILE_MAP_ALL_ACCESS, 0, cname.as_ptr()) };
            check_handle(h2)?
        } else {
            check_handle(h)?
        };
        let ptr = unsafe { MapViewOfFile(handle.as_raw_handle(), FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if ptr.is_null() {
            return Err(last_err());
        }
        Ok(Self { _handle: handle, ptr, len: size })
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(self.ptr) };
    }
}

/// A Win32 event object (manual reset, initially signaled, like DroidCam's).
pub struct WinEvent {
    handle: OwnedHandle,
}

impl WinEvent {
    pub fn create_or_open(name: &str) -> io::Result<Self> {
        let cname = CString::new(name).unwrap();
        let h = unsafe { CreateEventA(std::ptr::null(), 1, 1, cname.as_ptr()) };
        let handle = if h.is_null() {
            let h2 = unsafe { OpenEventA(0x001F0003, 0, cname.as_ptr()) };
            check_handle(h2)?
        } else {
            check_handle(h)?
        };
        Ok(Self { handle })
    }

    pub fn reset(&self) {
        unsafe { ResetEvent(self.handle.as_raw_handle()) };
    }

    pub fn set(&self) {
        unsafe { SetEvent(self.handle.as_raw_handle()) };
    }

    /// Returns true if signaled, false on timeout.
    pub fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), ms) == WAIT_OBJECT_0 }
    }

    /// Wait, ignoring timeout (matches DroidCam's best-effort 5ms wait).
    pub fn wait_best_effort(&self, ms: u32) {
        let r = unsafe { WaitForSingleObject(self.handle.as_raw_handle(), ms) };
        if r != WAIT_OBJECT_0 && r != WAIT_TIMEOUT {
            // Abandoned or failed: continue, same as original client.
        }
    }
}

/// Video IPC bundle matching FUN_00433d10.
pub struct VideoIpc {
    pub write_evt: WinEvent,
    pub src2_evt: WinEvent,
    pub src3_evt: WinEvent,
    pub shm: SharedMemory,
}

impl VideoIpc {
    pub const MAP_SIZE: usize = 0x5eec00; // 6,225,408 bytes = 1920x1080x3
    pub const MAP_NAME: &'static str = "DroidCam_vcd_mmap";

    pub fn open() -> io::Result<Self> {
        Ok(Self {
            write_evt: WinEvent::create_or_open("Global\\DroidCam_vcd_write")?,
            src2_evt: WinEvent::create_or_open("Global\\DroidCam_vcd_src2")?,
            src3_evt: WinEvent::create_or_open("Global\\DroidCam_vcd_src3")?,
            shm: SharedMemory::create_or_open(Self::MAP_NAME, Self::MAP_SIZE)?,
        })
    }

    /// Publish one packed 3-byte-per-pixel frame (BGR24 or RGB24).
    pub fn publish_frame(&mut self, frame: &[u8]) {
        self.write_evt.reset();
        self.src2_evt.wait_best_effort(5);
        self.src3_evt.wait_best_effort(5);
        let dst = self.shm.as_mut_slice();
        let n = frame.len().min(dst.len());
        dst[..n].copy_from_slice(&frame[..n]);
        self.write_evt.set();
    }
}

/// Audio IPC bundle matching FUN_004304f0.
pub struct AudioIpc {
    pub shm: SharedMemory,
}

impl AudioIpc {
    pub const MAP_SIZE: usize = 0x2000; // 8192 bytes
    pub const MAP_NAME: &'static str = "DroidCam_vad_mmap";
    pub const SLOT_SIZE: usize = 0x280; // 640 bytes = 320 i16 samples (20 ms @ 16kHz Speex WB)
    pub const PCM_FRAME_SIZE: usize = 0x280; // 640 bytes per 20ms frame

    pub fn open() -> io::Result<Self> {
        Ok(Self { shm: SharedMemory::create_or_open(Self::MAP_NAME, Self::MAP_SIZE)? })
    }

    /// Write one or more 20ms PCM frames into the ring buffer.
    /// Original layout: base[0..4] header, slots from offset 4, base[1] = frame count.
    pub fn publish_pcm(&mut self, pcm_frames: &[[u8; Self::PCM_FRAME_SIZE]], subframes: u8) {
        let buf = self.shm.as_mut_slice();
        let n = pcm_frames.len();
        if n == 0 {
            return;
        }
        // Original writes backwards from base + 4 + subframes * 0x280.
        let slots = (Self::MAP_SIZE - 4) / Self::SLOT_SIZE;
        let slot_start = (subframes as usize).min(slots);
        for (i, frame) in pcm_frames.iter().enumerate() {
            if i >= slot_start {
                break;
            }
            let off = 4 + (slot_start - 1 - i) * Self::SLOT_SIZE;
            if off + Self::PCM_FRAME_SIZE <= buf.len() {
                buf[off..off + Self::PCM_FRAME_SIZE].copy_from_slice(frame);
            }
        }
        buf[1] = subframes;
    }
}

// The shared-memory mappings are process-wide (created via CreateFileMappingW
// + MapViewOfFile); moving the handles/views between our worker threads is
// sound, so opt the IPC types into Send.
unsafe impl Send for SharedMemory {}
unsafe impl Send for VideoIpc {}
unsafe impl Send for AudioIpc {}
