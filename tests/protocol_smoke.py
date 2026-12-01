#!/usr/bin/env python3
"""Exercise the host protocol with stock OpenSSH and optional real Axum HTTP."""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import tempfile
import time
from uuid import uuid4

def command(args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def server_path():
    paths = ("/usr/lib/openssh/sftp-server", "/usr/lib/ssh/sftp-server",
             "/usr/libexec/openssh/sftp-server")
    return next((path for path in paths if Path(path).is_file()), None)


def quote(path):
    return '"' + str(path).replace("\\", "\\\\").replace('"', '\\"') + '"'


class Host:
    def __init__(self, server, home):
        self.staging = home / "staging"
        self.published = home / "published"
        self.staging.mkdir(parents=True)
        self.published.mkdir()
        direct = shlex.join([server, "-d", str(home), "-u", "0027"])
        self.command = ["sftp", "-q", "-D", direct, "-b", "-"]
        negotiation = subprocess.run(["sftp", "-vv", "-D", direct, "-b", "-"], input="",
                                     text=True, capture_output=True, check=True, timeout=5)
        assert 'Server supports extension "posix-rename@openssh.com" revision 1' in negotiation.stderr

    def batch(self, *commands):
        result = subprocess.run(self.command, input="\n".join(commands) + "\n", text=True,
                                capture_output=True, timeout=25)
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)

    def interrupt_after(self, commands, condition):
        # Keep the session open and end it without a follow-up confirmation.
        with subprocess.Popen(self.command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, text=True) as process:
            process.stdin.write("\n".join(commands) + "\n")
            process.stdin.flush()
            try:
                wait_until(condition)
            finally:
                process.kill()
                process.wait(timeout=5)


def wait_until(condition):
    until = time.monotonic() + 12
    while not condition():
        if time.monotonic() >= until:
            raise RuntimeError("Timed out waiting for a local test condition")
        time.sleep(0.025)


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def fixture(path, image, timestamp):
    command(["ffmpeg", "-hide_banner", "-loglevel", "error", "-ss", str(timestamp),
             "-i", str(path), "-frames:v", "1", "-threads", "1", "-update", "1", str(image)])


def thumbnail(path, dest):
    command(["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
             "-i", str(path), "-map", "0:v:0", "-frames:v", "1", "-map_metadata", "-1",
             "-vf", "scale='min(640,iw)':-2", "-q:v", "4", "-threads", "1",
             "-update", "1", str(dest)])


def manifest_file(root, share, fmt, title, visibility, revision=1):
    path = root / (share + ".json")
    path.write_text(json.dumps({
        "schema_version": 1, "share_id": share, "revision": revision,
        "kind": "video" if fmt == "mp4" else "image", "format": fmt, "title": title,
        "tags": ["Roblox", "Protocol check"], "captured_at": "2025-01-01T01:00:00Z",
        "visibility": visibility,
    }), encoding="utf-8")
    return path


class Gallery:
    def __init__(self, binary, root, published):
        self.socket = root / "gallery.sock"
        self.process = subprocess.Popen([str(binary)], env={
            **os.environ, "WISP_UNIX_SOCKET": str(self.socket),
            "WISP_PUBLISHED_DIR": str(published), "WISP_PUBLIC_URL": "http://127.0.0.1:8080",
        })

    def request(self, verb, path, range_header=None):
        client = http.client.HTTPConnection("localhost", timeout=5)
        client.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        client.sock.settimeout(5)
        client.sock.connect(str(self.socket))
        try:
            client.request(verb, path, headers={"Range": range_header} if range_header else {})
            response = client.getresponse()
            return response.status, dict(response.getheaders()), response.read()
        finally:
            client.close()

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
        self.process.wait(timeout=5)


def smoke(root, clip, server, gallery_bin):
    probe = json.loads(command(["ffprobe", "-v", "error", "-show_entries",
                                "stream=codec_type,codec_name,pix_fmt:format=duration",
                                "-of", "json", str(clip)]).stdout)
    video = next(stream for stream in probe["streams"] if stream["codec_type"] == "video")
    assert video["codec_name"] == "h264" and video["pix_fmt"] == "yuv420p"
    assert all(stream["codec_name"] == "aac" for stream in probe["streams"] if stream["codec_type"] == "audio")
    still = root / "fixture.png"
    poster = root / "thumbnail.jpg"
    fixture(clip, still, float(probe["format"]["duration"]) * 0.4)
    thumbnail(still, poster)
    original = digest(clip)
    print("PASS  FFprobe recognizes the sample and FFmpeg creates a PNG and JPEG thumbnail")

    host = Host(server, root / "remote")
    gallery = Gallery(gallery_bin, root, host.published) if gallery_bin else None
    try:
        if gallery:
            wait_until(gallery.socket.exists)
            assert gallery.request("GET", "/healthz")[0] == 204
        smoke_host(root, clip, still, poster, original, host, gallery)
    finally:
        if gallery:
            gallery.close()


