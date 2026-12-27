"""Embed the PL app icon into phonelink.exe (RT_ICON + RT_GROUP_ICON).

Windows 11 taskbar / Explorer use the executable's embedded icon resource,
not the window's WM_SETICON HICON, so a runtime-only icon leaves a generic
window icon on the taskbar. This script writes a real multi-size ICO resource
using the Win32 UpdateResource API (no external resource compiler needed).
"""
import ctypes
import io
import struct
import sys
from ctypes import wintypes
from PIL import Image, ImageDraw

FONT_P = [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]
FONT_L = [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]
SIZES = [16, 32, 48, 256]


def pl_image(size):
    im = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    r = max(1, round(size * 0.22))
    d.rounded_rectangle((0, 0, size - 1, size - 1), radius=r, fill=(0, 122, 255, 255))
    scale = max(1, size // 16)
    lw, gap = 5 * scale, 2 * scale
    tw, th = lw * 2 + gap, 7 * scale
    x0, y0 = (size - tw) // 2, (size - th) // 2
    for gy in range(7):
        for glyph, gx0 in ((FONT_P, x0), (FONT_L, x0 + lw + gap)):
            for gx in range(5):
                if glyph[gy] & (0b10000 >> gx):
                    d.rectangle(
                        (gx0 + gx * scale, y0 + gy * scale,
                         gx0 + (gx + 1) * scale - 1, y0 + (gy + 1) * scale - 1),
                        fill=(255, 255, 255, 255),
                    )
    return im


def dib_blob(im):
    """BMP-format ICO image: BITMAPINFOHEADER + bottom-up BGRA + 1bpp AND mask."""
    w, h = im.size
    px = im.load()
    row_bytes = ((w + 31) // 32) * 4
    xor = bytearray()
    and_mask = bytearray()
    for y in range(h - 1, -1, -1):  # bottom-up
        row = bytearray()
        for x in range(w):
            r, g, b, a = px[x, y]
            row += bytes((b, g, r, a))
        xor += row
        mask_row = bytearray(row_bytes)
        for x in range(w):
            if px[x, y][3] < 128:
                mask_row[x // 8] |= 0x80 >> (x % 8)
        and_mask += mask_row
    hdr = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0,
                      len(xor) + len(and_mask), 0, 0, 0, 0)
    return hdr + bytes(xor) + bytes(and_mask)


def make_ico(path):
    """Build the icon payloads.

    Two different formats are needed and mixing them breaks the exe:

    * the standalone .ico file may store the 256px image as PNG (that is the
      modern, compact way and every viewer understands it),
    * RT_ICON inside a PE file must hold a plain DIB. Windows silently
      refuses to extract a group icon that contains a PNG payload, so the
      exe gets the 256px image as a DIB as well.

    Returns (embed_entries, ico_entries) where embed_entries is what goes
    into the exe and ico_entries is what goes into the .ico file.
    """
    embed_entries = []
    ico_entries = []
    for s in SIZES:
        im = pl_image(s)
        dib = dib_blob(im)
        embed_entries.append((s, s, dib, len(dib), 32))
        if s >= 256:
            bio = io.BytesIO()
            im.save(bio, format="PNG")
            blob = bio.getvalue()
        else:
            blob = dib
        ico_entries.append((s, s, blob, len(blob), 32))

    # write a standard .ico too (useful for inspection / other platforms)
    ico = bytearray(struct.pack("<HHH", 0, 1, len(ico_entries)))
    offset = 6 + 16 * len(ico_entries)
    for w, h, blob, size, bpp in ico_entries:
        ico += struct.pack("<BBBBHHII", w if w < 256 else 0, h if h < 256 else 0,
                           0, 0, 1, bpp, size, offset)
        offset += size
    for _, _, blob, _, _ in ico_entries:
        ico += blob
    open(path, "wb").write(bytes(ico))
    return embed_entries


def embed(exe, entries):
    k = ctypes.windll.kernel32
    k.BeginUpdateResourceW.argtypes = [wintypes.LPCWSTR, wintypes.BOOL]
    k.BeginUpdateResourceW.restype = wintypes.HANDLE
    k.UpdateResourceW.argtypes = [
        wintypes.HANDLE, ctypes.c_void_p, ctypes.c_void_p,
        wintypes.WORD, wintypes.LPVOID, wintypes.DWORD,
    ]
    k.UpdateResourceW.restype = wintypes.BOOL
    k.EndUpdateResourceW.argtypes = [wintypes.HANDLE, wintypes.BOOL]
    k.EndUpdateResourceW.restype = wintypes.BOOL

    RT_ICON, RT_GROUP_ICON = 3, 14
    h = k.BeginUpdateResourceW(exe, False)
    if not h:
        raise OSError("BeginUpdateResourceW failed: %d" % ctypes.get_last_error())

    ids = []
    for idx, (w, h_px, blob, size, bpp) in enumerate(entries, start=1):
        if not k.UpdateResourceW(h, RT_ICON, idx, 0, blob, size):
            k.EndUpdateResourceW(h, True)
            raise OSError("UpdateResource RT_ICON #%d failed" % idx)
        ids.append(idx)

    # GRPICONDIR: 6-byte header + 16-byte GRPICONDIRENTRY per image
    group = bytearray(struct.pack("<HHH", 0, 1, len(ids)))
    for (w, h_px, blob, size, bpp), rid in zip(entries, ids):
        colors = 0 if bpp >= 8 else 1 << bpp
        group += struct.pack(
            "<BBBBHHII", w if w < 256 else 0, h_px if h_px < 256 else 0,
            colors, 0, 1, bpp, size, rid,
        )
    buf = bytes(group)
    if not k.UpdateResourceW(h, RT_GROUP_ICON, 1, 0, buf, len(buf)):
        k.EndUpdateResourceW(h, True)
        raise OSError("UpdateResource RT_GROUP_ICON failed")
    if not k.EndUpdateResourceW(h, False):
        raise OSError("EndUpdateResourceW failed: %d" % ctypes.get_last_error())
    print("embedded %d PL icon sizes into %s" % (len(ids), exe))


if __name__ == "__main__":
    exe = sys.argv[1] if len(sys.argv) > 1 else "target/release/phonelink.exe"
    ico = sys.argv[2] if len(sys.argv) > 2 else "pl.ico"
    embed(exe, make_ico(ico))
