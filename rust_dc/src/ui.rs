//! Win32 GUI mimicking the original DroidCam Client look.
//! Pure FFI (user32/gdi32) - no GUI crates, keeps the binary self-contained.
//!
//! Layout:
//!   main window: title bar, "PhoneLink" header, video preview area,
//!                "Controls" row (Snapshot / Stop), status bar.
//!   Connect dialog (owned popup): WiFi/USB/Wireless radios, Device IP + Port
//!                edits, Video/Audio checkboxes, Start button.
//!
//! Bilingual UI (EN/中文) and light/dark theme, both persisted in phonelink.ini.

#![allow(non_snake_case, non_camel_case_types, dead_code, overflowing_literals)]

use crate::audio;
use crate::video::{self, PreviewSlot, StatusSlot};
use std::cell::RefCell;
use std::os::raw::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------- constants
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_GROUP: u32 = 0x0002_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const BS_PUSHBUTTON: u32 = 0x0000_0000;
const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
const BS_AUTORADIOBUTTON: u32 = 0x0000_0009;
const BS_GROUPBOX: u32 = 0x0000_0007;
const ES_AUTOHSCROLL: u32 = 0x0000_0080;
const CBS_DROPDOWNLIST: u32 = 0x0000_0003;
const SS_CENTER: u32 = 0x0000_0001;
const SS_LEFT: u32 = 0x0000_0000;
const BS_OWNERDRAW: u32 = 0x0000_000B;
const ODS_SELECTED: u32 = 0x0000_0001;
const ODS_DISABLED: u32 = 0x0000_0004;
const ODT_BUTTON: u32 = 4;
const DT_CENTER: u32 = 0x0000_0001;
const DT_LEFT: u32 = 0x0000_0000;
const DT_VCENTER: u32 = 0x0000_0004;
const DT_SINGLELINE: u32 = 0x0000_0020;
const DT_NOPREFIX: u32 = 0x0000_0800;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;

const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_SETFONT: u32 = 0x0030;
const WM_GETFONT: u32 = 0x0031;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_CTLCOLORBTN: u32 = 0x0135;
const WM_APP_DONE: u32 = 0x8000 + 1;
const WM_APP_STATUS: u32 = 0x8000 + 2;

const WM_GETTEXTLENGTH: u32 = 0x000E;
const WM_GETTEXT: u32 = 0x000D;
const WM_DRAWITEM: u32 = 0x002B;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORLISTBOX: u32 = 0x0134;

const CS_HREDRAW: u32 = 0x0002;
const CS_VREDRAW: u32 = 0x0001;

const COLOR_BTNFACE: c_int = 15;
const COLOR_WINDOW: c_int = 5;
const IDC_ARROW: usize = 32512;
const DEFAULT_GUI_FONT: c_int = 17;

const DIB_RGB_COLORS: u32 = 0;
const SRCCOPY: u32 = 0x00CC_0020;
const EDGE_SUNKEN: u32 = 2;
const BDR_SUNKENOUTER: u32 = 2;
const BDR_SUNKENINNER: u32 = 4;
const BF_RECT: u32 = 0xF;
const TRANSPARENT: c_int = 1;
const SW_SHOW: c_int = 5;
const SW_HIDE: c_int = 0;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOSIZE: u32 = 0x0001;

// control ids
const IDC_START: isize = 1001;
const IDC_SNAPSHOT: isize = 1002;
const IDC_STOP: isize = 1003;
const IDC_RADIO_WIFI: isize = 2001;
const IDC_RADIO_USB: isize = 2002;
const IDC_RADIO_WIRELESS: isize = 2003;
const IDC_IP: isize = 2004;
const IDC_PORT: isize = 2005;
const IDC_VIDEO: isize = 2006;
const IDC_AUDIO: isize = 2007;
const IDC_LABEL_MODE: isize = 2008;
const IDC_LABEL_CONTROLS: isize = 2010;
const IDC_STATUSBAR: isize = 2011;
const IDC_PREVIEWBORDER: isize = 2012;
const IDC_CAMERA: isize = 2013;
const IDC_RESOLUTION: isize = 2014;
const IDC_ZOUT: isize = 1004;
const IDC_ZIN: isize = 1005;
const IDC_LED: isize = 1006;
const IDC_AF: isize = 1007;
const IDC_SWITCH: isize = 1008;
const IDC_RECONNECT: isize = 1009;
const IDC_SETTINGS: isize = 1010;
const IDC_SET_SAVE: isize = 1011;
const IDC_SET_DIR: isize = 2015;
const IDC_SET_BMP: isize = 2016;
const IDC_SET_JPG: isize = 2017;
const IDC_SET_MIRROR: isize = 2018;
const IDC_SET_QUALITY: isize = 2019;
const IDC_SET_LANG: isize = 2020;
const IDC_SET_DARK: isize = 2021;
const IDC_SET_BROWSE: isize = 2022;
const IDC_LABEL_LANG: isize = 2107;
const IDC_SEG: isize = 3001;
const IDC_SEG2: isize = 3002;
const IDCANCEL: isize = 2;

/// App version shown next to the logo and in the status bar.
/// Injected at compile time from the project-root VERSION file (build.rs),
/// so the PC app and the phone app always report the same number.
const APP_VERSION: &str = env!("PHONELINK_VERSION");

// owner-draw combo (trigger + dropdown are both drawn with our tokens)
const ODT_COMBOBOX: u32 = 3;
const ODS_COMBOBOXEDIT: u32 = 0x1000;
const CBS_OWNERDRAWFIXED: u32 = 0x0000_0010;
const CBS_HASSTRINGS: u32 = 0x0000_0200;
const CB_SETITEMHEIGHT: u32 = 0x0153;
const CB_GETLBTEXT: u32 = 0x0148;
// iOS toggle switch tint (systemGreen)
const SWITCH_ON_LIGHT: u32 = 0x00_59_C7_34; // #34C759
const SWITCH_ON_DARK: u32 = 0x00_58_D1_30; // #30D158
// Off-track needs enough contrast against the white knob in BOTH themes:
// #EDEDF0 (tertiary fill) disappears in light mode, so use a dedicated gray.
const SWITCH_OFF_LIGHT: u32 = 0x00_B7_B3_B3; // #B3B3B7

// Tooltips (SysTabControl "tooltips_class32")
const TOOLTIPS_CLASS: &str = "tooltips_class32";
const TTS_ALWAYSTIP: u32 = 0x0000_0001;
const TTS_NOPREFIX: u32 = 0x0000_0002;
const TTM_ADDTOOLW: u32 = 0x0432; // WM_USER + 50
const TTM_UPDATETIPTEXTW: u32 = 0x0439; // WM_USER + 57
const TTF_SUBCLASS: u32 = 0x0010;
const TTF_IDISHWND: u32 = 0x0001; // uId = control hwnd → whole-control tooltip
const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

/// VideoIpc/AudioIpc hold raw pointers into process-wide shared-memory views;
/// the mapping itself is thread-safe to move between our worker threads.
struct SendIpcV(Option<crate::winapi::VideoIpc>);
unsafe impl Send for SendIpcV {}
struct SendIpcA(Option<crate::winapi::AudioIpc>);
unsafe impl Send for SendIpcA {}

// ---------------------------------------------------------------- FFI
#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lpWndClass: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(
        dwExStyle: u32,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: u32,
        x: c_int,
        y: c_int,
        nWidth: c_int,
        nHeight: c_int,
        hWndParent: HWND,
        hMenu: *mut c_void,
        hInstance: HINSTANCE,
        lpParam: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(hWnd: HWND, msg: u32, wParam: usize, lParam: isize) -> isize;
    fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, min: u32, max: u32) -> c_int;
    fn TranslateMessage(lpMsg: *const MSG) -> c_int;
    fn DispatchMessageW(lpMsg: *const MSG) -> isize;
    fn PostQuitMessage(nExitCode: c_int);
    fn ShowWindow(hWnd: HWND, nCmdShow: c_int) -> c_int;
    fn SetForegroundWindow(hWnd: HWND) -> c_int;
    fn BringWindowToTop(hWnd: HWND) -> c_int;
    fn SetStretchBltMode(hdc: HDC, mode: c_int) -> c_int;
    fn SetBrushOrgEx(hdc: HDC, x: c_int, y: c_int, old: *mut c_void) -> c_int;
    fn UpdateWindow(hWnd: HWND) -> c_int;
    fn InvalidateRect(hWnd: HWND, lpRect: *const RECT, bErase: c_int) -> c_int;
    fn BeginPaint(hWnd: HWND, lpPaint: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(hWnd: HWND, lpPaint: *const PAINTSTRUCT) -> c_int;
    fn GetClientRect(hWnd: HWND, lpRect: *mut RECT) -> c_int;
    fn SendMessageW(hWnd: HWND, msg: u32, wParam: usize, lParam: isize) -> isize;
    fn DestroyWindow(hWnd: HWND) -> c_int;
    fn PostMessageW(hWnd: HWND, msg: u32, wParam: usize, lParam: isize) -> c_int;
    fn LoadCursorW(hInstance: HINSTANCE, lpCursorName: usize) -> HANDLE;
    fn SetTimer(hWnd: HWND, nIDEvent: usize, uElapse: u32, lpTimerFunc: usize) -> usize;
    fn IsWindow(hWnd: HWND) -> c_int;
    fn SetWindowTextW(hWnd: HWND, lpText: *const u16) -> c_int;
    fn SetWindowPos(
        hWnd: HWND, after: HWND, x: c_int, y: c_int, cx: c_int, cy: c_int, flags: u32,
    ) -> c_int;
    fn FillRect(hdc: HDC, lpRect: *const RECT, hBrush: HANDLE) -> c_int;
    fn GetSystemMetrics(nIndex: c_int) -> c_int;
    fn GetWindowRect(hWnd: HWND, lpRect: *mut RECT) -> c_int;
    fn ScreenToClient(hWnd: HWND, lpPoint: *mut POINT) -> c_int;
    fn GetParent(hWnd: HWND) -> HWND;
    fn CreateIcon(
        hInst: HINSTANCE, nWidth: c_int, nHeight: c_int,
        cPlanes: u8, cBitsPixel: u8,
        lpANDbits: *const u8, lpXORbits: *const u8,
    ) -> HANDLE;
    fn DestroyIcon(hIcon: HANDLE) -> c_int;
    fn GetWindowTextW(hWnd: HWND, lpString: *mut u16, nMax: c_int) -> c_int;
    fn GetWindowTextLengthW(hWnd: HWND) -> c_int;
    fn GetClassNameW(hWnd: HWND, lpClassName: *mut u16, nMax: c_int) -> c_int;
    fn EnumChildWindows(hWndParent: HWND, lpEnumFunc: usize, lParam: isize) -> c_int;
    fn GetSysColorBrush(nIndex: c_int) -> HANDLE;
    fn CreateFontW(
        h: c_int, w: c_int, esc: c_int, orient: c_int, weight: c_int, italic: u32,
        underline: u32, strike: u32, charset: u32, outprec: u32, clipprec: u32,
        quality: u32, pitchfam: u32, face: *const u16,
    ) -> HANDLE;
}

#[link(name = "gdi32")]
extern "system" {
    fn StretchDIBits(
        hdc: HDC, xDest: c_int, yDest: c_int, dwDestW: c_int, dwDestH: c_int,
        xSrc: c_int, ySrc: c_int, dwSrcW: c_int, dwSrcH: c_int,
        lpBits: *const c_void, lpBitsInfo: *const BITMAPINFOHEADER, iUsage: u32, rop: u32,
    ) -> c_int;
    fn CreateSolidBrush(color: u32) -> HANDLE;
    fn DeleteObject(h: HANDLE) -> c_int;
    fn GetStockObject(i: c_int) -> HANDLE;
    fn DrawEdge(hdc: HDC, qrc: *mut RECT, edge: u32, grfFlags: u32) -> c_int;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
    fn SetBkMode(hdc: HDC, mode: c_int) -> c_int;
    fn TextOutW(hdc: HDC, x: c_int, y: c_int, s: *const u16, n: c_int) -> c_int;
    fn DrawTextW(hdc: HDC, s: *const u16, n: c_int, rc: *mut RECT, format: u32) -> c_int;
}

extern "system" {
    fn GetModuleHandleW(lpName: *const u16) -> HINSTANCE;
    fn LoadLibraryW(lpName: *const u16) -> HINSTANCE;
    fn FreeLibrary(hModule: HINSTANCE) -> i32;
    fn GetProcAddress(hModule: HINSTANCE, lpProcName: *const u8) -> *mut c_void;
    fn GetCursorPos(lpPoint: *mut POINT) -> c_int;
}

#[link(name = "gdi32")]
extern "system" {
    fn BitBlt(
        hdcDest: HDC, x: c_int, y: c_int, w: c_int, h: c_int,
        hdcSrc: HDC, xSrc: c_int, ySrc: c_int, rop: u32,
    ) -> c_int;
    fn CreateCompatibleDC(hdc: HDC) -> HDC;
    fn CreateCompatibleBitmap(hdc: HDC, w: c_int, h: c_int) -> HANDLE;
    fn SelectObject(hdc: HDC, h: HANDLE) -> HANDLE;
    fn DeleteDC(hdc: HDC) -> c_int;
    fn CreateRoundRectRgn(
        l: c_int, t: c_int, r: c_int, b: c_int, w: c_int, h: c_int,
    ) -> HANDLE;
    fn FillRgn(hdc: HDC, hrgn: HANDLE, hbr: HANDLE) -> c_int;
    fn Ellipse(hdc: HDC, l: c_int, t: c_int, r: c_int, b: c_int) -> c_int;
    fn SelectClipRgn(hdc: HDC, hrgn: HANDLE) -> HANDLE;
}

