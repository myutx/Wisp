# Build and test Wisp

This guide is for working on Wisp itself. To use Wisp, follow the [README](../README.md).

## Prerequisites

Install a stable Rust toolchain with Cargo. On Linux, the desktop also needs the Tauri system dependencies, WebKitGTK 4.1, and GStreamer Base, Good, Bad, and libav plugins. On Windows, use the MSVC toolchain, Microsoft C++ Build Tools, and WebView2. Both desktop platforms need FFmpeg and FFprobe on PATH. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

## Backend tests

From the repository root, run the backend tests. On Linux these use FFmpeg and OpenSSH's standalone SFTP server. Set `WISP_SFTP_SERVER` only if the server is installed outside the standard distribution paths.

~~~sh
cargo test
~~~

To run the publisher tests with one of your captures, set `WISP_TEST_CLIP` to a local MP4 with H.264 4:2:0 video and AAC audio or no audio.

~~~sh
WISP_TEST_CLIP="$HOME/Videos/Clips/sample.mp4" cargo test -p wisp-publisher
~~~

On Linux, you can also exercise upload, gallery playback routes, and unpublishing with the same capture.

~~~sh
cargo build -p wisp-gallery
python3 tests/protocol_smoke.py --clips "$HOME/Videos/Clips" --clip sample.mp4 \
  --gallery-bin target/debug/wisp-gallery
~~~

Check the host installer's syntax after editing it.

~~~sh
bash -n deploy/install-host.sh
~~~

## Desktop app

Run the desktop in the bundled WebView or build its installer from the desktop directory.

~~~sh
cargo install tauri-cli --version '^2' --locked
cd desktop
cargo tauri dev
cargo tauri build --bundles deb,appimage
~~~

Before building the AppImage, patch the WebKitGTK library it will bundle. On NVIDIA GPUs, WebKit's compositor otherwise computes layer positions in 16-bit floats, which stretches and blurs text beyond x=2048. The script is idempotent and stops if the shader no longer matches. The deb uses the system WebKit and does not get this fix.

~~~sh
sudo python3 desktop/scripts/patch-webkit-precision.py /usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0
~~~

On Windows, run `cargo tauri build --bundles nsis` in the desktop directory. Look for bundles under `target/release/bundle/` at the workspace root. Run **Build Wisp packages** in GitHub Actions to test and package both desktop platforms, build `wisp-gallery.exe`, check the Docker setup, and export the Linux AMD64 container image.

For a portable Windows build, extract the full archive and run `wisp.exe` with `WebView2Loader.dll` alongside it. The publisher needs the WebView2 Runtime and FFmpeg and FFprobe on PATH. [WebView2 distribution](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution#files-to-ship-with-the-app)

## Releases

Push a tag that starts with `v`, such as `v0.1.0`, to publish a GitHub release. **Build Wisp packages** attaches the desktop bundles and static Linux galleries for x86_64 and aarch64, each gallery with a `.sha256` file. The [host installer](HOSTING.md#what-the-installer-does) downloads the gallery from the latest release, so keep those file names.

## Media playback

The desktop app and the gallery share one player, `desktop/ui/video-player.js`, which adds Wisp's controls to the browser's native `<video>` element. The gallery serves the same file at `/assets/video-player.js`. Decoding comes from the WebView or browser: WebKitGTK with GStreamer on Linux, WebView2 on Windows, and the viewer's browser for the gallery.
