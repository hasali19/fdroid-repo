#!/usr/bin/env python3
"""Serve an F-Droid repo and keep it in sync with APKs pushed to /apks.

Each .apk in APK_DIR is symlinked into REPO_DIR. When APKs are added,
changed or removed, the links are updated and `fdroid update` is rerun.
"""

import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

APK_DIR = Path("/apks")
FDROID_DIR = Path("/fdroid")
REPO_DIR = FDROID_DIR / "repo"
WEB_ROOT = "/srv/www"
PORT = 8080

POLL_INTERVAL = 5  # seconds between checks of APK_DIR
SETTLE_TIME = 5  # APK_DIR must stay unchanged this long before indexing


def log(msg: str) -> None:
    print(msg, flush=True)


def fdroid(*args: str) -> bool:
    return subprocess.run(["fdroid", *args], cwd=FDROID_DIR).returncode == 0


def configure() -> None:
    """Create config.yml and the signing key on first start, then apply env settings."""
    config = FDROID_DIR / "config.yml"
    if not config.exists() and not fdroid("init"):
        sys.exit("fdroid init failed")

    # JSON scalars are valid YAML, so json.dumps gives safe quoting.
    settings = {
        "repo_name": os.environ["FDROID_REPO_NAME"],
        "repo_description": os.environ["FDROID_REPO_DESCRIPTION"],
        "repo_url": os.environ["FDROID_REPO_URL"].rstrip("/") + "/repo",
        "repo_icon": os.environ["FDROID_REPO_ICON"],
        # Keep every version in repo/; otherwise fdroid moves older APK links
        # into archive/, where sync_links() would not see them.
        "archive_older": 0,
    }

    # Replace existing top-level keys line by line, keeping fdroid's comments.
    keys = re.compile(r"^(%s):" % "|".join(settings))
    lines = [l for l in config.read_text().splitlines() if not keys.match(l)]
    lines += [f"{k}: {json.dumps(v)}" for k, v in settings.items()]
    config.write_text("\n".join(lines) + "\n")


def apk_state() -> frozenset:
    """Snapshot of APK_DIR (name, size, mtime) used to detect changes."""
    state = set()
    for entry in os.scandir(APK_DIR):
        if entry.name.endswith(".apk") and entry.is_file():
            st = entry.stat()
            state.add((entry.name, st.st_size, st.st_mtime_ns))
    return frozenset(state)


def sync_links() -> None:
    """Make the APK symlinks in REPO_DIR match the contents of APK_DIR."""
    for apk in APK_DIR.glob("*.apk"):
        link = REPO_DIR / apk.name
        if apk.is_file() and not link.exists() and not link.is_symlink():
            log(f"Linking {apk.name}")
            link.symlink_to(apk)

    # Only remove dangling links that we created; leave everything else alone.
    for link in REPO_DIR.glob("*.apk"):
        if (
            link.is_symlink()
            and Path(os.readlink(link)).parent == APK_DIR
            and not link.exists()
        ):
            log(f"Unlinking {link.name}")
            link.unlink()


def main() -> None:
    configure()

    httpd = subprocess.Popen(
        ["busybox", "httpd", "-f", "-p", str(PORT), "-h", WEB_ROOT]
    )

    # As PID 1 we get no default SIGTERM handling, so stop cleanly ourselves.
    def stop(signum, frame):
        httpd.terminate()
        sys.exit(0)

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)

    indexed = None  # state at the last fdroid update; None forces a first run
    while True:
        if httpd.poll() is not None:
            sys.exit(f"httpd exited with status {httpd.returncode}")

        state = apk_state()
        if state == indexed:
            time.sleep(POLL_INTERVAL)
            continue

        # Wait for the directory to settle so half-copied uploads aren't indexed.
        while True:
            time.sleep(SETTLE_TIME)
            new_state = apk_state()
            if new_state == state:
                break
            state = new_state

        sync_links()
        if not fdroid("update", "-c"):
            log("fdroid update failed")
        indexed = state


if __name__ == "__main__":
    main()
