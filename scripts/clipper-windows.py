"""Exercise the release GUI-subsystem EXE with real redirected binary handles.

Run only on a fresh, disposable GitHub-hosted Windows runner. No installed
browser, live profile, network, or GUI automation is needed for this check.
"""
import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import sys
import tempfile
import winreg


def extension_origin():
    manifest = json.loads(Path("extension/manifest.json").read_text(encoding="utf8"))
    key = base64.b64decode(manifest["key"], validate=True)
    digest = hashlib.sha256(key).hexdigest()[:32]
    extension_id = "".join(chr(ord("a") + int(d, 16)) for d in digest)
    return f"chrome-extension://{extension_id}/"


def request(exe, origin, article):
    message = json.dumps(article, ensure_ascii=False).encode()
    result = subprocess.run(
        [str(exe), origin, "--parent-window=0"],
        input=struct.pack("<I", len(message)) + message,
        stdout=subprocess.PIPE, check=True, timeout=30,
    )
    header, reply = result.stdout[:4], result.stdout[4:]
    assert header == struct.pack("<I", len(reply))
    return json.loads(reply)


def main():
    if os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("Only run on a disposable GitHub-hosted Windows runner")
    exe = Path(sys.argv[1]).resolve(strict=True)
    origin = extension_origin()
    host = "com.stash.clipper"
    root = winreg.HKEY_CURRENT_USER
    with contextlib.ExitStack() as cleanup:
        profile = Path(cleanup.enter_context(tempfile.TemporaryDirectory()))
        manifest = profile / f"{host}.json"
        manifest.write_text(json.dumps({
            "name": host, "description": "Stash Clipper", "type": "stdio",
            "path": str(exe), "allowed_origins": [origin],
        }), encoding="utf8")
        for browser in (r"Google\Chrome", r"Microsoft\Edge"):
            path = rf"Software\{browser}\NativeMessagingHosts\{host}"
            try:
                with winreg.OpenKey(root, path):
                    sys.exit("Refusing to alter an existing registration")
            except FileNotFoundError:
                pass
            with winreg.CreateKey(root, path) as key:
                cleanup.callback(winreg.DeleteKey, root, path)
                winreg.SetValueEx(key, "", 0, winreg.REG_SZ, str(manifest))

        token = "f" * 32
        article = {
            "version": 1, "title": "Статья", "url": "https://example.org/",
            "markdown": f"# Статья\n\n![Example](stash-image:{token})\n\n" + "текст " * 10000,
            "app": "Google Chrome",
            "images": [{"token": token, "png": base64.b64encode(Path("extension/icon16.png").read_bytes()).decode()}],
        }
        assert not request(exe, "chrome-extension://other/", article)["ok"]
        assert not request(exe, origin, {"version": 0})["ok"]
        assert request(exe, origin, article) == {"ok": True}
        with contextlib.closing(sqlite3.connect(profile / "stash.sqlite3")) as db:
            assert db.execute("SELECT count(*) FROM entries").fetchone() == (1,)
            assert db.execute("SELECT token FROM article_images").fetchall() == [(token,)]
            assert db.execute("SELECT count(*) FROM capture_sources").fetchone() == (0,)
        assert not list(profile.rglob("*.stashpage"))
        print("Native host accepted the extension and saved one illustrated article")


if __name__ == "__main__":
    main()
