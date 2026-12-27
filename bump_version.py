"""Single source of truth for the PhoneLink version, shared by the PC app
(Rust) and the phone app (Android).

The version lives in the VERSION file next to this script:

    1.2.0

* PC side   : rust_dc/build.rs reads VERSION at compile time and injects it
              as PHONELINK_VERSION, so rust_dc/src/ui.rs can use
              env!("PHONELINK_VERSION").
* Phone side: this script writes the same number into
              android_app/AndroidManifest.xml (versionName + versionCode) and
              android_app/java/.../MainActivity.java (APP_VERSION).

"Every change bumps the version" is implemented by fingerprinting the real
source files. If the fingerprint differs from the one recorded in
.buildstamp, the patch number is incremented and both sides are rewritten.
Rebuilding without touching a source file does not bump anything.

Usage:
    python bump_version.py            # bump if sources changed
    python bump_version.py --force    # always bump
    python bump_version.py --sync     # sync both sides, do NOT bump
    python bump_version.py --show     # print state, change nothing
"""

import argparse
import hashlib
import os
import re
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
VERSION_FILE = os.path.join(ROOT, "VERSION")
STAMP_FILE = os.path.join(ROOT, ".buildstamp")

ANDROID_DIR = os.path.join(ROOT, "android_app")
MANIFEST = os.path.join(ANDROID_DIR, "AndroidManifest.xml")
MAIN_ACTIVITY = os.path.join(
    ANDROID_DIR, "java", "com", "workbuddy", "droidserver", "MainActivity.java"
)

# source files whose content defines "this is a new build"
WATCH = [
    ("rust_dc", "src", (".rs",)),
    ("rust_dc", None, ("Cargo.toml", "Cargo.lock")),
    ("android_app", "java", (".java",)),
    ("android_app", None, ("AndroidManifest.xml",)),
    ("android_app", "res", None),
]


def read_version():
    with open(VERSION_FILE, "r", encoding="utf-8") as fh:
        raw = fh.read().strip()
    parts = raw.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise SystemExit("VERSION must look like x.y.z, found %r" % raw)
    return int(parts[0]), int(parts[1]), int(parts[2])


def write_version(major, minor, patch):
    with open(VERSION_FILE, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("%d.%d.%d\n" % (major, minor, patch))


def version_code(major, minor, patch):
    """Monotonic integer for Android: 1.2.3 -> 10203.

    Big enough to stay ahead of anything already installed, and ordered so
    that a newer build always has a strictly larger code.
    """
    return major * 10000 + minor * 100 + patch


def collect_files():
    found = []
    for base, sub, exts in WATCH:
        base_dir = os.path.join(ROOT, base)
        if sub is None:
            for name in exts:
                path = os.path.join(base_dir, name)
                if os.path.isfile(path):
                    found.append(path)
        else:
            for dirpath, dirnames, filenames in os.walk(os.path.join(base_dir, sub)):
                dirnames[:] = [d for d in dirnames if d not in (".git", "target")]
                for name in filenames:
                    if exts and not name.endswith(exts):
                        continue
                    found.append(os.path.join(dirpath, name))
    return sorted(found)


def fingerprint():
    """Hash of every watched source file: path + content."""
    digest = hashlib.sha256()
    files = collect_files()
    for path in files:
        rel = os.path.relpath(path, ROOT).replace("\\", "/")
        digest.update(rel.encode("utf-8"))
        digest.update(b"\0")
        with open(path, "rb") as fh:
            digest.update(fh.read())
        digest.update(b"\0")
    return digest.hexdigest(), len(files)


def read_stamp():
    if not os.path.isfile(STAMP_FILE):
        return None
    with open(STAMP_FILE, "r", encoding="utf-8") as fh:
        return fh.read().strip()


def write_stamp(value):
    with open(STAMP_FILE, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(value)


def sub_file(path, pattern, replacement, what):
    if not os.path.isfile(path):
        print("  ! skip %s (file not found: %s)" % (what, path))
        return False
    with open(path, "r", encoding="utf-8") as fh:
        text = fh.read()
    new_text, count = re.subn(pattern, replacement, text, count=1)
    if count == 0:
        print("  ! skip %s (pattern not found in %s)" % (what, os.path.basename(path)))
        return False
    if new_text == text:
        return True
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(new_text)
    return True


def sync_android(version):
    """Push the version into the phone app."""
    code = version_code(*version)
    ok = True
    ok &= sub_file(
        MANIFEST,
        r'android:versionCode="\d+"',
        'android:versionCode="%d"' % code,
        "AndroidManifest versionCode",
    )
    ok &= sub_file(
        MANIFEST,
        r'android:versionName="[^"]*"',
        'android:versionName="%d.%d.%d"' % version,
        "AndroidManifest versionName",
    )
    ok &= sub_file(
        MAIN_ACTIVITY,
        r'(public static final String APP_VERSION = ")[^"]*(")',
        r'\g<1>%d.%d.%d\g<2>' % version,
        "MainActivity APP_VERSION",
    )
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--force", action="store_true", help="bump even if nothing changed")
    ap.add_argument(
        "--sync",
        action="store_true",
        help="write the current version to both sides without bumping",
    )
    ap.add_argument("--show", action="store_true", help="report state and exit")
    args = ap.parse_args()

    major, minor, patch = read_version()
    current = "%d.%d.%d" % (major, minor, patch)
    digest, count = fingerprint()
    stamp = read_stamp()

    print("version   : %s   (versionCode %d)" % (current, version_code(major, minor, patch)))
    print("watched   : %d source files" % count)
    print("fingerprint: %s" % digest[:16])
    print("last build : %s" % (stamp[:16] if stamp else "(none)"))

    if args.show:
        return 0

    if args.sync:
        # Adopt the current VERSION on both sides without touching the number.
        sync_android((major, minor, patch))
        # The fingerprint must be taken AFTER the version strings were written:
        # the manifest and MainActivity are themselves watched files, so storing
        # the pre-sync digest would make every run see "changed" and bump.
        write_stamp(fingerprint()[0])
        print("synced %s to both sides (no bump)" % current)
        return 0

    changed = stamp != digest
    if not changed and not args.force:
        print("sources unchanged -> version stays at %s" % current)
        return 0

    patch += 1
    version = (major, minor, patch)
    write_version(*version)
    print("bumped to %d.%d.%d" % version)
    sync_android(version)
    # The fingerprint must be taken AFTER the version strings were written:
    # the manifest and MainActivity are themselves watched files, so storing
    # the pre-sync digest would make every run see "changed" and bump again.
    write_stamp(fingerprint()[0])
    print("synced: VERSION, AndroidManifest.xml (versionName + versionCode), MainActivity.java")
    return 0


if __name__ == "__main__":
    sys.exit(main())