type HWND = isize;
type HINSTANCE = isize;
type HDC = isize;
type HANDLE = isize;

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfnWndProc: unsafe extern "system" fn(HWND, u32, usize, isize) -> isize,
    cbClsExtra: c_int,
    cbWndExtra: c_int,
    hInstance: HINSTANCE,
    hIcon: HANDLE,
    hCursor: HANDLE,
    hbrBackground: HANDLE,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct POINT {
    x: c_int,
    y: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: usize,
    lParam: isize,
    time: u32,
    pt: POINT,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RECT {
    left: c_int,
    top: c_int,
    right: c_int,
    bottom: c_int,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: HDC,
    fErase: c_int,
    rcPaint: RECT,
    fRestore: c_int,
    fIncUpdate: c_int,
    rgbReserved: [u8; 32],
}

#[repr(C)]
struct BITMAPINFOHEADER {
    biSize: u32,
    biWidth: c_int,
    biHeight: c_int,
    biPlanes: u16,
    biBitCount: u16,
    biCompression: u32,
    biSizeImage: u32,
    biXPelsPerMeter: c_int,
    biYPelsPerMeter: c_int,
    biClrUsed: u32,
    biClrImportant: u32,
}

// ---------------------------------------------------------------- helpers
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_child(
    parent: HWND, class: &str, text: &str, style: u32, ex: u32,
    x: c_int, y: c_int, w: c_int, h: c_int, id: isize,
) -> HWND {
    let cls = wide(class);
    let txt = wide(text);
    unsafe {
        CreateWindowExW(
            ex, cls.as_ptr(), txt.as_ptr(), style | WS_CHILD | WS_VISIBLE,
            x, y, w, h, parent, id as *mut c_void, 0 as HINSTANCE, std::ptr::null_mut(),
        )
    }
}

fn set_ctrl_font(h: HWND) {
    unsafe {
        let f = font_body();
        SendMessageW(h, WM_SETFONT, f as usize, 1);
    }
}

fn set_font(h: HWND, f: HANDLE) {
    unsafe {
        SendMessageW(h, WM_SETFONT, f as usize, 1);
    }
}

fn get_text(h: HWND) -> String {
    unsafe {
        let n = SendMessageW(h, WM_GETTEXTLENGTH, 0, 0) as usize;
        if n == 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n + 1];
        SendMessageW(h, WM_GETTEXT, (n + 1) as usize, buf.as_mut_ptr() as isize);
        let end = buf.iter().position(|&c| c == 0).unwrap_or(n);
        String::from_utf16_lossy(&buf[..end])
    }
}

// ---------------------------------------------------------------- state
#[derive(Clone)]
struct SessionConfig {
    host: String,
    port: u16,
    width: u16,
    height: u16,
    video: bool,
    audio: bool,
    bgr: bool,
    camera: String,
    usb: bool,
}

// ------------------------------------------------------------- settings
#[derive(Clone)]
struct Settings {
    /// snapshot folder; empty = current dir of the exe
    dir: String,
    /// true = save snapshots as JPEG (from the phone's own encoder)
    jpeg: bool,
    /// mirror the preview horizontally
    mirror: bool,
    /// phone-side JPEG quality for the stream
    quality: u16,
    /// UI language: 0 = English, 1 = Chinese
    lang: u8,
    /// dark theme
    dark: bool,
}

impl Settings {
    fn ini_path() -> std::path::PathBuf {
        let mut p = std::env::current_exe().unwrap_or_default();
        p.pop();
        p.push("phonelink.ini");
        p
    }
    fn load() -> Settings {
        let mut s = Settings {
            dir: String::new(),
            jpeg: false,
            mirror: false,
            quality: 85,
            lang: 0,
            dark: false,
        };
        if let Ok(t) = std::fs::read_to_string(Self::ini_path()) {
            for line in t.lines() {
                let mut kv = line.splitn(2, '=');
                let k = kv.next().unwrap_or("").trim();
                let v = kv.next().unwrap_or("").trim();
                match k {
                    "dir" => s.dir = v.to_string(),
                    "jpeg" => s.jpeg = v == "1",
                    "mirror" => s.mirror = v == "1",
                    "quality" => s.quality = v.parse::<u16>().unwrap_or(85).clamp(30, 95),
                    "lang" => s.lang = if v == "1" { 1 } else { 0 },
                    "dark" => s.dark = v == "1",
                    _ => {}
                }
            }
        }
        s
    }
    fn save(&self) {
        let t = format!(
            "dir={}\njpeg={}\nmirror={}\nquality={}\nlang={}\ndark={}\n",
            self.dir,
            self.jpeg as u8,
            self.mirror as u8,
            self.quality,
            self.lang,
            self.dark as u8
        );
        let _ = std::fs::write(Self::ini_path(), t);
    }
}

// ------------------------------------------------------------- i18n / theme
thread_local! {
    /// UI language: 0 = English, 1 = Chinese
    static LANG: std::cell::Cell<u8> = std::cell::Cell::new(0);
    /// dark theme flag
    static DARK: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// cached background brush for the active theme (COLORREF)
    static BG_BRUSH: std::cell::Cell<HANDLE> = std::cell::Cell::new(0);
    /// cached brush for edit-field backgrounds
    static FIELD_BRUSH: std::cell::Cell<HANDLE> = std::cell::Cell::new(0);
}

/// Inline bilingual string table: returns the entry for the active language.
fn tr(en: &str, zh: &str) -> String {
    if LANG.with(|l| l.get()) == 1 {
        zh.to_string()
    } else {
        en.to_string()
    }
}

/// Window background COLORREF for the active theme (0x00BBGGRR).
/// SwiftUI: .background(systemBackground)
fn theme_bg() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_1E_1C_1C // dark systemBackground #1C1C1E
    } else {
        0x00_FF_FF_FF // light systemBackground #FFFFFF
    }
}

/// SwiftUI: .background(secondarySystemBackground)
fn theme_secondary_bg() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_2E_2C_2C // #2C2C2E
    } else {
        0x00_F7_F2_F2 // #F2F2F7
    }
}

/// SwiftUI: Color(.tertiarySystemFill) - buttons / segmented track fill
fn theme_fill() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_3C_3A_3A // #3A3A3C
    } else {
        0x00_F0_ED_ED // #EDEDF0
    }
}

/// Static-label text color for the active theme. SwiftUI: .foregroundStyle(.label)
fn theme_text() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_FF_FF_FF // #FFFFFF
    } else {
        0x00_00_00_00 // #000000
    }
}

/// SwiftUI: .foregroundStyle(.secondaryLabel)
fn theme_secondary_text() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_A3_9C_9C // #9C9CA3
    } else {
        0x00_8E_8A_8A // #8A8A8E
    }
}

/// SwiftUI: Color.accentColor (system blue)
fn theme_accent() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_FF_84_0A // #0A84FF
    } else {
        0x00_FF_7A_00 // #007AFF
    }
}

/// SwiftUI: separator color
fn theme_separator() -> u32 {
    if DARK.with(|d| d.get()) {
        0x00_3A_38_38 // #38383A
    } else {
        0x00_C8_C6_C6 // #C6C6C8
    }
}

/// Preview area: video looks best on a black surface (like QuickTime).
fn theme_preview_bg() -> u32 {
    0x00_00_00_00
}

/// Lazily-created (and cached) solid brush for the active theme background.
unsafe fn bg_brush() -> HANDLE {
    BG_BRUSH.with(|b| {
        if b.get() == 0 {
            b.set(CreateSolidBrush(theme_bg()));
        }
        b.get()
    })
}

/// Cached brush for edit-field backgrounds (secondary background).
unsafe fn field_brush() -> HANDLE {
    FIELD_BRUSH.with(|b| {
        if b.get() == 0 {
            b.set(CreateSolidBrush(theme_secondary_bg()));
        }
        b.get()
    })
}

/// SetWindowTheme resolved at runtime (mingw has no uxtheme import lib).
unsafe fn set_window_theme(hwnd: HWND, name: *const u16) {
    static FXN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let f = *FXN.get_or_init(|| unsafe {
        // uxtheme.dll is normally mapped in already (comctl32 pulls it in), so
        // prefer GetModuleHandleW - no loader refcount to manage. If it is not
        // mapped yet, load it. The module is deliberately kept loaded for the
        // lifetime of the process: the cached function pointer below would
        // dangle if the DLL were ever unloaded.
        let dll = wide("uxtheme.dll");
        let mut h = GetModuleHandleW(dll.as_ptr());
        if h == 0 {
            h = LoadLibraryW(dll.as_ptr());
        }
        if h == 0 {
            return 0usize;
        }
        GetProcAddress(h, b"SetWindowTheme\0".as_ptr()) as usize
    });
    if f != 0 {
        let func: unsafe extern "system" fn(HWND, *const u16, *const u16) -> c_int =
            std::mem::transmute(f);
        func(hwnd, name, std::ptr::null());
    }
}

/// Apply the matching (dark/light) native theme to every combo box so the
/// native dropdown buttons blend with the app tokens.
unsafe extern "system" fn theme_combo_cb(hwnd: HWND, name: isize) -> c_int {
    let mut cls = [0u16; 32];
    GetClassNameW(hwnd, cls.as_mut_ptr(), 32);
    let s = String::from_utf16_lossy(&cls);
    // class name casing is registry-defined: match case-insensitively
    if s.trim_end_matches('\0').eq_ignore_ascii_case("ComboBox") {
        set_window_theme(hwnd, name as *const u16);
    }
    1
}

unsafe fn theme_combos() {
    let dark = DARK.with(|d| d.get());
    let name = wide(if dark { "DarkMode_Explorer" } else { "Explorer" });
    GUI.with(|g| {
        if let Some(gui) = g.borrow().as_ref() {
            EnumChildWindows(gui.dialog, theme_combo_cb as usize, name.as_ptr() as isize);
            EnumChildWindows(gui.setdlg, theme_combo_cb as usize, name.as_ptr() as isize);
        }
    });
}

/// Drop cached brushes so the next paint picks up the new theme colors.
fn invalidate_bg_brush() {    for cell in [&BG_BRUSH, &FIELD_BRUSH] {
        cell.with(|b| {
            let h = b.get();
            if h != 0 {
                unsafe {
                    DeleteObject(h);
                }
                b.set(0);
            }
        });
    }
}

struct Gui {
    main: HWND,
    dialog: HWND,
    statusbar: HWND,
    cfg: SessionConfig,
    preview: PreviewSlot,
    status: StatusSlot,
    running: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    last_seq: u64,
    fps: f64,
    fps_count: u64,
    fps_t0: std::time::Instant,
    /// live video socket for Pro Controls commands
    ctl: video::CtlSlot,
    set: Settings,
    setdlg: HWND,
    /// auto-restart the session after Stop (Reconnect button)
    reconnect: bool,
    /// monotonically increasing session id; stale WM_APP_DONE messages from
    /// previous sessions are ignored so fast mode switches cannot stop a new one
    gen: u64,
}

/// Connection mode mirrored for the background UDP discovery thread
/// (thread_local! SEG_SEL is not visible from other threads).
/// 0 = WiFi client, 1 = USB, 2 = WiFi server.
static DISC_SEG: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static GUI: RefCell<Option<Gui>> = RefCell::new(None);
    static UI_FONT: RefCell<HANDLE> = RefCell::new(0);
    /// segmented control selection: 0 = WiFi, 1 = USB, 2 = Server
    static SEG_SEL: std::cell::Cell<u8> = std::cell::Cell::new(0);
    /// committed combo selection snapshot: (combo hwnd, item idx) taken when
    /// the dropdown opens (CBN_DROPDOWN). While the dropdown is open both
    /// CB_GETCURSEL and the combo window text follow the hovered row, so the
    /// check mark must come from this snapshot instead.
    static COMMITTED_IDX: std::cell::RefCell<Vec<(isize, isize)>> =
        std::cell::RefCell::new(Vec::new());
    /// snapshot format segment: 0 = BMP, 1 = JPEG
    static SEG2_SEL: std::cell::Cell<u8> = std::cell::Cell::new(1);
    /// iOS toggle switch states
    static TOG_VIDEO: std::cell::Cell<bool> = std::cell::Cell::new(true);
    static TOG_AUDIO: std::cell::Cell<bool> = std::cell::Cell::new(true);
    static TOG_MIRROR: std::cell::Cell<bool> = std::cell::Cell::new(false);
    static TOG_DARK: std::cell::Cell<bool> = std::cell::Cell::new(false);
    /// cached double-buffer (memdc / membmp / width / height)
    static MEM_DC: RefCell<(HDC, HANDLE, c_int, c_int)> = RefCell::new((0, 0, 0, 0));
    static FONT_TITLE: RefCell<HANDLE> = RefCell::new(0);
    static FONT_BODY: RefCell<HANDLE> = RefCell::new(0);
    static FONT_CAPTION: RefCell<HANDLE> = RefCell::new(0);
    static FONT_BUTTON: RefCell<HANDLE> = RefCell::new(0);
    static FONT_LARGE: RefCell<HANDLE> = RefCell::new(0);
    /// shared tooltip control for the main window's buttons
    static TOOLTIP: RefCell<HWND> = RefCell::new(0 as HWND);
    /// app icons created with CreateIcon; shared by the main window and both
    /// popups, so they are released once when the app exits.
    static APP_ICON_SMALL: std::cell::Cell<HANDLE> = std::cell::Cell::new(0);
    static APP_ICON_BIG: std::cell::Cell<HANDLE> = std::cell::Cell::new(0);
}

