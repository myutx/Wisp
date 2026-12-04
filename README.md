# Wisp

Wisp shares your game clips and screenshots from a gallery you host yourself.

It has two parts:

- **The Wisp app** runs on any Windows or Linux PC with your recordings. It finds them, lets you title and tag them, and publishes the ones you pick.
- **The gallery** is the website your friends open. It holds the published copies and can run on the same PC as the app, on another computer that stays on, or on a rented server (VPS).

Friends can watch whenever the gallery computer is on. New captures start private. **Public** captures appear in the gallery. **Unlisted** captures work only through their link. Unpublishing takes the hosted copy offline. Trash is recoverable and never deletes the recording from its folder.

## Get started

Setup takes about 15 minutes.

### 1. Install the app

Download Wisp for Windows (`.exe`) or Linux (`.deb` or `.AppImage`) from the [latest release](https://github.com/myutx/Wisp/releases/latest). Wisp also needs FFmpeg:

- Windows: run `winget install Gyan.FFmpeg` in a terminal, then restart Wisp.
- Linux: install the `ffmpeg` package, for example `sudo apt install ffmpeg`.

Open Wisp, choose a password for your library, and choose **Add a capture folder** to add the folder your recorder saves clips to. New clips in that folder appear automatically. Then open **Settings → Gallery connection**, choose **Create a key**, and choose **Copy key**. Your gallery's setup asks for it.

### 2. Choose where the gallery runs and who can open it

| The gallery computer | Set it up with |
| --- | --- |
| Linux: this PC, another computer, or a VPS | [The installer](#3-set-up-the-gallery) |
| Windows: this PC or another computer | [Docker](#3-set-up-the-gallery) |

| Who watches | What you also need |
| --- | --- |
| People on your home or office network | Nothing |
| Friends anywhere, from a computer at home | A domain (a free dynamic DNS name works) and ports 80 and 443 forwarded on your router |
| Friends anywhere, from a VPS | A domain, and ports 80, 443 and 2222 open in the provider's firewall |

With a domain, setup turns on HTTPS using [Caddy](https://caddyserver.com), which gets and renews the certificate by itself. Point a DNS A record for the domain at your public IP address (your router shows it) or at the VPS. Some home internet connections share one public address between customers (CGNAT), so port forwarding can't work; a VPS does.

### 3. Set up the gallery

**With the installer (Linux).** On the gallery computer, open a terminal and run:

~~~sh
curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash
~~~

Paste your key when it asks, then choose how friends will connect. It sets up everything for that choice and starts the gallery. On a new VPS, create a normal user and log in as them first, for example `adduser wisp && usermod -aG sudo wisp`, then `ssh wisp@your-server`.

**With Docker (Windows, or any computer with Docker).** Install [Docker Desktop](https://docs.docker.com/desktop/setup/install/windows-install/) on Windows, or [Docker Engine with Compose](https://docs.docker.com/engine/install/) on Linux. Get Wisp's source with Git, or download the ZIP from [GitHub](https://github.com/myutx/Wisp) and open a terminal in the unzipped folder instead of the first two lines:

~~~sh
git clone https://github.com/myutx/Wisp.git
cd Wisp
docker compose build
docker compose run --rm setup
docker compose up -d
~~~

Setup asks for your key and how friends will connect. With your own domain, start the gallery with `docker compose --profile https up -d` instead. The first build takes a few minutes.

### 4. Connect Wisp to your gallery

Setup prints a code that starts with `wisp-setup:`. Paste it into step 3 of **Settings → Gallery connection**, choose **Test connection**, then **Save connection**.

To share a clip, open it, choose **Public** or **Unlisted**, and choose **Publish**. When it finishes, choose **Copy link**.

## Using Wisp

- **Find clips:** captures are grouped by day. Filter by game in the sidebar, or press `/` to search titles and tags.
- **Watch and edit:** click a clip to open it. Use the arrow keys to move between clips and **Esc** to close.
- **Organize several clips:** press `X` or Ctrl-click to select clips. Shift-click selects a range. Then share, set a game, or trash them together.
- **Game icons:** Wisp finds icons on Steam for games it recognizes by name. Right-click a game to choose your own image or search again. **Settings → Library and games** turns the search off; only game names are sent to Steam.
- **Previews:** hover a clip to preview it. The line along the bottom shows how far it has played. The speaker button in the toolbar turns preview sound on or off. The gallery website has the same button.
- **Zoom:** press Ctrl `+`, Ctrl `−`, or Ctrl `0`, or hold Ctrl and scroll.
- **Settings:** press Ctrl `,`.
- **Keyboard shortcuts:** **Settings → Keyboard shortcuts** lists them all. Choose one to change it, then press the new keys. The keys above are the defaults.

## Troubleshooting

**Test connection can't reach the gallery.** Check that the gallery computer is on and that the address and upload port match the setup code. On your network, its address may have changed: run setup again and paste the new code. Reserving the address for that computer in your router's settings keeps it from changing.

**Friends can't open your domain.** Check the DNS record, then that ports 80 and 443 reach the gallery computer. Some routers can't open their own public address from inside your network, so test from a phone on mobile data.

**Other devices on your network can't open the gallery.** A firewall may block it. The installer opens ufw and firewalld when you allow it. For other firewalls, allow TCP ports 8080 and 2222.

**Common commands:**

| | Installer | Docker, in the Wisp folder |
| --- | --- | --- |
| Print the setup code again | Run the installer with `--code` | `docker compose run --rm setup code` |
| Change how friends connect | Run the installer again | `docker compose run --rm setup`, then the command it prints |
| Update | Run the installer again | `git pull`, then `docker compose up -d --build`. With a domain, add `--profile https` before `up` |
| See the logs | `journalctl --user -u wisp-gallery -u wisp-sftp -n 50` | `docker compose logs` |
| Remove | Run the installer with `--uninstall` | `docker compose --profile https down` |

To pass an option to the installer, add it after `bash -s --`, for example:

~~~sh
curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash -s -- --code
~~~

Removing keeps your published captures. Don't add `-v` to the Docker command unless you want to delete them permanently.

## Clips and formats

Wisp accepts MP4 with H.264, H.265, AV1, or VP9 and AAC audio, and WebM with AV1 or VP9 and Opus or Vorbis audio. Video may be 8-bit or 10-bit 4:2:0, and silent clips work in both containers. Wisp publishes the original recording or image as-is. Playback uses the codecs available in the viewer's browser. [Windows browser playback support](https://learn.microsoft.com/en-us/troubleshoot/microsoft-edge/development/video-playback-issues)

### Transcode a capture

Open a video's menu and choose **Transcode video**. Choose a codec and **Auto**, **CPU**, **AMD GPU**, or **NVIDIA GPU**, then save the encoded copy to a new file. Each encoder depends on the FFmpeg build and the available driver. Auto tries supported hardware encoders and falls back to software. CPU encoding uses FFmpeg with libx264, libx265, libsvtav1 or libaom-av1, and libvpx-vp9. VP9 output uses WebM and Opus. H.264, H.265, and AV1 output use MP4 and AAC. **Convert HDR to SDR** uses the FFmpeg `zscale` and `tonemap` filters for PQ or HLG sources. [AMD FFmpeg support](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/wiki/FFmpeg-and-AMF-HW-Acceleration) · [NVIDIA FFmpeg support](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.0/ffmpeg-with-nvidia-gpu/index.html)

### Publish multiple qualities

When you publish a video for the first time, open **Upload options** and enable **Create lower-quality versions**. Wisp keeps the original and creates 720p, 480p, and 360p versions below the source height. The copies use 8-bit H.264 and SDR for broad playback. Viewers can choose a quality or use **Auto**, which steps down when playback keeps buffering. The original stays available to download.

## More

- [Hosting guide](docs/HOSTING.md): what the installer and Docker set up, sharing with friends anywhere, your own web server, manual and Windows setups, and moving hosts.
- [Build and test Wisp](docs/BUILDING.md)

## License

Wisp is licensed under the GNU Affero General Public License, version 3. See [LICENSE](LICENSE).
