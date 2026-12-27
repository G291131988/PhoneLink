"""Verify a built phonelink.exe really carries the PL icon and the version.

The icon check is not a "did the script print OK" check: it asks Windows to
extract the icon back out of the freshly built exe. That is the only way to
prove the resource survived the link step, because cargo relinks the whole
file and wipes any resource a previous run embedded.

Usage:
    python verify_build.py <path-to-phonelink.exe>
"""

import ctypes
import os
import struct
import sys
from ctypes import wintypes

RT_ICON = 3
RT_GROUP_ICON = 14


def make_int_resource(value):
    """MAKEINTRESOURCE: a plain integer id passed where a string is expected."""
    return ctypes.c_void_p(value & 0xFFFF)


def extract_icons(exe):
    """Ask Windows to pull the icon back out of the exe.

    This is the real test: the resource can be present in the file and
    still be unusable (a PNG payload inside RT_ICON is the classic case -
    Windows then refuses to extract the group icon at all).

    NOTE: ExtractIconExW only fills ONE of the two output arrays when
    nIconIndex is used. Passing both phiconSmall and phiconLarge at the
    same time returns 0 even for a perfectly valid icon, so the two sizes
    have to be fetched with separate calls.

    Returns (small_handle, large_handle); either may be None.
    """
    shell = ctypes.windll.shell32
    shell.ExtractIconExW.argtypes = [
        wintypes.LPCWSTR, ctypes.c_void_p, ctypes.c_void_p,
        ctypes.POINTER(wintypes.HICON), wintypes.UINT,
    ]
    shell.ExtractIconExW.restype = wintypes.UINT

    small = (wintypes.HICON * 1)()
    if shell.ExtractIconExW(exe, small, None, None, 1) == 0:
        small[0] = None

    large = (wintypes.HICON * 1)()
    if shell.ExtractIconExW(exe, None, large, None, 1) == 0:
        large[0] = None

    return small[0], large[0]


def read_group_icon(exe):
    """Read the RT_GROUP_ICON straight out of the exe.

    Returns (count, sizes) where sizes is the list of (w, h) declared in the
    group directory, or None when the resource is missing.

    Note: the resource ids are integers, so they must be passed as
    MAKEINTRESOURCE pointers - passing them as strings silently fails to
    find anything.
    """
    k = ctypes.windll.kernel32
    k.LoadLibraryExW.argtypes = [wintypes.LPCWSTR, wintypes.HANDLE, wintypes.DWORD]
    k.LoadLibraryExW.restype = wintypes.HMODULE
    k.FindResourceW.argtypes = [wintypes.HMODULE, ctypes.c_void_p, ctypes.c_void_p]
    k.FindResourceW.restype = wintypes.HANDLE
    k.LoadResource.argtypes = [wintypes.HMODULE, wintypes.HANDLE]
    k.LoadResource.restype = wintypes.HANDLE
    k.LockResource.argtypes = [wintypes.HANDLE]
    k.LockResource.restype = ctypes.c_void_p
    k.SizeofResource.argtypes = [wintypes.HMODULE, wintypes.HANDLE]
    k.SizeofResource.restype = wintypes.DWORD
    k.FreeLibrary.argtypes = [wintypes.HMODULE]

    hmod = k.LoadLibraryExW(exe, None, 0x00000002)  # LOAD_LIBRARY_AS_DATAFILE
    if not hmod:
        return None
    try:
        hres = k.FindResourceW(hmod, make_int_resource(1), make_int_resource(RT_GROUP_ICON))
        if not hres:
            return None
        size = k.SizeofResource(hmod, hres)
        data = ctypes.string_at(k.LockResource(k.LoadResource(hmod, hres)), size)
        reserved, kind, count = struct.unpack_from("<HHH", data, 0)
        sizes = []
        for i in range(count):
            w, h = struct.unpack_from("<BB", data, 6 + i * 16)
            sizes.append((w or 256, h or 256))
        return count, sizes
    finally:
        k.FreeLibrary(hmod)


def read_version():
    root = os.path.dirname(os.path.abspath(__file__))
    path = os.path.join(root, "VERSION")
    if not os.path.isfile(path):
        return None
    with open(path, "r", encoding="utf-8") as fh:
        return fh.read().strip()


def main():
    if len(sys.argv) < 2:
        print("usage: verify_build.py <exe>")
        return 2
    exe = os.path.abspath(sys.argv[1])
    if not os.path.isfile(exe):
        print("FAIL: exe not found: %s" % exe)
        return 1

    ok = True

    # --- icon ---------------------------------------------------------------
    group = read_group_icon(exe)
    small_h, large_h = extract_icons(exe)
    if group is None:
        print("  icon   : FAIL - no RT_GROUP_ICON in the exe")
        print("           (the linker wiped it; run set_pl_icon.py AFTER cargo build)")
        ok = False
    elif not small_h and not large_h:
        # The resource is in the file but Windows refuses to extract it:
        # the payload format is wrong (e.g. a PNG in RT_ICON, which is not
        # allowed - RT_ICON must hold a DIB).
        print("  icon   : FAIL - resource present but Windows cannot extract it")
        print("           (RT_ICON must contain DIB data, not PNG)")
        ok = False
    else:
        count, sizes = group
        print("  icon   : OK (%d image(s): %s) - Windows extracts it"
              % (count, ", ".join("%dx%d" % s for s in sizes)))
        if count < 1:
            print("  icon   : FAIL - group icon is empty")
            ok = False

    # --- version ------------------------------------------------------------
    want = read_version()
    if want is None:
        print("  version: SKIP (no VERSION file)")
    else:
        # the version string is compiled into the binary, so search its bytes
        with open(exe, "rb") as fh:
            blob = fh.read()
        if want.encode("ascii") in blob:
            print("  version: OK (%s found in the binary)" % want)
        else:
            print("  version: FAIL - %s not found in the binary" % want)
            ok = False

    print("  size   : %.1f MB" % (os.path.getsize(exe) / 1024.0 / 1024.0))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