def smoke_host(root, clip, still, poster, original, host, gallery):
    share, image, operation, image_job, update_job, retired = (uuid4().hex for _ in range(6))
    stage = "staging/" + operation
    live = "published/" + share
    manifest = manifest_file(root, share, "mp4", "Smoke test clip", "public")

    host.interrupt_after(
        ["mkdir " + stage, f"put {quote(clip)} {stage}/media.mp4"],
        lambda: (host.staging / operation / "media.mp4").exists(),
    )
    assert not list(host.published.iterdir())
    if gallery:
        assert gallery.request("GET", "/watch/" + share)[0] == 404
    print("PASS  Disconnect before commit leaves the published tree empty")

    host.batch(
        f"put {quote(clip)} {stage}/media.mp4", f"put {quote(poster)} {stage}/thumbnail.jpg",
        f"put {quote(manifest)} {stage}/item.json",
    )
    assert digest(host.staging / operation / "media.mp4") == original
    host.interrupt_after([f"rename {stage} {live}"], lambda: (host.published / share).is_dir())
    confirmed = root / "confirmed.json"
    host.batch(f"get {live}/item.json {quote(confirmed)}")
    assert json.loads(confirmed.read_text())["share_id"] == share
    assert len(list(host.published.iterdir())) == 1
    assert digest(host.published / share / "media.mp4") == original
    print("PASS  Reconnect after directory commit finds one item with the original share ID")

    image_stage = "staging/" + image_job
    image_manifest = manifest_file(root, image, "png", "Smoke test screenshot", "public")
    host.batch(
        "mkdir " + image_stage, f"put {quote(still)} {image_stage}/media.png",
        f"put {quote(poster)} {image_stage}/thumbnail.jpg",
        f"put {quote(image_manifest)} {image_stage}/item.json",
        f"rename {image_stage} published/{image}",
    )
    assert digest(host.published / image / "media.png") == digest(still)
    print("PASS  Screenshot bundle commits with matching source bytes")

    if gallery:
        assert b"Smoke test clip" in gallery.request("GET", "/")[2]
        assert b"Smoke test screenshot" in gallery.request("GET", "/?kind=image")[2]
        assert gallery.request("GET", "/watch/" + image)[0] == 200
        assert gallery.request("HEAD", "/media/" + image)[0] == 200
        status, headers, body = gallery.request("GET", "/media/" + share, "bytes=4-15")
        with clip.open("rb") as source:
            assert status == 206 and body == source.read(16)[4:16]
        assert "no-store" in headers["cache-control"]

    media_inode = (host.published / share / "media.mp4").stat().st_ino
    updated = manifest_file(root, share, "mp4", "Renamed smoke test clip", "unlisted", revision=2)
    update_stage = "staging/" + update_job
    host.batch(
        "mkdir " + update_stage, f"put {quote(updated)} {update_stage}/item.json",
        f"rename {update_stage}/item.json {live}/item.json", "rmdir " + update_stage,
    )
    assert (host.published / share / "media.mp4").stat().st_ino == media_inode
    assert json.loads((host.published / share / "item.json").read_text())["revision"] == 2
    print("PASS  OpenSSH replaces the live manifest while keeping the media inode")
    if gallery:
        assert b"Renamed smoke test clip" in gallery.request("GET", "/watch/" + share)[2]
        for route in ["/", "/tags/Roblox", "/?q=Renamed"]:
            assert b"Renamed smoke test clip" not in gallery.request("GET", route)[2]
        assert gallery.request("POST", "/watch/" + share)[0] == 405

    retirement = "staging/" + retired
    host.batch(f"rename {live} {retirement}")
    assert not (host.published / share).exists()
    assert (host.staging / retired / "media.mp4").exists()
    if gallery:
        for route in ["watch", "thumbnail", "media", "download"]:
            url = f"/{route}/{share}"
            assert gallery.request("GET", url)[0] == 404
            assert gallery.request("HEAD", url)[0] == 404
            assert gallery.request("GET", url, "bytes=0-3")[0] == 404
    host.batch(*(f"rm {retirement}/{name}" for name in ("item.json", "media.mp4", "thumbnail.jpg")),
               "rmdir " + retirement)
    assert digest(clip) == original
    print("PASS  Retirement removes the live path and cleanup preserves the original clip")
    if gallery:
        print("PASS  Axum GET, HEAD, range, discovery, manifest update, and revocation checks")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clips", type=Path, default=Path.cwd(), help="Capture directory")
    parser.add_argument("--clip", required=True, help="Name of an H.264 MP4 in --clips")
    parser.add_argument("--sftp-server", default=server_path())
    parser.add_argument("--gallery-bin", type=Path, help="Built Axum binary for HTTP assertions")
    args = parser.parse_args()
    if not args.sftp_server:
        parser.error("OpenSSH sftp-server is required")
    clip = (args.clips / args.clip).resolve(strict=True)
    gallery = args.gallery_bin.resolve(strict=True) if args.gallery_bin else None
    with tempfile.TemporaryDirectory(prefix="wisp-smoke-") as path:
        smoke(Path(path), clip, args.sftp_server, gallery)
    if gallery is None:
        print("SKIP  Real Axum HTTP checks require --gallery-bin")


if __name__ == "__main__":
    main()
