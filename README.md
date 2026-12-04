# Wisp

Wisp shares your game clips and screenshots from a gallery you host yourself.

It has two parts:

- **The Wisp app** runs on your gaming PC. It finds your recordings, lets you title and tag them, and publishes the ones you pick.
- **The gallery** runs on another computer at home that stays on, like an old laptop or a mini PC. It holds the published copies and serves the website your friends open. Your gaming PC can be off.

New captures start private. **Public** captures appear in the gallery. **Unlisted** captures work only through their link. Unpublishing takes the hosted copy offline. Trash is recoverable and never deletes the recording from its folder.

## Get started

Setup takes about 15 minutes. You need a Linux computer for the gallery on the same network as your gaming PC. To host on Windows, with Docker, or on a server, see [other ways to host](docs/HOSTING.md).

### 1. Install the app

On your gaming PC, download Wisp for Windows (`.exe`) or Linux (`.deb` or `.AppImage`) from the [latest release](https://github.com/myutx/Wisp/releases/latest). Wisp also needs FFmpeg:

- Windows: run `winget install Gyan.FFmpeg` in a terminal, then restart Wisp.
- Linux: install the `ffmpeg` package, for example `sudo apt install ffmpeg`.

Open Wisp, choose a password for your library, and choose **Add a capture folder** to add the folder your recorder saves clips to. New clips in that folder appear automatically.

### 2. Set up the gallery computer

1. In Wisp, open **Settings → Gallery connection** and choose **Create a key**. Then choose **Copy key**.
2. On the gallery computer, open a terminal and run:

   ~~~sh
   curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash
   ~~~

3. Paste your key when the installer asks for it, and press Enter to accept the suggested answers. It downloads a ready-made gallery. If it has to build one instead, the first install takes a few minutes.

When it finishes, the installer prints a setup code that starts with `wisp-setup:`. It also shows the gallery's address, such as `http://192.168.1.50:8080`.

### 3. Connect Wisp to your gallery

1. Paste the setup code into step 3 of **Settings → Gallery connection**.
2. Choose **Test connection**, then **Save connection**.

To share a clip, open it, choose **Public** or **Unlisted**, and choose **Publish**. When it finishes, choose **Copy link**.

## Using Wisp

- **Find clips:** captures are grouped by day. Filter by game in the sidebar, or press `/` to search titles and tags.
- **Watch and edit:** click a clip to open it. Use the arrow keys to move between clips and **Esc** to close.
- **Organize several clips:** press `X` or Ctrl-click to select clips. Shift-click selects a range. Then share, set a game, or trash them together.
- **Game icons:** right-click a game in the sidebar and choose **Choose icon**.
- **Previews:** hover a clip to preview it. The speaker button in the toolbar turns preview sound on or off. The gallery website has the same button.
- **Zoom:** press Ctrl `+`, Ctrl `−`, or Ctrl `0`, or hold Ctrl and scroll.
- **Settings:** press Ctrl `,`. **Keyboard shortcuts** lists every shortcut.

## Troubleshooting

**Test connection can't reach the host.** Check that both computers are on the same network and the gallery computer is awake. If its address changed, run the installer again and paste the new setup code. To keep the address from changing, reserve it for that computer in your router's settings.

**Other devices can't open the gallery.** A firewall may block it. The installer opens ufw and firewalld for your network when you allow it. For other firewalls, allow TCP ports 8080 and 2222 from your network.

**Lost the setup code.** Run the installer with `--code` to print it again:

~~~sh
curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash -s -- --code
~~~

**Something else.** Check the service logs on the gallery computer:

~~~sh
journalctl --user -u wisp-gallery -u wisp-sftp -n 50
~~~

To update the gallery, run the installer again. To remove it, add `--uninstall`. Your published captures stay in `~/.local/share/wisp` until you delete that folder.

## Clips and formats

Wisp accepts MP4 with H.264, H.265, AV1, or VP9 and AAC audio, and WebM with AV1 or VP9 and Opus or Vorbis audio. Video may be 8-bit or 10-bit 4:2:0, and silent clips work in both containers. Wisp publishes the original recording or image as-is. Playback uses the codecs available in the viewer's browser. [Windows browser playback support](https://learn.microsoft.com/en-us/troubleshoot/microsoft-edge/development/video-playback-issues)

### Transcode a capture

Open a video's menu and choose **Transcode video**. Choose a codec and **Auto**, **CPU**, **AMD GPU**, or **NVIDIA GPU**, then save the encoded copy to a new file. Each encoder depends on the FFmpeg build and the available driver. Auto tries supported hardware encoders and falls back to software. CPU encoding uses FFmpeg with libx264, libx265, libsvtav1 or libaom-av1, and libvpx-vp9. VP9 output uses WebM and Opus. H.264, H.265, and AV1 output use MP4 and AAC. **Convert HDR to SDR** uses the FFmpeg `zscale` and `tonemap` filters for PQ or HLG sources. [AMD FFmpeg support](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/wiki/FFmpeg-and-AMF-HW-Acceleration) · [NVIDIA FFmpeg support](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.0/ffmpeg-with-nvidia-gpu/index.html)

### Publish multiple qualities

When you publish a video for the first time, open **Upload options** and enable **Create lower-quality versions**. Wisp keeps the original and creates 720p, 480p, and 360p versions below the source height. The copies use 8-bit H.264 and SDR for broad playback. Viewers can choose a quality or use **Auto**, which steps down when playback keeps buffering. The original stays available to download.

## More

- [Other ways to host the gallery](docs/HOSTING.md): what the installer does, sharing outside your network, Windows, Docker, and VPS hosting.
- [Build and test Wisp](docs/BUILDING.md)

## License

Wisp is licensed under the GNU Affero General Public License, version 3. See [LICENSE](LICENSE).