/// SwiftUI text styles mapped to Segoe UI (SF Pro fallback on Windows):
/// largeTitle 26, title 20/semibold, body 15, callout 13, button 15/semibold.
unsafe fn make_font(h: c_int, weight: c_int) -> HANDLE {
    CreateFontW(
        h, 0, 0, 0, weight, 0, 0, 0, 1 /*DEFAULT_CHARSET*/, 0, 0,
        5 /*CLEARTYPE_QUALITY*/, 0, wide("Segoe UI").as_ptr(),
    )
}

fn ensure_font() -> HANDLE {
    // kept for compatibility: body font
    font_body()
}

fn font_body() -> HANDLE {
    FONT_BODY.with(|f| {
        let mut f = f.borrow_mut();
        if *f == 0 {
            unsafe { *f = make_font(-15, 400) };
        }
        *f
    })
}

fn font_title() -> HANDLE {
    FONT_TITLE.with(|f| {
        let mut f = f.borrow_mut();
        if *f == 0 {
            unsafe { *f = make_font(-20, 600) };
        }
        *f
    })
}

fn font_caption() -> HANDLE {
    FONT_CAPTION.with(|f| {
        let mut f = f.borrow_mut();
        if *f == 0 {
            unsafe { *f = make_font(-13, 400) };
        }
        *f
    })
}

fn font_button() -> HANDLE {
    FONT_BUTTON.with(|f| {
        let mut f = f.borrow_mut();
        if *f == 0 {
            unsafe { *f = make_font(-15, 600) };
        }
        *f
    })
}

fn font_large() -> HANDLE {
    FONT_LARGE.with(|f| {
        let mut f = f.borrow_mut();
        if *f == 0 {
            unsafe { *f = make_font(-26, 700) };
        }
        *f
    })
}

/// Set the Win11 dark title bar and rounded window corners (SwiftUI-like chrome).
unsafe fn apply_dwm_chrome(hwnd: HWND) {
    // dwmapi.dll is NOT mapped into a bare Win32 GUI process, so it has to be
    // loaded explicitly. The reference is released again on every exit path:
    // leaking it keeps the module mapped and bumps the loader refcount on
    // every theme switch.
    let dwm = LoadLibraryW(wide("dwmapi.dll").as_ptr());
    if dwm == 0 {
        return;
    }
    type SetAttr = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
    let proc = GetProcAddress(dwm, b"DwmSetWindowAttribute\0".as_ptr());
    if proc.is_null() {
        FreeLibrary(dwm);
        return;
    }
    let set: SetAttr = std::mem::transmute(proc);
    let dark: u32 = DARK.with(|d| d.get()) as u32;
    set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const u32 as *const c_void, 4);
    // DWMWA_CAPTION_COLOR = 35: exact caption color so the icon-masking
    // rectangle in WM_NCPAINT blends seamlessly in both themes.
    let cap: u32 = if dark != 0 { 0x001C1C1E } else { 0x00FFFFFF };
    set(hwnd, 35, &cap as *const u32 as *const c_void, 4);
    let pref: u32 = 2; // DWMWCP_ROUND
    set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const u32 as *const c_void, 4);
    FreeLibrary(dwm);
}

/// Owner-draw a SwiftUI-style rounded push button.
/// kind: 0 = tinted (gray fill), 1 = accent (blue fill), 2 = plain (transparent)
unsafe fn draw_owner_button(hdc: HDC, rc: RECT, state: u32, disabled: bool, text: &str, kind: u8) {
    let dark = DARK.with(|d| d.get());
    let (fill, txt) = if disabled {
        (theme_fill(), theme_secondary_text())
    } else if state & ODS_SELECTED != 0 {
        // pressed: slightly darker version of the fill
        match kind {
            1 => (if dark { 0x00_E0_64_05 } else { 0x00_E0_57_00 }, 0x00_FF_FF_FF),
            _ => (if dark { 0x00_4C_4A_4A } else { 0x00_E2_DF_DF }, theme_text()),
        }
    } else {
        match kind {
            1 => (theme_accent(), 0x00_FF_FF_FF),
            _ => (theme_fill(), theme_text()),
        }
    };
    let br = CreateSolidBrush(fill);
    let rgn = CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, 14, 14);
    FillRgn(hdc, rgn, br);
    DeleteObject(rgn);
    DeleteObject(br);
    // centered label
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, txt);
    let mut rc2 = rc;
    let t = wide(text);
    DrawTextW(
        hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut rc2,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

/// The segmented control (SwiftUI .picker(.segmented)).
/// Sel 0/1/2 = WiFi / USB / Server. Returns the segment labels.
fn seg_labels() -> [String; 3] {
    ["WiFi".to_string(), "USB".to_string(), tr("Server", "服务器")]
}

unsafe fn draw_segmented(hdc: HDC, rc: RECT, state: u32) {
    let _ = state;
    let sel = SEG_SEL.with(|s| s.get()) as usize;
    // track: tertiary fill, fully rounded
    let track_br = CreateSolidBrush(theme_fill());
    let track = CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, 18, 18);
    FillRgn(hdc, track, track_br);
    DeleteObject(track);
    DeleteObject(track_br);
    // selected segment pill
    let w = (rc.right - rc.left) / 3;
    let l = rc.left + w * (sel as c_int);
    let r = if sel == 2 { rc.right } else { l + w };
    let pill_br = CreateSolidBrush(if DARK.with(|d| d.get()) { 0x00_63_63_63 } else { 0x00_FF_FF_FF });
    let pill = CreateRoundRectRgn(l + 2, rc.top + 2, r, rc.bottom - 1, 16, 16);
    FillRgn(hdc, pill, pill_br);
    DeleteObject(pill);
    DeleteObject(pill_br);
    // labels
    SetBkMode(hdc, TRANSPARENT);
    let labels = seg_labels();
    for (i, lab) in labels.iter().enumerate() {
        let i = i as c_int;
        let mut seg = RECT {
            left: rc.left + w * i,
            top: rc.top,
            right: if i == 2 { rc.right } else { rc.left + w * (i + 1) },
            bottom: rc.bottom,
        };
        SetTextColor(hdc, if i as usize == sel { theme_text() } else { theme_secondary_text() });
        let t = wide(lab);
        DrawTextW(hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut seg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
}

/// Which segment was clicked, based on the cursor position inside the control.
unsafe fn seg_hit(hwnd_item: HWND) -> u8 {
    let mut cur = POINT { x: 0, y: 0 };
    let mut wr: RECT = std::mem::zeroed();
    GetCursorPos(&mut cur);
    GetWindowRect(hwnd_item, &mut wr);
    let w = (wr.right - wr.left) / 3;
    let x = cur.x - wr.left;
    if x < w {
        0
    } else if x < 2 * w {
        1
    } else {
        2
    }
}

/// Which half of a 2-segment control was clicked.
unsafe fn seg_hit2(hwnd_item: HWND) -> u8 {
    let mut cur = POINT { x: 0, y: 0 };
    let mut wr: RECT = std::mem::zeroed();
    GetCursorPos(&mut cur);
    GetWindowRect(hwnd_item, &mut wr);
    if cur.x - wr.left < (wr.right - wr.left) / 2 { 0 } else { 1 }
}

/// Read one combo dropdown item's string.
unsafe fn cb_text(hwnd: HWND, idx: isize) -> String {
    if idx < 0 {
        return String::new();
    }
    let mut buf = [0u16; 96];
    let n = SendMessageW(hwnd, CB_GETLBTEXT, idx as usize, buf.as_mut_ptr() as isize);
    let n = n.clamp(0, 95) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Snapshot the combo's selection at dropdown-open time (CBN_DROPDOWN).
fn snapshot_committed(hwnd_ctrl: HWND) {
    let idx = unsafe { SendMessageW(hwnd_ctrl, 0x0147 /*CB_GETCURSEL*/, 0, 0) };
    let key = hwnd_ctrl as isize;
    COMMITTED_IDX.with(|m| {
        let mut m = m.borrow_mut();
        if let Some(e) = m.iter_mut().find(|e| e.0 == key) {
            e.1 = idx;
        } else {
            m.push((key, idx));
        }
    });
}

/// The item index that carries the check mark for this combo.
fn committed_idx(hwnd_item: HWND, fallback: isize) -> isize {
    let key = hwnd_item as isize;
    COMMITTED_IDX.with(|m| {
        m.borrow()
            .iter()
            .find(|e| e.0 == key)
            .map(|e| e.1)
            .unwrap_or(fallback)
    })
}

/// Owner-draw the combobox: the closed trigger AND each dropdown row use the
/// same tokens (trigger height = row height = 24, radius 8, shared colors).
unsafe fn draw_combo(dis: &DRAWITEMSTRUCT) {
    let hdc = dis.hDC;
    let hwnd_item = dis.hwndItem;
    let cursel = SendMessageW(hwnd_item, 0x0147 /*CB_GETCURSEL*/, 0, 0);
    if dis.itemID == 0xFFFF_FFFF || dis.itemState & ODS_COMBOBOXEDIT != 0 {
        // ---- closed trigger ----
        let br = CreateSolidBrush(theme_secondary_bg());
        let rgn = CreateRoundRectRgn(
            dis.rcItem.left, dis.rcItem.top, dis.rcItem.right + 1, dis.rcItem.bottom + 1, 10, 10,
        );
        FillRgn(hdc, rgn, br);
        DeleteObject(rgn);
        DeleteObject(br);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, theme_text());
        let mut rc = dis.rcItem;
        rc.left += 10;
        rc.right -= 24;
        let txt = cb_text(hwnd_item, cursel);
        if !txt.is_empty() {
            let t = wide(&txt);
            DrawTextW(hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        }
        // native dropdown button (dark-themed via DarkMode_Explorer)
    } else {
        // ---- dropdown row ----
        let idx = dis.itemID as isize;
        let highlighted = dis.itemState & ODS_SELECTED != 0;
        // committed = the selection snapshot taken when the dropdown opened;
        // both CB_GETCURSEL and the combo window text follow the hovered row
        // while the dropdown is open, so neither can decide the check mark.
        let committed = idx == committed_idx(hwnd_item, cursel);
        // EVERY redraw paints its own full background first, so hover
        // transitions never leave stale pixels behind.
        let bg = if highlighted { theme_accent() } else { theme_secondary_bg() };
        {
            let br = CreateSolidBrush(bg);
            FillRect(hdc, &dis.rcItem, br);
            DeleteObject(br);
        }
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(
            hdc,
            if highlighted {
                0x00_FF_FF_FF
            } else if committed {
                theme_accent()
            } else {
                theme_text()
            },
        );
        let mut rc = dis.rcItem;
        rc.left += 10;
        if committed {
            let ck = wide("\u{2713}"); // ✓
            DrawTextW(hdc, ck.as_ptr(), (ck.len() - 1) as c_int, &mut rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            rc.left += 18;
        }
        let txt = cb_text(hwnd_item, idx);
        if !txt.is_empty() {
            let t = wide(&txt);
            DrawTextW(hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        }
    }
}

/// "PL" app icon (blue rounded square + white letters) for the taskbar /
/// Alt+Tab. Title-bar icon is masked separately in WM_NCPAINT so the caption
/// stays clean while Windows gets a real icon for the taskbar.
unsafe fn pl_icon(size: c_int) -> HANDLE {
    const FONT_P: [u8; 7] = [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000];
    const FONT_L: [u8; 7] = [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111];
    let w = size as usize;
    let scale = if w <= 20 { 1usize } else { 2usize };
    let lw = 5 * scale;
    let gap = if scale == 1 { 2 } else { 3 };
    let text_w = lw * 2 + gap;
    let text_h = 7 * scale;
    let x0 = (w - text_w) / 2;
    let y0 = (w - text_h) / 2;
    let radius = (w / 5).max(2) as f32;

    // CreateIcon consumes top-down rows for both XOR (32bpp BGRA) and AND
    // (1bpp, bit=1 -> transparent); flipping y here renders the glyph upside down.
    let mut xor = vec![0u8; w * w * 4];
    let row_bytes = ((w + 31) / 32) * 4;
    let mut and = vec![0u8; row_bytes * w];
    for y in 0..w {
        for x in 0..w {
            let near_x = x < radius as usize || x >= w - radius as usize;
            let near_y = y < radius as usize || y >= w - radius as usize;
            let mut inside = true;
            if near_x && near_y {
                let cx = if x < radius as usize { radius } else { w as f32 - radius };
                let cy = if y < radius as usize { radius } else { w as f32 - radius };
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                if dx * dx + dy * dy > radius * radius {
                    inside = false;
                }
            }
            let dst_y = y;
            let di = (dst_y * w + x) * 4;
            if !inside {
                and[dst_y * row_bytes + x / 8] |= 0x80 >> (x % 8);
                continue;
            }
            // systemBlue #007AFF background (BGRA)
            xor[di] = 0xFF;
            xor[di + 1] = 0x7A;
            xor[di + 2] = 0x00;
            xor[di + 3] = 0xFF;
            let rx = x as isize - x0 as isize;
            let ry = y as isize - y0 as isize;
            if ry >= 0 && ry < text_h as isize {
                let gy = ry as usize / scale;
                let glyph_and_gx = if rx >= 0 && rx < lw as isize {
                    Some((FONT_P, rx as usize / scale))
                } else if rx >= (lw + gap) as isize && rx < text_w as isize {
                    Some((FONT_L, (rx as usize - lw - gap) / scale))
                } else {
                    None
                };
                if let Some((glyph, gx)) = glyph_and_gx {
                    if gx < 5 && (glyph[gy] & (0b10000 >> gx)) != 0 {
                        xor[di] = 0xFF;
                        xor[di + 1] = 0xFF;
                        xor[di + 2] = 0xFF;
                        xor[di + 3] = 0xFF;
                    }
                }
            }
        }
    }
    CreateIcon(
        GetModuleHandleW(std::ptr::null()), size, size, 1, 32,
        and.as_ptr(), xor.as_ptr(),
    )
}

/// TOOLINFO for the shared tooltip control (TTM_ADDTOOLW / TTM_UPDATETIPTEXTW).
#[repr(C)]
struct TOOLINFO {
    cbSize: u32,
    uFlags: u32,
    hwnd: HWND,
    uId: usize,
    rect: RECT,
    hinst: HINSTANCE,
    lpszText: *const u16,
    lParam: usize,
}

/// Lazily create the shared tooltip control for `parent` and register `hwnd_ctrl`
/// as a hover target showing `text`. With TTF_SUBCLASS the tooltip relays
/// WM_MOUSEMOVE itself — no message forwarding needed.
fn add_tooltip(parent: HWND, hwnd_ctrl: HWND, text: &str) {
    unsafe {
        let mut tt = TOOLTIP.with(|t| *t.borrow());
        if tt == 0 as HWND {
            let cls = wide(TOOLTIPS_CLASS);
            tt = CreateWindowExW(
                0 /*WS_EX_TOPMOST*/, cls.as_ptr(), std::ptr::null(),
                WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
                0, 0, 0, 0, parent, std::ptr::null_mut(), GetModuleHandleW(std::ptr::null()),
                std::ptr::null_mut(),
            );
            TOOLTIP.with(|t| *t.borrow_mut() = tt);
        }
        if tt == 0 as HWND {
            return;
        }
        let txt = wide(text);
        let ti = TOOLINFO {
            cbSize: std::mem::size_of::<TOOLINFO>() as u32,
            uFlags: TTF_SUBCLASS | TTF_IDISHWND,
            hwnd: parent,      // notification receiver
            uId: hwnd_ctrl as usize, // with TTF_IDISHWND: the tool IS the control
            rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            hinst: 0 as HINSTANCE,
            lpszText: txt.as_ptr(),
            lParam: 0,
        };
        SendMessageW(tt, TTM_ADDTOOLW, 0, &ti as *const TOOLINFO as isize); // to the tooltip itself
    }
}

/// Update the tooltip text for an already-registered control (language switch).
fn update_tooltip(hwnd_ctrl: HWND, text: &str) {
    let tt = TOOLTIP.with(|t| *t.borrow());
    if tt == 0 as HWND {
        return;
    }
    unsafe {
        let txt = wide(text);
        let ti = TOOLINFO {
            cbSize: std::mem::size_of::<TOOLINFO>() as u32,
            uFlags: TTF_SUBCLASS | TTF_IDISHWND,
            hwnd: GetParent(hwnd_ctrl), // must match the registered tool
            uId: hwnd_ctrl as usize,
            rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            hinst: 0 as HINSTANCE,
            lpszText: txt.as_ptr(),
            lParam: 0,
        };
        SendMessageW(tt, TTM_UPDATETIPTEXTW, 0, &ti as *const TOOLINFO as isize);
    }
}

/// Tooltip caption for each control id (bilingual).
fn tooltip_text(id: isize) -> String {
    match id {
        IDC_SNAPSHOT => tr("Snap: save a still frame from the stream", "截图：保存一帧当前画面"),
        IDC_STOP => tr("Stop: end the current session", "停止：结束当前连接"),
        IDC_ZOUT => tr("Zoom out", "缩小（变焦 -）"),
        IDC_ZIN => tr("Zoom in", "放大（变焦 +）"),
        IDC_LED => tr("LED / Torch: toggle the phone flash light", "LED / 手电筒：开关手机闪光灯"),
        IDC_AF => tr("AF / Autofocus: trigger one focus cycle", "AF / 自动对焦：触发一次对焦"),
        IDC_SWITCH => tr("Cam: switch front / back camera", "切镜：切换前后摄像头"),
        IDC_RECONNECT => tr("Reconnect: restart the session", "重连：重新建立连接"),
        IDC_SETTINGS => tr("Open settings", "打开设置"),
        _ => String::new(),
    }
}

/// Owner-draw an iOS toggle switch: label on the left, 44x24 pill on the right.
/// State lives in TOG_*; the window text is read live so language switching works.
unsafe fn draw_switch(dis: &DRAWITEMSTRUCT, on: bool) {
    let hdc = dis.hDC;
    let dark = DARK.with(|d| d.get());
    // label
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(dis.hwndItem, buf.as_mut_ptr(), 64);
    let label = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, theme_text());
    let mut rc = dis.rcItem;
    rc.right -= 56;
    if !label.is_empty() {
        let t = wide(&label);
        DrawTextW(hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
    // pill
    let ph = 24;
    let py = dis.rcItem.top + (dis.rcItem.bottom - dis.rcItem.top - ph) / 2;
    let px = dis.rcItem.right - 44;
    let pressed = dis.itemState & ODS_SELECTED != 0;
    let fill = if on {
        if dark { SWITCH_ON_DARK } else { SWITCH_ON_LIGHT }
    } else if dark {
        theme_fill() // #3A3A3C reads fine against the white knob
    } else {
        SWITCH_OFF_LIGHT // darker gray so the knob stands out in light mode
    };
    let br = CreateSolidBrush(fill);
    let rgn = CreateRoundRectRgn(px, py, px + 44 + 1, py + ph + 1, ph + 2, ph + 2);
    FillRgn(hdc, rgn, br);
    DeleteObject(rgn);
    DeleteObject(br);
    // knob (bump toward the travel direction when pressed)
    let kd = 20;
    let kx = if on { px + 44 - kd - 2 } else { px + 2 };
    let kx = if pressed && on { kx - 2 } else if pressed && !on { kx + 2 } else { kx };
    let kbr = CreateSolidBrush(0x00_FF_FF_FF);
    let old = SelectObject(hdc, kbr);
    let old_pen = SelectObject(hdc, GetStockObject(8 /*NULL_PEN*/));
    Ellipse(hdc, kx, py + 2, kx + kd, py + 2 + kd);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old);
    DeleteObject(kbr);
}

/// Two-segment snapshot-format picker (BMP / JPEG).
unsafe fn draw_segmented2(hdc: HDC, rc: RECT) {
    let sel = SEG2_SEL.with(|s| s.get()) as usize;
    let track_br = CreateSolidBrush(theme_fill());
    let track = CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, 18, 18);
    FillRgn(hdc, track, track_br);
    DeleteObject(track);
    DeleteObject(track_br);
    let w = (rc.right - rc.left) / 2;
    let l = rc.left + w * (sel as c_int);
    let r = if sel == 1 { rc.right } else { l + w };
    let pill_br = CreateSolidBrush(if DARK.with(|d| d.get()) { 0x00_63_63_63 } else { 0x00_FF_FF_FF });
    let pill = CreateRoundRectRgn(l + 2, rc.top + 2, r, rc.bottom - 1, 16, 16);
    FillRgn(hdc, pill, pill_br);
    DeleteObject(pill);
    DeleteObject(pill_br);
    SetBkMode(hdc, TRANSPARENT);
    for (i, lab) in ["BMP", "JPEG"].iter().enumerate() {
        let i = i as c_int;
        let mut seg = RECT {
            left: rc.left + w * i,
            top: rc.top,
            right: if i == 1 { rc.right } else { rc.left + w * (i + 1) },
            bottom: rc.bottom,
        };
        SetTextColor(hdc, if i as usize == sel { theme_text() } else { theme_secondary_text() });
        let t = wide(lab);
        DrawTextW(hdc, t.as_ptr(), (t.len() - 1) as c_int, &mut seg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
}

#[repr(C)]
struct DRAWITEMSTRUCT {
    CtlType: u32,
    CtlID: u32,
    itemID: u32,
    itemAction: u32,
    itemState: u32,
    hwndItem: HWND,
    hDC: HDC,
    rcItem: RECT,
    itemData: usize,
}

fn start_session(hwnd: HWND) {
    unsafe { GUI.with(|g| {
        let mut g = g.borrow_mut();
        let gui = match g.as_mut() {
            Some(x) => x,
            None => return,
        };
        if gui.running.load(Ordering::Relaxed) {
            // A mode switch (e.g. WiFi -> USB) while a session is still running:
            // stop the old session and let WM_APP_DONE start the new one.
            gui.reconnect = true;
            gui.stop.store(true, Ordering::Relaxed);
            *gui.status.lock().unwrap() =
                tr("Switching mode...", "切换连接模式中...");
            return;
        }
        // gather dialog input
        let dlg = gui.dialog;
        let ip = get_text(GetDlgItemRaw(dlg, IDC_IP));
        let port_s = get_text(GetDlgItemRaw(dlg, IDC_PORT));
        let port: u16 = port_s.trim().parse().unwrap_or(4747);
        let video_on = TOG_VIDEO.with(|t| t.get());
        let audio_on = TOG_AUDIO.with(|t| t.get());
        let seg = SEG_SEL.with(|s| s.get());
        let mode_usb = seg == 1;
        let mode_server = seg == 2;
        dbg_log(&format!("[start] seg={} ip={:?} video={} audio={}",
            seg, ip.trim(), video_on, audio_on));
        let cam_sel = SendMessageW(GetDlgItemRaw(dlg, IDC_CAMERA), 0x0147 /*CB_GETCURSEL*/, 0, 0);
        let camera = if cam_sel == 1 { "front".to_string() } else { String::new() };
        let res_sel = SendMessageW(GetDlgItemRaw(dlg, IDC_RESOLUTION), 0x0147, 0, 0);
        let (res_w, res_h) = match res_sel {
            1 => (1280u16, 720u16),
            2 => (1920u16, 1080u16),
            _ => (640u16, 480u16),
        };
        gui.cfg.port = port;
        gui.cfg.video = video_on;
        gui.cfg.audio = audio_on;
        gui.cfg.camera = camera;
        gui.cfg.usb = mode_usb;
        gui.cfg.width = res_w;
        gui.cfg.height = res_h;
        if mode_usb {
            // USB: adb port-forward then talk to loopback
            if let Err(e) = crate::adb_forward(port) {
                *gui.status.lock().unwrap() =
                    format!("[usb] {}: {}", tr("adb forward failed", "adb 转发失败"), e);
                return;
            }
            gui.cfg.host = "127.0.0.1".to_string();
        } else {
            if ip.trim().is_empty() {
                *gui.status.lock().unwrap() =
                    tr("[error] Device IP is empty", "[错误] 设备 IP 为空");
                return;
            }
            gui.cfg.host = ip.trim().to_string();
        }

        gui.stop = Arc::new(AtomicBool::new(false));
        gui.gen = gui.gen.wrapping_add(1);
        let gen = gui.gen as usize;
        gui.running.store(true, Ordering::Relaxed);
        gui.last_seq = 0;
        gui.fps = 0.0;
        gui.fps_count = 0;
        gui.fps_t0 = std::time::Instant::now();
        *gui.status.lock().unwrap() =
            format!("{} {}:{} ...", tr("Connecting", "连接中"), gui.cfg.host, gui.cfg.port);

        // WiFi Server mode: listen for the phone to dial us (Create WiFi Server)
        if mode_server {
            ShowWindow(gui.dialog, SW_HIDE);
            let cfgv = gui.cfg.clone();
            let set = gui.set.clone();
            let stop = gui.stop.clone();
            let preview = gui.preview.clone();
            let status = gui.status.clone();
            let running = gui.running.clone();
            let main_hwnd = gui.main;
            let ctl = gui.ctl.clone();
            let audio_on = gui.cfg.audio;
            *gui.status.lock().unwrap() =
                format!("[server] {}",
                    tr(&format!("waiting for phone on port {}...", cfgv.port),
                       &format!("等待手机拨入端口 {}...", cfgv.port)));
            std::thread::spawn(move || {
                dbg_log(&format!("[server] watcher up, binding port {} audio_on={}", cfgv.port, audio_on));
                let listener = match std::net::TcpListener::bind(("0.0.0.0", cfgv.port)) {
                    Ok(l) => l,
                    Err(e) => {
                        *status.lock().unwrap() =
                            format!("[server] {}: {}", tr("bind failed", "绑定失败"), e);
                        running.store(false, Ordering::Relaxed);
                        unsafe { PostMessageW(main_hwnd, WM_APP_DONE, gen, 0); }
                        return;
                    }
                };
                let _ = listener.set_nonblocking(true);
                // UDP discovery is handled by the global discovery thread
                // started in run_gui (single socket on port 4748 for all modes).
                let vcfg = video::VideoConfig {
                    host: String::new(),
                    port: cfgv.port,
                    width: cfgv.width,
                    height: cfgv.height,
                    bgr: cfgv.bgr,
                    camera: if cfgv.camera.is_empty() { None } else { Some(cfgv.camera.clone()) },
                    quality: set.quality,
                    dry_run: false,
                    preview_path: None,
                    preview_slot: Some(preview.clone()),
                    status_slot: Some(status.clone()),
                    ctl_slot: Some(ctl.clone()),
                };
                let acfg = audio::AudioConfig {
                    host: String::new(),
                    port: cfgv.port,
                    rate: 16_000,
                    boost: 100,
                    dry_run: false,
                    wav_path: None,
                    status_slot: Some(status.clone()),
                };
                let mut ipc_v = SendIpcV(crate::winapi::VideoIpc::open().ok());
                let mut ipc_a = SendIpcA(crate::winapi::AudioIpc::open().ok());
                let mut vh: Option<std::thread::JoinHandle<()>> = None;
                let mut ah: Option<std::thread::JoinHandle<()>> = None;
                while !stop.load(Ordering::Relaxed) {
                    if vh.is_some() && (ah.is_some() || !audio_on) {
                        dbg_log("[server] both sessions up, entering join");
                        break;
                    }
                    match listener.accept() {
                        Ok((s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                            let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(3)));
                            let mut sock = s;
                            // Read the command line byte-by-byte up to its
                            // terminator; a single read() can swallow part of
                            // the 9-byte stream header that follows and desync
                            // the whole session.
                            let mut cmd_bytes: Vec<u8> = Vec::new();
                            let mut one = [0u8; 1];
                            loop {
                                if cmd_bytes.len() > 512 { break; }
                                use std::io::Read as _;
                                match sock.read_exact(&mut one) {
                                    Ok(_) => {
                                        cmd_bytes.push(one[0]);
                                        if cmd_bytes.ends_with(b"\r\n\r\n")
                                            || cmd_bytes.ends_with(b"\n\n")
                                        {
                                            break;
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                            let cmd = String::from_utf8_lossy(&cmd_bytes).into_owned();
                            dbg_log(&format!("[server] accepted conn cmd={:?} vh={} ah={}", cmd.trim(), vh.is_some(), ah.is_some()));
                            if cmd.contains("/v2/video") && vh.is_none() {
                                let c2 = vcfg.clone();
                                let s2 = stop.clone();
                                let mut ipc = ipc_v.0.take();
                                vh = Some(std::thread::spawn(move || {
                                    let _ = video::run_connected(sock, &c2, &s2, &mut ipc);
                                }));
                            } else if cmd.contains("/v2/audio") && audio_on && ah.is_none() {
                                let c3 = acfg.clone();
                                let s3 = stop.clone();
                                let mut ipc = ipc_a.0.take();
                                ah = Some(std::thread::spawn(move || {
                                    let _ = audio::run_connected(sock, &c3, &s3, &mut ipc);
                                }));
                            }
                        }
                        Err(_) => {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                    }
                }
                if let Some(h) = vh.take() { let _ = h.join(); dbg_log("[server] video joined"); }
                if let Some(h) = ah.take() { let _ = h.join(); dbg_log("[server] audio joined"); }
                running.store(false, Ordering::Relaxed);
                *status.lock().unwrap() = tr("Disconnected", "已断开");
                dbg_log("[server] watcher done");
                unsafe { PostMessageW(main_hwnd, WM_APP_DONE, gen, 0); }
            });
            return;
        }

        ShowWindow(gui.dialog, SW_HIDE);
        let cfgv = gui.cfg.clone();
        let stop = gui.stop.clone();
        let preview = gui.preview.clone();
        let status = gui.status.clone();
        let running = gui.running.clone();
        let main_hwnd = gui.main;
        let set = gui.set.clone();
        let ctl = gui.ctl.clone();
        std::thread::spawn(move || {
            let mut handles = Vec::new();
            if cfgv.video {
                let vc = video::VideoConfig {
                    host: cfgv.host.clone(),
                    port: cfgv.port,
                    width: cfgv.width,
                    height: cfgv.height,
                    bgr: cfgv.bgr,
                    camera: if cfgv.camera.is_empty() { None } else { Some(cfgv.camera.clone()) },
                    quality: set.quality,
                    ctl_slot: Some(ctl.clone()),
                    dry_run: false,
                    preview_path: None,
                    preview_slot: Some(preview.clone()),
                    status_slot: Some(status.clone()),
                };
                let s = stop.clone();
                handles.push(std::thread::spawn(move || {
                    if let Err(e) = video::run(vc, s) {
                        eprintln!("[video] fatal: {}", e);
                    }
                }));
            }
            if cfgv.audio {
                let ac = audio::AudioConfig {
                    host: cfgv.host.clone(),
                    port: cfgv.port,
                    rate: 16_000,
                    boost: 100,
                    dry_run: false,
                    wav_path: None,
                    status_slot: Some(status.clone()),
                };
                let s = stop.clone();
                handles.push(std::thread::spawn(move || {
                    if let Err(e) = audio::run(ac, s) {
                        eprintln!("[audio] fatal: {}", e);
                    }
                }));
            }
            for h in handles {
                let _ = h.join();
            }
            running.store(false, Ordering::Relaxed);
            *status.lock().unwrap() = tr("Disconnected", "已断开");
            unsafe { PostMessageW(main_hwnd, WM_APP_DONE, gen, 0) };
        });
    }); }
}

fn stop_session() {
    GUI.with(|g| {
        if let Some(gui) = g.borrow_mut().as_mut() {
            gui.stop.store(true, Ordering::Relaxed);
        }
    });
}

fn reconnect_session() {
    GUI.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(gui) = g.as_mut() {
            if gui.running.load(Ordering::Relaxed) {
                gui.reconnect = true;
                gui.stop.store(true, Ordering::Relaxed);
                *gui.status.lock().unwrap() = tr("Reconnecting...", "正在重连...");
            } else {
                *gui.status.lock().unwrap() = tr("Not connected", "未连接");
            }
        }
    });
}

pub(crate) fn dbg_log(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true)
        .open(std::env::temp_dir().join("phonelink_dbg.log")) {
        let _ = writeln!(f, "{}", line);
    }
}

// ---------------------------------------------------------------- folder picker
#[repr(C)]
struct BROWSEINFOW {
    hwndOwner: HWND,
    pidlRoot: *const c_void,
    pszDisplayName: *mut u16,
    lpszTitle: *const u16,
    ulFlags: u32,
    lpfn: *const c_void,
    lParam: isize,
    iImage: c_int,
}

/// Native "Choose folder" dialog (SHBrowseForFolderW), loaded dynamically so
/// we don't depend on shell32 import libraries at link time.
unsafe fn browse_folder(owner: HWND) -> Option<String> {
    // shell32/ole32 are not mapped into a bare Win32 GUI process, so they
    // must be loaded explicitly. Both references are released again before
    // returning - a leaked loader refcount keeps the module mapped forever.
    let shell = LoadLibraryW(wide("shell32.dll").as_ptr());
    if shell == 0 {
        return None;
    }
    let ole = LoadLibraryW(wide("ole32.dll").as_ptr());
    if ole == 0 {
        FreeLibrary(shell);
        return None;
    }
    let result = browse_folder_inner(owner, shell, ole);
    FreeLibrary(ole);
    FreeLibrary(shell);
    result
}

unsafe fn browse_folder_inner(owner: HWND, shell: HINSTANCE, ole: HINSTANCE) -> Option<String> {
    let browse: unsafe extern "system" fn(*mut BROWSEINFOW) -> *mut c_void =
        std::mem::transmute(GetProcAddress(shell, b"SHBrowseForFolderW\0".as_ptr()));
    let get_path: unsafe extern "system" fn(*const c_void, *mut u16) -> c_int =
        std::mem::transmute(GetProcAddress(shell, b"SHGetPathFromIDListW\0".as_ptr()));
    let free: unsafe extern "system" fn(*mut c_void) =
        std::mem::transmute(GetProcAddress(ole, b"CoTaskMemFree\0".as_ptr()));
    if browse as usize == 0 || get_path as usize == 0 || free as usize == 0 {
        return None;
    }
    let mut display = [0u16; 260];
    let title = wide(&tr("Choose snapshot folder", "选择截图目录"));
    let mut bi: BROWSEINFOW = std::mem::zeroed();
    bi.hwndOwner = owner;
    bi.pszDisplayName = display.as_mut_ptr();
    bi.lpszTitle = title.as_ptr();
    // BIF_RETURNONLYFSDIRS | BIF_EDITBOX | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON
    bi.ulFlags = 0x0001 | 0x0010 | 0x0040 | 0x0200;
    let pidl = browse(&mut bi);
    if pidl.is_null() {
        return None;
    }
    let mut path = [0u16; 260];
    let ok = get_path(pidl, path.as_mut_ptr());
    free(pidl);
    if ok == 0 {
        return None;
    }
    let len = (0..260).find(|&i| path[i] == 0).unwrap_or(260);
    Some(String::from_utf16_lossy(&path[..len]))
}

unsafe fn st(h: HWND, s: &str) {
    let w = wide(s);
    SetWindowTextW(h, w.as_ptr());
}

/// Mode description shown under the radios, for the currently checked radio.
unsafe fn mode_label_text() -> String {
    GUI.with(|g| {
        let b = g.borrow();
        let gui = match b.as_ref() {
            Some(x) => x,
            None => return String::new(),
        };
        match SEG_SEL.with(|s| s.get()) {
            1 => tr("Connect over USB (adb forward)", "通过 USB 连接（adb 转发）"),
            2 => tr("WiFi Server: phone dials this PC", "WiFi 服务器：手机拨入本机"),
            _ => tr("Connect over WiFi (LAN)", "通过 WiFi 连接（局域网）"),
        }
    })
}

/// Re-apply every control caption for the active language.
fn apply_texts() {
    GUI.with(|g| {
        let b = g.borrow();
        let gui = match b.as_ref() {
            Some(x) => x,
            None => return,
        };
        unsafe {
            // main window
            st(GetDlgItemRaw(gui.main, IDC_LABEL_CONTROLS), &tr("PhoneLink Controls", "PhoneLink 控制"));
            st(GetDlgItemRaw(gui.main, IDC_SNAPSHOT), &tr("Snap", "截图"));
            st(GetDlgItemRaw(gui.main, IDC_STOP), &tr("Stop", "停止"));
            st(GetDlgItemRaw(gui.main, 2104), &tr("Pro Controls:", "专业控制："));
            st(GetDlgItemRaw(gui.main, IDC_ZOUT), "-");
            st(GetDlgItemRaw(gui.main, IDC_ZIN), "+");
            st(GetDlgItemRaw(gui.main, IDC_LED), "LED");
            st(GetDlgItemRaw(gui.main, IDC_AF), "AF");
            st(GetDlgItemRaw(gui.main, IDC_SWITCH), &tr("Cam", "切镜"));
            st(GetDlgItemRaw(gui.main, IDC_RECONNECT), &tr("Re", "重连"));
            st(GetDlgItemRaw(gui.main, IDC_SETTINGS), "...");
            st(gui.statusbar, &format!("PhoneLink v{} · {}", APP_VERSION,
                if DARK.with(|d| d.get()) { tr("dark", "深色") } else { tr("light", "浅色") }));
            // keep hover tooltips in the active language
            for id in [IDC_SNAPSHOT, IDC_STOP, IDC_ZOUT, IDC_ZIN, IDC_LED, IDC_AF,
                       IDC_SWITCH, IDC_RECONNECT, IDC_SETTINGS] {
                update_tooltip(GetDlgItemRaw(gui.main, id), &tooltip_text(id));
            }

            // connect dialog
            st(gui.dialog, &tr("Connect", "连接"));
            // segmented control labels are owner-drawn; repaint the dialog
            InvalidateRect(gui.dialog, std::ptr::null(), 0);
            st(GetDlgItemRaw(gui.dialog, IDC_LABEL_MODE), &mode_label_text());
            st(GetDlgItemRaw(gui.dialog, 2102), &tr("Camera", "摄像头"));
            st(GetDlgItemRaw(gui.dialog, 2103), &tr("Quality", "画质"));
            st(GetDlgItemRaw(gui.dialog, 2100), &tr("Device IP", "设备 IP"));
            st(GetDlgItemRaw(gui.dialog, 2101), &tr("Port", "端口"));
            st(GetDlgItemRaw(gui.dialog, IDC_VIDEO), &tr("Video", "视频"));
            st(GetDlgItemRaw(gui.dialog, IDC_AUDIO), &tr("Audio", "音频"));
            st(GetDlgItemRaw(gui.dialog, IDC_START), &tr("Start", "开始"));
            // camera combo items (Back / Front)
            let cb = GetDlgItemRaw(gui.dialog, IDC_CAMERA);
            let sel = SendMessageW(cb, 0x0147, 0, 0); // CB_GETCURSEL
            SendMessageW(cb, 0x014B, 0, 0); // CB_RESETCONTENT
            SendMessageW(cb, 0x0143, 0, wide(&tr("Back", "后置")).as_ptr() as isize);
            SendMessageW(cb, 0x0143, 0, wide(&tr("Front", "前置")).as_ptr() as isize);
            if sel >= 0 {
                SendMessageW(cb, 0x014E, sel as usize, 0); // CB_SETCURSEL
            }

            // settings dialog
            st(gui.setdlg, &tr("Settings", "设置"));
            st(GetDlgItemRaw(gui.setdlg, 2105), &tr("Snapshot folder (empty = exe dir):", "截图目录（空=exe 目录）："));
            st(GetDlgItemRaw(gui.setdlg, IDC_SET_MIRROR), &tr("Mirror preview", "镜像预览"));
            st(GetDlgItemRaw(gui.setdlg, 2106), &tr("JPEG quality:", "JPEG 质量："));
            st(GetDlgItemRaw(gui.setdlg, IDC_LABEL_LANG), &tr("Language", "语言"));
            st(GetDlgItemRaw(gui.setdlg, IDC_SET_DARK), &tr("Dark theme", "深色主题"));
            st(GetDlgItemRaw(gui.setdlg, IDC_SET_SAVE), &tr("Save", "保存"));
            st(GetDlgItemRaw(gui.setdlg, IDC_SET_BROWSE), &tr("Browse...", "浏览..."));
            st(GetDlgItemRaw(gui.setdlg, IDCANCEL), &tr("Close", "关闭"));
        }
    });
}

/// Re-apply all colors for the active theme and repaint every window.
fn apply_theme() {
    invalidate_bg_brush();
    GUI.with(|g| {
        if let Some(gui) = g.borrow().as_ref() {
            unsafe {
                apply_dwm_chrome(gui.main);
                apply_dwm_chrome(gui.dialog);
                apply_dwm_chrome(gui.setdlg);
                theme_combos();
                InvalidateRect(gui.main, std::ptr::null(), 1);
                InvalidateRect(gui.dialog, std::ptr::null(), 1);
                InvalidateRect(gui.setdlg, std::ptr::null(), 1);
            }
        }
    });
}

fn send_ctl_cmd(cmd: &str) {
    GUI.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(gui) = g.as_mut() {
            let has = gui.ctl.lock().unwrap().is_some();
            if !has {
                *gui.status.lock().unwrap() = tr("[ctl] not connected", "[ctl] 未连接");
                return;
            }
            match video::ctl_send(&gui.ctl, cmd) {
                Ok(_) => {
                    let label = match cmd {
                        "torch" => tr("LED toggled", "已切换 LED"),
                        "af" => tr("Autofocus triggered", "已触发自动对焦"),
                        "switch" => tr("Camera switch requested", "已请求切换摄像头"),
                        _ => cmd.to_string(),
                    };
                    *gui.status.lock().unwrap() = format!("[ctl] {}", label);
                }
                Err(e) => { *gui.status.lock().unwrap() = format!("[ctl] {}", e); }
            }
        }
    });
}

fn open_settings() {
    GUI.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(gui) = g.as_mut() {
            unsafe {
                let s = gui.set.clone();
                let w = wide(&s.dir);
                SetWindowTextW(GetDlgItemRaw(gui.setdlg, IDC_SET_DIR), w.as_ptr());
                // owner-draw switches/segmented controls keep their state in
                // thread_locals: sync them from the persisted settings on open
                TOG_MIRROR.with(|t| t.set(s.mirror));
                TOG_DARK.with(|t| t.set(s.dark));
                SEG2_SEL.with(|t| t.set(u8::from(s.jpeg)));
                let idx = [60u16, 70, 85, 95].iter().position(|&q| q == s.quality).unwrap_or(2);
                SendMessageW(GetDlgItemRaw(gui.setdlg, IDC_SET_QUALITY), 0x014E, idx, 0);
                SendMessageW(GetDlgItemRaw(gui.setdlg, IDC_SET_LANG), 0x014E, s.lang as usize, 0);
                InvalidateRect(gui.setdlg, std::ptr::null(), 0);
                ShowWindow(gui.setdlg, SW_SHOW);
                BringWindowToTop(gui.setdlg);
                SetForegroundWindow(gui.setdlg);
            }
        }
    });
}

fn save_settings(setdlg: HWND) {
    GUI.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(gui) = g.as_mut() {
            unsafe {
                let dir = get_text(GetDlgItemRaw(setdlg, IDC_SET_DIR));
                let jpg = SEG2_SEL.with(|s| s.get()) == 1;
                let mirror = TOG_MIRROR.with(|t| t.get());
                let qsel = SendMessageW(GetDlgItemRaw(setdlg, IDC_SET_QUALITY), 0x0147, 0, 0);
                let q = [60u16, 70, 85, 95].get(qsel as usize).copied().unwrap_or(85);
                let lsel = SendMessageW(GetDlgItemRaw(setdlg, IDC_SET_LANG), 0x0147, 0, 0);
                let lang = if lsel == 1 { 1u8 } else { 0u8 };
                let dark = TOG_DARK.with(|t| t.get());
                let lang_changed = lang != gui.set.lang;
                let theme_changed = dark != gui.set.dark;
                gui.set = Settings {
                    dir: dir.trim().to_string(),
                    jpeg: jpg,
                    mirror,
                    quality: q,
                    lang,
                    dark,
                };
                gui.set.save();
                if theme_changed {
                    DARK.with(|d| d.set(gui.set.dark));
                    apply_theme();
                }
                if lang_changed {
                    LANG.with(|l| l.set(gui.set.lang));
                    apply_texts();
                }
                *gui.status.lock().unwrap() = format!(
                    "[settings] {}",
                    tr(
                        &format!("saved: quality {}{}, mirror={}", gui.set.quality,
                            if gui.set.jpeg { ", JPEG" } else { ", BMP" }, gui.set.mirror),
                        &format!("已保存：质量 {}，{}，镜像={}", gui.set.quality,
                            if gui.set.jpeg { "JPEG" } else { "BMP" }, gui.set.mirror),
                    )
                );
            }
        }
    });
}

/// Flip packed 24-bit rows horizontally (mirror preview).
fn flip_h(data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let w = w as usize;
    let h = h as usize;
    let mut out = vec![0u8; data.len()];
    for y in 0..h {
        let row = &data[y * w * 3..(y + 1) * w * 3];
        for (x, px) in row.chunks_exact(3).enumerate() {
            let dx = w - 1 - x;
            out[y * w * 3 + dx * 3..y * w * 3 + dx * 3 + 3].copy_from_slice(px);
        }
    }
    out
}

fn snapshot() {
    GUI.with(|g| {
        let mut g = g.borrow_mut();
        let gui = match g.as_mut() {
            Some(x) => x,
            None => return,
        };
        let frame = gui.preview.lock().unwrap().clone();
        let set = gui.set.clone();
        if let Some(f) = frame {
            // convert to RGB for the BMP file (mirror applied if enabled)
            let w = f.w as usize;
            let mut rgb = Vec::with_capacity(f.data.len());
            for row in 0..f.h as usize {
                let row_px = &f.data[row * w * 3..(row + 1) * w * 3];
                let cols: Vec<&[u8]> = if set.mirror {
                    row_px.chunks_exact(3).rev().collect()
                } else {
                    row_px.chunks_exact(3).collect()
                };
                for px in cols {
                    if f.bgr {
                        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
                    } else {
                        rgb.extend_from_slice(px);
                    }
                }
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let dir = if set.dir.trim().is_empty() {
                std::env::current_dir().unwrap_or_default()
            } else {
                std::path::PathBuf::from(set.dir.trim())
            };
            let _ = std::fs::create_dir_all(&dir);
            let res = if set.jpeg && !f.jpeg.is_empty() {
                let p = dir.join(format!("phonelink_{}.jpg", ts));
                std::fs::write(&p, &f.jpeg).map(|_| p)
            } else {
                let p = dir.join(format!("phonelink_{}.bmp", ts));
                video::save_bmp(p.to_str().unwrap_or("snapshot.bmp"), &rgb, f.w, f.h).map(|_| p)
            };
            match res {
                Ok(p) => {
                    *gui.status.lock().unwrap() =
                        format!("[snapshot] {}", tr(&format!("saved {}", p.display()),
                                                    &format!("已保存 {}", p.display())));
                }
                Err(e) => {
                    *gui.status.lock().unwrap() =
                        format!("[snapshot] {}: {}", tr("error", "错误"), e);
                }
            }
        } else {
            *gui.status.lock().unwrap() = tr("[snapshot] no frame yet", "[截图] 暂无画面");
        }
    });
}

fn GetDlgItemRaw(dlg: HWND, id: isize) -> HWND {
    unsafe { GetDlgItem(dlg, id as c_int) }
}

// Actually import GetDlgItem properly:
#[link(name = "user32")]
extern "system" {
    fn GetDlgItem(hDlg: HWND, nIDDlgItem: c_int) -> HWND;
    fn GetDlgCtrlID(hWnd: HWND) -> c_int;
}

// ---------------------------------------------------------------- paint
/// Preview card geometry inside the main window client area.
/// Card padding 12, top margin 12, controls block 188 from the bottom.
fn preview_rect(rc: &RECT) -> RECT {
    RECT {
        left: 12,
        top: 16,
        right: rc.right - 12,
        bottom: rc.bottom - 188, // action rows + two-line status bar below
    }
}

unsafe fn draw_preview(hdc: HDC, rc: &RECT) {
    // rounded black card (SwiftUI: RoundedRectangle(cornerRadius: 12))
    let card = CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, 24, 24);
    let bgb = CreateSolidBrush(theme_preview_bg());
    FillRgn(hdc, card, bgb);
    DeleteObject(bgb);
    DeleteObject(card);
    // clip the video into the card so the corners stay rounded.
    // SelectClipRgn returns the PREVIOUS clip region; that handle now
    // belongs to us and must be restored and deleted, otherwise every
    // repaint leaks one region (GDIObjectLeak -> WER kills the process).
    let saved_rgn = CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, 24, 24);
    let old_rgn = SelectClipRgn(hdc, saved_rgn);

    let (frame, mirror) = GUI.with(|g| {
        let g = g.borrow();
        match g.as_ref() {
            Some(gui) => (gui.preview.lock().unwrap().clone(), gui.set.mirror),
            None => (None, false),
        }
    });

    match frame {
        Some(f) if !f.data.is_empty() => {
            let vw = rc.right - rc.left - 16;
            let vh = rc.bottom - rc.top - 16;
            let scale = (vw as f64 / f.w as f64).min(vh as f64 / f.h as f64);
            let dw = (f.w as f64 * scale) as c_int;
            let dh = (f.h as f64 * scale) as c_int;
            let dx = rc.left + (vw - dw) / 2 + 8;
            let dy = rc.top + (vh - dh) / 2 + 8;

            // Zero-copy in the common path (BGR frame, no mirror): draw straight
            // from the Arc. Allocate only when flipping / converting.
            let owned: Vec<u8>;
            let data: &[u8] = if mirror {
                owned = if f.bgr {
                    flip_h(&f.data, f.w, f.h)
                } else {
                    let c: Vec<u8> = f.data.chunks_exact(3)
                        .flat_map(|p| [p[2], p[1], p[0]]).collect();
                    flip_h(&c, f.w, f.h)
                };
                &owned
            } else if f.bgr {
                &f.data
            } else {
                owned = f.data.chunks_exact(3)
                    .flat_map(|p| [p[2], p[1], p[0]]).collect();
                &owned
            };
            let bi = BITMAPINFOHEADER {
                biSize: 40,
                biWidth: f.w as c_int,
                biHeight: -(f.h as c_int), // top-down
                biPlanes: 1,
                biBitCount: 24,
                biCompression: 0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            // HALFTONE = bilinear-ish interpolation; default BLACKONWHITE mode
            // drops whole rows/columns and makes low-res previews look blocky.
            SetStretchBltMode(hdc, 4 /* HALFTONE */);
            SetBrushOrgEx(hdc, 0, 0, std::ptr::null_mut());
            StretchDIBits(
                hdc, dx, dy, dw, dh, 0, 0, f.w as c_int, f.h as c_int,
                data.as_ptr() as *const c_void, &bi, DIB_RGB_COLORS, SRCCOPY,
            );
        }
        _ => {
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, theme_secondary_text());
            let msg = wide(&tr("No signal - connect to start", "无信号 - 请连接设备"));
            let mut trc = *rc;
            DrawTextW(
                hdc, msg.as_ptr(), (msg.len() - 1) as c_int, &mut trc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
    }
    // Tear the clip down in the order Win32 requires (this is the pattern
    // from the MSDN SelectClipRgn sample):
    //   1. select the OLD region back  -> our region is now detached
    //   2. delete our region           -> it is no longer in use by the DC
    //
    // Skipping step 1 and deleting the region while it is still selected
    // makes DeleteObject fail, leaking one region per repaint - which is
    // what triggered the GDIObjectLeak kills.
    SelectClipRgn(hdc, old_rgn);
    DeleteObject(saved_rgn);
}

/// Double-buffered paint of the whole main window: compose everything in a
/// memory DC, then blit once. Kills the flicker completely.
unsafe fn paint_main(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        EndPaint(hwnd, &ps);
        return;
    }

    // (re)create the backing buffer when the size changed
    MEM_DC.with(|m| {
        let mut m = m.borrow_mut();
        let (dc, bmp, bw, bh) = *m;
        if dc == 0 || bw != w || bh != h {
            if dc != 0 {
                DeleteDC(dc);
                DeleteObject(bmp);
            }
            let ndc = CreateCompatibleDC(hdc);
            let nbmp = CreateCompatibleBitmap(hdc, w, h);
            SelectObject(ndc, nbmp);
            *m = (ndc, nbmp, w, h);
        }
    });

    let (memdc, _, _, _) = MEM_DC.with(|m| *m.borrow());

    // compose: background + preview card
    FillRect(memdc, &rc, bg_brush());
    let prev = preview_rect(&rc);
    draw_preview(memdc, &prev);

    // one blit to the screen - no intermediate erase visible
    BitBlt(hdc, 0, 0, w, h, memdc, 0, 0, SRCCOPY);
    EndPaint(hwnd, &ps);
}

// ---------------------------------------------------------------- wndproc
/// Shared WM_DRAWITEM handler for all owner-drawn buttons. Returns the
/// wndproc result (1 = handled).
unsafe fn handle_drawitem(lp: isize) -> isize {
    let dis = lp as *const DRAWITEMSTRUCT;
    if dis.is_null() {
        return 0;
    }
    if (*dis).CtlType == ODT_COMBOBOX {
        draw_combo(&*dis);
        return 1;
    }
    if (*dis).CtlType != ODT_BUTTON {
        return 0;
    }
    let id = (*dis).CtlID as isize;
    // iOS toggles first (need live state)
    match id {
        IDC_VIDEO => {
            draw_switch(&*dis, TOG_VIDEO.with(|t| t.get()));
            return 1;
        }
        IDC_AUDIO => {
            draw_switch(&*dis, TOG_AUDIO.with(|t| t.get()));
            return 1;
        }
        IDC_SET_MIRROR => {
            draw_switch(&*dis, TOG_MIRROR.with(|t| t.get()));
            return 1;
        }
        IDC_SET_DARK => {
            draw_switch(&*dis, TOG_DARK.with(|t| t.get()));
            return 1;
        }
        IDC_SEG2 => {
            draw_segmented2((*dis).hDC, (*dis).rcItem);
            return 1;
        }
        _ => {}
    }
    let txt = match id {
        IDC_SNAPSHOT => tr("Snap", "截图"),
        IDC_STOP => tr("Stop", "停止"),
        IDC_ZOUT => "-".to_string(),
        IDC_ZIN => "+".to_string(),
        IDC_LED => "LED".to_string(),
        IDC_AF => "AF".to_string(),
        IDC_SWITCH => tr("Cam", "切镜"),
        IDC_RECONNECT => tr("Re", "重连"),
        IDC_SETTINGS => "...".to_string(),
        IDC_START => tr("Start", "开始"),
        IDC_SET_SAVE => tr("Save", "保存"),
        IDC_SET_BROWSE => tr("Browse...", "浏览..."),
        IDCANCEL => tr("Close", "关闭"),
        IDC_SEG => {
            draw_segmented((*dis).hDC, (*dis).rcItem, (*dis).itemState);
            return 1;
        }
        _ => String::new(),
    };
    if !txt.is_empty() {
        let kind: u8 = if id == IDC_START { 1 } else { 0 }; // Start = accent fill
        draw_owner_button((*dis).hDC, (*dis).rcItem, (*dis).itemState,
            (*dis).itemState & ODS_DISABLED != 0, &txt, kind);
    }
    1
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_PAINT => {
            paint_main(hwnd);
            0
        }
        WM_TIMER => {
            // fps measurement + status refresh
            let mut repaint = false;
            GUI.with(|g| {
                let mut g = g.borrow_mut();
                if let Some(gui) = g.as_mut() {
                    let cur = gui.preview.lock().unwrap().as_ref().map(|f| f.seq).unwrap_or(gui.last_seq);
                    if cur != gui.last_seq {
                        gui.last_seq = cur;
                        gui.fps_count += 1;
                        repaint = true;
                    }
                    let el = gui.fps_t0.elapsed().as_secs_f64();
                    if el >= 2.0 {
                        gui.fps = gui.fps_count as f64 / el;
                        gui.fps_count = 0;
                        gui.fps_t0 = std::time::Instant::now();
                        let st = gui.status.lock().unwrap().clone();
                        let mut line = st.clone();
                        if gui.running.load(Ordering::Relaxed) && gui.fps > 0.0 {
                            line = format!("{}  |  {}", st,
                                tr(&format!("preview {:.1} fps", gui.fps),
                                   &format!("预览 {:.1} fps", gui.fps)));
                        }
                        let w = wide(&line);
                        SetWindowTextW(gui.statusbar, w.as_ptr());
                        let title = if gui.running.load(Ordering::Relaxed) {
                            format!("PhoneLink v{} - {} ({}:{})",
                                APP_VERSION, tr("Streaming", "推流中"), gui.cfg.host, gui.cfg.port)
                        } else {
                            format!("PhoneLink v{}", APP_VERSION)
                        };
                        let wt = wide(&title);
                        SetWindowTextW(gui.main, wt.as_ptr());
                    }
                }
            });
            if repaint {
                // only invalidate the preview card - the rest of the window
                // is static while streaming (children repaint themselves)
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let prev = preview_rect(&rc);
                InvalidateRect(hwnd, &prev, 0);
            }
            0
        }
        WM_DRAWITEM => {
            handle_drawitem(lp)
        }
        WM_COMMAND => {
            // raw (non-dialog) window proc: lParam = control hwnd, HIWORD(wParam) = notif code
            let id = unsafe { GetDlgCtrlID(lp as HWND) } as isize;
            let code = (wp >> 16) & 0xFFFF;
            if code == 0 {
                match id {
                    IDC_SNAPSHOT => snapshot(),
                    IDC_STOP => stop_session(),
                    IDC_ZOUT => send_ctl_cmd("zoomout"),
                    IDC_ZIN => send_ctl_cmd("zoomin"),
                    IDC_LED => send_ctl_cmd("torch"),
                    IDC_AF => send_ctl_cmd("af"),
                    IDC_SWITCH => send_ctl_cmd("switch"),
                    IDC_RECONNECT => reconnect_session(),
                    IDC_SETTINGS => open_settings(),
                    _ => {}
                }
            }
            0
        }
        WM_APP_DONE => {
            let mut rec = false;
            let stale = GUI.with(|g| {
                g.borrow().as_ref().map(|gui| wp as u64 != gui.gen).unwrap_or(true)
            });
            if stale { return 0; }
            GUI.with(|g| {
                if let Some(gui) = g.borrow_mut().as_mut() {
                    if gui.reconnect {
                        gui.reconnect = false;
                        rec = true;
                    } else {
                        ShowWindow(gui.dialog, SW_SHOW);
                        BringWindowToTop(gui.dialog);
                        SetForegroundWindow(gui.dialog);
                    }
                }
            });
            if rec {
                start_session(hwnd);
            }
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_APP_STATUS => 0,
        WM_CTLCOLORBTN => {
            // owner-draw buttons erase with the window background so the
            // corners outside the rounded fill blend in
            unsafe { bg_brush() as isize }
        }
        WM_CTLCOLORSTATIC => {
            // wParam = control HDC, lParam = control HWND
            unsafe {
                SetBkMode(wp as HDC, TRANSPARENT);
                // captions and the status bar use secondaryLabel
                let ctl_id = GetDlgCtrlID(lp as HWND) as isize;
                let txt = if ctl_id == IDC_STATUSBAR {
                    theme_secondary_text()
                } else {
                    theme_text()
                };
                SetTextColor(wp as HDC, txt);
                bg_brush() as isize
            }
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            stop_session();
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn dialog_wndproc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_CLOSE => {
            let is_set = GUI.with(|g| {
                g.borrow().as_ref().map(|gui| gui.setdlg == hwnd).unwrap_or(false)
            });
            if is_set {
                ShowWindow(hwnd, SW_HIDE);
            } else {
                GUI.with(|g| {
                    if let Some(gui) = g.borrow_mut().as_mut() {
                        if gui.running.load(Ordering::Relaxed) {
                            ShowWindow(hwnd, SW_HIDE);
                        } else {
                            DestroyWindow(gui.main);
                        }
                    }
                });
            }
            0
        }
        WM_COMMAND => {
            // children created via CreateWindowExW: WM_COMMAND lParam = child hwnd
            let id = unsafe { GetDlgCtrlID(lp as HWND) } as isize;
            let code = (wp >> 16) & 0xFFFF;
            if code == 7 {
                // CBN_DROPDOWN: snapshot the committed selection before the
                // list starts following the mouse
                match id {
                    IDC_CAMERA | IDC_RESOLUTION | IDC_SET_QUALITY | IDC_SET_LANG => {
                        snapshot_committed(lp as HWND);
                    }
                    _ => {}
                }
            } else if code == 1 && id == IDC_SET_LANG {
                // CBN_SELCHANGE: apply language immediately
                let lsel = unsafe { SendMessageW(lp as HWND, 0x0147, 0, 0) };
                let lang = if lsel == 1 { 1u8 } else { 0u8 };
                LANG.with(|l| l.set(lang));
                GUI.with(|g| {
                    if let Some(gui) = g.borrow_mut().as_mut() {
                        gui.set.lang = lang;
                        gui.set.save();
                    }
                });
                apply_texts();
            }
            match id {
                IDC_START => start_session(hwnd),
                IDC_SET_SAVE => {
                    save_settings(hwnd);
                    ShowWindow(hwnd, SW_HIDE);
                }
                IDCANCEL => {
                    ShowWindow(hwnd, SW_HIDE);
                }
                IDC_SEG => {
                    // segmented control click: map cursor x -> segment
                    let seg = unsafe { seg_hit(lp as HWND) };
                    SEG_SEL.with(|s| s.set(seg));
                    DISC_SEG.store(seg, Ordering::Relaxed);
                    unsafe {
                        let lm = GetDlgItemRaw(hwnd, IDC_LABEL_MODE);
                        let txt = mode_label_text();
                        let w = wide(&txt);
                        SetWindowTextW(lm, w.as_ptr());
                        InvalidateRect(lp as HWND, std::ptr::null(), 0);
                    }
                }
                IDC_SEG2 => {
                    let seg = unsafe { seg_hit2(lp as HWND) };
                    SEG2_SEL.with(|s| s.set(seg));
                    unsafe { InvalidateRect(lp as HWND, std::ptr::null(), 0); }
                }
                IDC_VIDEO => {
                    TOG_VIDEO.with(|t| t.set(!t.get()));
                    unsafe { InvalidateRect(lp as HWND, std::ptr::null(), 0); }
                }
                IDC_AUDIO => {
                    TOG_AUDIO.with(|t| t.set(!t.get()));
                    unsafe { InvalidateRect(lp as HWND, std::ptr::null(), 0); }
                }
                IDC_SET_MIRROR => {
                    TOG_MIRROR.with(|t| t.set(!t.get()));
                    unsafe { InvalidateRect(lp as HWND, std::ptr::null(), 0); }
                }
                IDC_SET_DARK => {
                    // apply immediately (iOS Settings toggle behavior)
                    let dark = !TOG_DARK.with(|t| t.get());
                    TOG_DARK.with(|t| t.set(dark));
                    DARK.with(|d| d.set(dark));
                    GUI.with(|g| {
                        if let Some(gui) = g.borrow_mut().as_mut() {
                            gui.set.dark = dark;
                            gui.set.save();
                        }
                    });
                    apply_theme();
                    unsafe { InvalidateRect(lp as HWND, std::ptr::null(), 0); }
                }
                IDC_SET_BROWSE => {
                    unsafe {
                        if let Some(path) = browse_folder(hwnd) {
                            let w = wide(&path);
                            SetWindowTextW(GetDlgItemRaw(hwnd, IDC_SET_DIR), w.as_ptr());
                        }
                    }
                }
                _ => {}
            }
            0
        }
        WM_DRAWITEM => {
            unsafe { handle_drawitem(lp) }
        }
        WM_CTLCOLOREDIT => {
            // themed edit background (SwiftUI: rounded field on systemBackground)
            unsafe {
                SetBkMode(wp as HDC, TRANSPARENT);
                SetTextColor(wp as HDC, theme_text());
                field_brush() as isize
            }
        }
        WM_CTLCOLORLISTBOX => {
            // combo dropdown list / selection field
            unsafe {
                SetBkMode(wp as HDC, TRANSPARENT);
                SetTextColor(wp as HDC, theme_text());
                field_brush() as isize
            }
        }
        WM_ERASEBKGND => {
            // theme-aware dialog background (wParam = HDC)
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            FillRect(wp as HDC, &rc, bg_brush());
            1
        }
        WM_CTLCOLORBTN => {
            unsafe { bg_brush() as isize }
        }
        WM_CTLCOLORSTATIC => {
            unsafe {
                SetBkMode(wp as HDC, TRANSPARENT);
                SetTextColor(wp as HDC, theme_text());
                bg_brush() as isize
            }
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------- builder
/// Single UDP discovery listener on 4748 shared by all connection modes.
/// - WiFi Server mode (2): answers the phone's PHONELINK_DISCOVER so it dials
///   this PC automatically (zero IP, zero adb).
/// - WiFi Client mode (0): auto-fills the phone's LAN IP into the IP field.
fn start_discovery(dlg: HWND) {
    std::thread::spawn(move || {
        use std::net::UdpSocket;
        let Ok(sock) = UdpSocket::bind(("0.0.0.0", 4748)) else { return; };
        let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(300)));
        let mut buf = [0u8; 128];
        loop {
            if let Ok((n, peer)) = sock.recv_from(&mut buf) {
                if !buf[..n].starts_with(b"PHONELINK_DISCOVER") { continue; }
                let seg = DISC_SEG.load(Ordering::Relaxed);
                if seg == 2 {
                    let port = GUI.with(|g| g.borrow().as_ref().map(|x| x.cfg.port).unwrap_or(4747));
                    let reply = format!("PHONELINK_PC_SERVER:{}", port);
                    let _ = sock.send_to(reply.as_bytes(), peer);
                    dbg_log(&format!("[discover] replied to {}", peer));
                } else if seg == 0 {
                    unsafe {
                        let ed = GetDlgItemRaw(dlg, IDC_IP);
                        let w = wide(&peer.ip().to_string());
                        SetWindowTextW(ed, w.as_ptr());
                    }
                    dbg_log(&format!("[discover] phone IP -> {}", peer.ip()));
                }
            }
        }
    });
}

pub fn run_gui() {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_main = wide("PhoneLinkMain");
        let cls_dlg = wide("PhoneLinkDialog");

        // load persisted UI prefs into the thread-locals before building
        let s0 = Settings::load();
        LANG.with(|l| l.set(s0.lang));
        DARK.with(|d| d.set(s0.dark));

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: main_wndproc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: 0,
            hCursor: LoadCursorW(0, IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as HANDLE,
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_main.as_ptr(),
        };
        RegisterClassW(&wc);
        let wc2 = WNDCLASSW {
            style: CS_HREDRAW,
            lpfnWndProc: dialog_wndproc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: 0,
            hCursor: LoadCursorW(0, IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as HANDLE,
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_dlg.as_ptr(),
        };
        RegisterClassW(&wc2);

        let main = CreateWindowExW(
            0, cls_main.as_ptr(), wide(&format!("PhoneLink v{}", APP_VERSION)).as_ptr(),
            WS_OVERLAPPEDWINDOW, 120, 80, 420, 600,
            0, std::ptr::null_mut(), hinst, std::ptr::null_mut(),
        );
        apply_dwm_chrome(main);
        // "PL" icon for the taskbar; caption icon is masked in WM_NCPAINT
        let small_pl = pl_icon(16);
        let big_pl = pl_icon(32);
        APP_ICON_SMALL.with(|c| c.set(small_pl));
        APP_ICON_BIG.with(|c| c.set(big_pl));
        SendMessageW(main, WM_SETICON, ICON_SMALL, small_pl as isize);
        SendMessageW(main, WM_SETICON, ICON_BIG, big_pl as isize);

        // children on main - SwiftUI layout: preview card, action rows
        // (version now lives in the window title bar)
        // action row
        let snap = create_child(main, "BUTTON", &tr("Snap", "截图"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 386, 70, 34, IDC_SNAPSHOT);
        set_font(snap, font_button());
        let stopb = create_child(main, "BUTTON", &tr("Stop", "停止"), BS_OWNERDRAW | WS_TABSTOP, 0, 94, 386, 70, 34, IDC_STOP);
        set_font(stopb, font_button());
        // pro controls strip
        let pro_label = create_child(main, "STATIC", &tr("Pro Controls", "专业控制"), SS_LEFT, 0, 16, 426, 150, 18, 2104);
        set_font(pro_label, font_caption());
        let pro_defs: Vec<(String, isize)> = vec![
            ("-".into(), IDC_ZOUT),
            ("+".into(), IDC_ZIN),
            ("LED".into(), IDC_LED),
            ("AF".into(), IDC_AF),
            (tr("Cam", "切镜"), IDC_SWITCH),
            (tr("Re", "重连"), IDC_RECONNECT),
            ("...".into(), IDC_SETTINGS),
        ];
        let mut px = 16;
        for (label, id) in pro_defs.iter() {
            let b = create_child(main, "BUTTON", label, BS_OWNERDRAW | WS_TABSTOP, 0, px, 448, 38, 30, *id);
            set_font(b, font_caption());
            px += 42;
        }
        // status line: two lines tall so long [video]/[audio] stats wrap
        let statusbar = create_child(
            main, "STATIC", "PhoneLink", SS_LEFT, 0, 16, 490, 388, 44, IDC_STATUSBAR,
        );
        set_font(statusbar, font_caption());
        // register hover tooltips for every action button (request #1)
        for (label, id) in pro_defs.iter() {
            let h = GetDlgItemRaw(main, *id);
            add_tooltip(main, h, &tooltip_text(*id));
        }
        add_tooltip(main, GetDlgItemRaw(main, IDC_SNAPSHOT), &tooltip_text(IDC_SNAPSHOT));
        add_tooltip(main, GetDlgItemRaw(main, IDC_STOP), &tooltip_text(IDC_STOP));

        // connect dialog (owned popup) — placed right of the main window so it
        // never covers its title
        let dlg = CreateWindowExW(
            0, cls_dlg.as_ptr(), wide(&tr("Connect", "连接")).as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU, 560, 90, 340, 368,
            main, std::ptr::null_mut(), hinst, std::ptr::null_mut(),
        );
        apply_dwm_chrome(dlg);
        SendMessageW(dlg, WM_SETICON, ICON_SMALL, small_pl as isize);
        SendMessageW(dlg, WM_SETICON, ICON_BIG, big_pl as isize);
        start_discovery(dlg);

        // segmented mode picker (SwiftUI .picker(.segmented)): WiFi / USB / Server
        let seg = create_child(dlg, "BUTTON", "", BS_OWNERDRAW | WS_TABSTOP, 0, 16, 10, 308, 32, IDC_SEG);
        set_font(seg, font_caption());
        let mode = create_child(dlg, "STATIC", &tr("Connect over WiFi (LAN)", "通过 WiFi 连接（局域网）"), SS_CENTER, 0, 16, 48, 308, 18, IDC_LABEL_MODE);
        set_font(mode, font_caption());
        // form rows: label column x=16, field column x=96, field height 24
        let lcam = create_child(dlg, "STATIC", &tr("Camera", "摄像头"), SS_LEFT, 0, 16, 82, 76, 18, 2102);
        set_font(lcam, font_caption());
        let cb_cam = create_child(dlg, "COMBOBOX", "", CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS | WS_TABSTOP, 0, 96, 80, 228, 200, IDC_CAMERA);
        set_ctrl_font(cb_cam);
        SendMessageW(cb_cam, CB_SETITEMHEIGHT, 0, 24);          // dropdown row height
        SendMessageW(cb_cam, CB_SETITEMHEIGHT, usize::MAX, 24); // trigger height
        SendMessageW(cb_cam, 0x0143 /*CB_ADDSTRING*/, 0, wide(&tr("Back", "后置")).as_ptr() as isize);
        SendMessageW(cb_cam, 0x0143, 0, wide(&tr("Front", "前置")).as_ptr() as isize);
        SendMessageW(cb_cam, 0x014E /*CB_SETCURSEL*/, 0, 0);
        let lres = create_child(dlg, "STATIC", &tr("Quality", "画质"), SS_LEFT, 0, 16, 114, 76, 18, 2103);
        set_font(lres, font_caption());
        let cb_res = create_child(dlg, "COMBOBOX", "", CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS | WS_TABSTOP, 0, 96, 112, 228, 200, IDC_RESOLUTION);
        set_ctrl_font(cb_res);
        SendMessageW(cb_res, CB_SETITEMHEIGHT, 0, 24);
        SendMessageW(cb_res, CB_SETITEMHEIGHT, usize::MAX, 24);
        SendMessageW(cb_res, 0x0143 /*CB_ADDSTRING*/, 0, wide("640x480 (VGA)").as_ptr() as isize);
        SendMessageW(cb_res, 0x0143, 0, wide("1280x720 (HD)").as_ptr() as isize);
        SendMessageW(cb_res, 0x0143, 0, wide("1920x1080 (FHD)").as_ptr() as isize);
        SendMessageW(cb_res, 0x014E /*CB_SETCURSEL*/, 0, 0);
        let lip = create_child(dlg, "STATIC", &tr("Device IP", "设备 IP"), SS_LEFT, 0, 16, 146, 76, 18, 2100);
        set_font(lip, font_caption());
        let edip = create_child(dlg, "EDIT", "192.168.0.101", WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 0, 96, 144, 228, 24, IDC_IP);
        set_ctrl_font(edip);
        let lpt = create_child(dlg, "STATIC", &tr("Port", "端口"), SS_LEFT, 0, 16, 178, 76, 18, 2101);
        set_font(lpt, font_caption());
        let edpt = create_child(dlg, "EDIT", "4747", WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 0, 96, 176, 228, 24, IDC_PORT);
        set_ctrl_font(edpt);
        // iOS toggles (owner-draw switches, full-width rows)
        let ckv = create_child(dlg, "BUTTON", &tr("Video", "视频"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 212, 308, 28, IDC_VIDEO);
        set_font(ckv, font_body());
        let cka = create_child(dlg, "BUTTON", &tr("Audio", "音频"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 244, 308, 28, IDC_AUDIO);
        set_font(cka, font_body());
        let start = create_child(dlg, "BUTTON", &tr("Start", "开始"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 284, 308, 36, IDC_START);
        set_font(start, font_button());

        // settings dialog (owned popup, same wndproc as Connect)
        let setdlg = CreateWindowExW(
            0, cls_dlg.as_ptr(), wide(&tr("Settings", "设置")).as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU, 620, 140, 340, 332,
            main, std::ptr::null_mut(), hinst, std::ptr::null_mut(),
        );
        apply_dwm_chrome(setdlg);
        SendMessageW(setdlg, WM_SETICON, ICON_SMALL, small_pl as isize);
        SendMessageW(setdlg, WM_SETICON, ICON_BIG, big_pl as isize);
        let lsdir = create_child(setdlg, "STATIC", &tr("Snapshot folder (empty = exe dir)", "截图目录（空=exe 目录）"), SS_LEFT, 0, 16, 10, 308, 18, 2105);
        set_font(lsdir, font_caption());
        let eddir = create_child(setdlg, "EDIT", "", WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 0, 16, 30, 224, 24, IDC_SET_DIR);
        set_ctrl_font(eddir);
        let bbrowse = create_child(setdlg, "BUTTON", &tr("Browse...", "浏览..."), BS_OWNERDRAW | WS_TABSTOP, 0, 246, 30, 78, 24, IDC_SET_BROWSE);
        set_font(bbrowse, font_caption());
        let lfmt = create_child(setdlg, "STATIC", &tr("Snapshot format", "截图格式"), SS_LEFT, 0, 16, 62, 100, 18, 2108);
        set_font(lfmt, font_caption());
        let seg2 = create_child(setdlg, "BUTTON", "", BS_OWNERDRAW | WS_TABSTOP, 0, 96, 60, 150, 28, IDC_SEG2);
        set_font(seg2, font_caption());
        let cmir = create_child(setdlg, "BUTTON", &tr("Mirror preview", "镜像预览"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 98, 308, 28, IDC_SET_MIRROR);
        set_font(cmir, font_body());
        let lsq = create_child(setdlg, "STATIC", &tr("JPEG quality", "JPEG 质量"), SS_LEFT, 0, 16, 134, 76, 18, 2106);
        set_font(lsq, font_caption());
        let cbq = create_child(setdlg, "COMBOBOX", "", CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS | WS_TABSTOP, 0, 96, 132, 150, 200, IDC_SET_QUALITY);
        set_ctrl_font(cbq);
        SendMessageW(cbq, CB_SETITEMHEIGHT, 0, 24);
        SendMessageW(cbq, CB_SETITEMHEIGHT, usize::MAX, 24);
        for (i, qs) in ["60", "70", "85", "95"].iter().enumerate() {
            SendMessageW(cbq, 0x0143 /*CB_ADDSTRING*/, 0, wide(qs).as_ptr() as isize);
            if *qs == "85" { SendMessageW(cbq, 0x014E /*CB_SETCURSEL*/, i, 0); }
        }
        let lslang = create_child(setdlg, "STATIC", &tr("Language", "语言"), SS_LEFT, 0, 16, 166, 76, 18, IDC_LABEL_LANG);
        set_font(lslang, font_caption());
        let cblang = create_child(setdlg, "COMBOBOX", "", CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS | WS_TABSTOP, 0, 96, 164, 150, 200, IDC_SET_LANG);
        set_ctrl_font(cblang);
        SendMessageW(cblang, CB_SETITEMHEIGHT, 0, 24);
        SendMessageW(cblang, CB_SETITEMHEIGHT, usize::MAX, 24);
        SendMessageW(cblang, 0x0143, 0, wide("English").as_ptr() as isize);
        SendMessageW(cblang, 0x0143, 0, wide("中文").as_ptr() as isize);
        SendMessageW(cblang, 0x014E, s0.lang as usize, 0);
        let cdark = create_child(setdlg, "BUTTON", &tr("Dark theme", "深色主题"), BS_OWNERDRAW | WS_TABSTOP, 0, 16, 200, 308, 28, IDC_SET_DARK);
        set_font(cdark, font_body());
        let bsave = create_child(setdlg, "BUTTON", &tr("Save", "保存"), BS_OWNERDRAW | WS_TABSTOP, 0, 100, 244, 100, 34, IDC_SET_SAVE);
        set_font(bsave, font_button());
        let bclose = create_child(setdlg, "BUTTON", &tr("Close", "关闭"), BS_OWNERDRAW | WS_TABSTOP, 0, 208, 244, 100, 34, IDCANCEL);
        set_font(bclose, font_button());

        // seed toggle states from persisted settings
        TOG_MIRROR.with(|t| t.set(s0.mirror));
        TOG_DARK.with(|t| t.set(s0.dark));
        SEG2_SEL.with(|t| t.set(u8::from(s0.jpeg)));
        let gui = Gui {
            main,
            dialog: dlg,
            statusbar,
            cfg: SessionConfig {
                host: "192.168.0.101".into(),
                port: 4747,
                width: 640,
                height: 480,
                video: true,
                audio: true,
                bgr: true,
                camera: String::new(),
                usb: false,
            },
            preview: Arc::new(Mutex::new(None)),
            status: Arc::new(Mutex::new(tr("Ready", "就绪"))),
            running: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            last_seq: 0,
            fps: 0.0,
            fps_count: 0,
            fps_t0: std::time::Instant::now(),
            ctl: std::sync::Arc::new(std::sync::Mutex::new(None)),
            set: s0,
            setdlg,
            reconnect: false,
            gen: 0,
        };
        GUI.with(|g| *g.borrow_mut() = Some(gui));

        ShowWindow(main, SW_SHOW);
        UpdateWindow(main);
        ShowWindow(dlg, SW_SHOW);
        UpdateWindow(dlg);
        theme_combos();
        SetTimer(main, 1, 100, 0);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Release the icons we created for the taskbar / caption.
        // DestroyIcon must not run while a window still uses the handle,
        // so this happens after the message loop ends.
        APP_ICON_SMALL.with(|c| {
            let h = c.get();
            if h != 0 {
                DestroyIcon(h);
                c.set(0);
            }
        });
        APP_ICON_BIG.with(|c| {
            let h = c.get();
            if h != 0 {
                DestroyIcon(h);
                c.set(0);
            }
        });
    }
}
