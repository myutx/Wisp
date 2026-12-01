# Wisp

Wisp is a self-hosted capture publisher. The Tauri desktop app indexes clips and screenshots on the gaming PC. The Axum gallery on the hosting laptop serves the copies you choose to publish. Once an upload is confirmed, the laptop can serve it while the gaming PC is off.

New captures start private. Public captures appear in the gallery. Unlisted captures work through their direct link. Saving locally edits the PC catalog. Updating a publication changes the hosted title, tags or visibility while keeping its link. Unpublishing takes the hosted copy offline. Trash is recoverable and leaves the recording in its source folder.

## Build and test

Install a stable Rust toolchain with Cargo. On Linux, the desktop also needs the Tauri system dependencies and WebKitGTK 4.1. On Windows, use the MSVC toolchain, Microsoft C++ Build Tools, and WebView2. Both desktop platforms need FFmpeg and FFprobe on PATH. On Linux, install the GStreamer H.264 and AAC playback plugins for the system WebView. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

From this directory, run the backend tests. On Linux these use FFmpeg and OpenSSH's standalone SFTP server. Set WISP_SFTP_SERVER only if the server is installed outside the standard distribution paths.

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

Run the desktop in the bundled WebView or build its installer from the desktop directory.

~~~sh
cargo install tauri-cli --version '^2' --locked
cd desktop
cargo tauri dev
cargo tauri build --bundles deb,appimage
~~~

On Windows, run `cargo tauri build --bundles nsis` in the desktop directory. Look for bundles under `target/release/bundle/` at the workspace root. Run **Build Wisp packages** in GitHub Actions to build the Linux and Windows packages and export the Linux AMD64 gallery image.

## Native Linux host on a local network

With systemd, Python 3.10 or newer, and pip on the host, you can run the gallery and its key-only SFTP endpoint as user services. Build the gallery on the host from the repository root and install both services.

~~~sh
cargo build --locked --release -p wisp-gallery
wisp_home="$HOME/.local/share/wisp"
install -d -m 700 "$wisp_home" "$wisp_home/bin" "$wisp_home/data" \
  "$wisp_home/data/staging" "$wisp_home/data/published" "$wisp_home/sftp" \
  "$wisp_home/lib/sftp-python" \
  "$HOME/.config/wisp" "$HOME/.config/systemd/user"
install -m 700 target/release/wisp-gallery "$wisp_home/bin/wisp-gallery"
install -m 700 deploy/wisp-sftp.py "$wisp_home/bin/wisp-sftp.py"
python3 -m pip install --target "$wisp_home/lib/sftp-python" 'asyncssh==2.24.2'
install -m 644 deploy/wisp-gallery.service deploy/wisp-sftp.service "$HOME/.config/systemd/user/"
~~~

Generate a dedicated Ed25519 publisher key without a passphrase on the gaming PC with `ssh-keygen -t ed25519 -N '' -f ~/.ssh/wisp-publisher`. Copy its **public** key to `~/.local/share/wisp/sftp/authorized.pub` on the host. Set that file to mode 600 and keep the private key on the gaming PC. On the host, generate a separate Ed25519 key for the SFTP service and set the bind addresses to the host's private IPv4 address.

~~~sh
chmod 600 "$wisp_home/sftp/authorized.pub"
ssh-keygen -t ed25519 -N '' -f "$wisp_home/sftp/host-key"
lan_ip=192.168.1.50
printf 'WISP_BIND=%s:8080\nWISP_PUBLIC_URL=http://%s:8080\n' "$lan_ip" "$lan_ip" \
  > "$HOME/.config/wisp/gallery.env"
printf 'WISP_SFTP_BIND=%s:2222\n' "$lan_ip" > "$HOME/.config/wisp/sftp.env"
systemctl --user daemon-reload
systemctl --user enable --now wisp-gallery.service wisp-sftp.service
curl --fail --show-error -I "http://${lan_ip}:8080/healthz"
ssh-keygen -lf "$wisp_home/sftp/host-key.pub" -E sha256
~~~

In the publisher, use the host's LAN IP, SFTP port `2222`, account `wisp-publisher`, the publisher's private key, and the SHA256 fingerprint from the previous command. Use `http://192.168.1.50:8080` with your host's address as the gallery URL. To keep the services running after logout, enable lingering for the account that runs them with `loginctl enable-linger`.

## Set up uploads on the host

For the Docker gallery setup below, create a dedicated account and a root-owned chroot. Give the publisher write access to its two child directories. The gallery process receives the numeric **wisp-read** GID, which grants read access to the published mount.

~~~sh
sudo groupadd --system wisp-read
sudo useradd --system --no-create-home --home-dir / --shell /usr/sbin/nologin --gid wisp-read wisp-publisher
sudo install -d -o root -g root -m 0755 /srv/wisp
sudo install -d -o wisp-publisher -g wisp-read -m 2700 /srv/wisp/staging
sudo install -d -o wisp-publisher -g wisp-read -m 2750 /srv/wisp/published
sudo install -d -o root -g root -m 0755 /etc/ssh/wisp-keys
getent group wisp-read
~~~

Keep staging and published under the same filesystem. The gallery mounts the published directory itself and keeps that mount root stable across updates.

Generate a dedicated Ed25519 key on the gaming PC. The publisher currently uses a key file without a passphrase and relies on the PC's user permissions and disk protection for the file. Keep the private key on the gaming PC. Put the public key on a single line prefixed with **restrict** in **/etc/ssh/wisp-keys/wisp-publisher** and make that file root-owned and mode 0644.

~~~sh
ssh-keygen -t ed25519 -f ~/.ssh/wisp-publisher -C wisp-publisher
~~~

Install **deploy/sshd-wisp.conf** in the laptop's SSH configuration include directory. Verify the settings with **sudo sshd -t** before reloading the SSH service. Keep the SFTP port reachable from the LAN. Read the host fingerprint from the laptop's SSH public host key and enter it in the publisher. Wisp verifies the negotiated Ed25519 host key before authenticating the publishing account.

~~~sh
sudo ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub -E sha256
~~~

## Run the gallery

### Local network

Run these commands on the hosting machine from the repository root. Replace the example address with the host's private IPv4 address on your Wi-Fi or wired LAN. The gallery listens on that address and reads from the `published` directory created above. See the [Docker run reference](https://docs.docker.com/reference/cli/docker/container/run/).

~~~sh
lan_ip=192.168.1.50
wisp_read_gid=$(getent group wisp-read | cut -d: -f3)
docker build -t wisp-gallery:0.1.0 .
docker run -d --name wisp-gallery --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --group-add "$wisp_read_gid" \
  --publish "${lan_ip}:8080:8080" \
  --env "WISP_PUBLIC_URL=http://${lan_ip}:8080" \
  --mount type=bind,src=/srv/wisp/published,dst=/published,readonly \
  wisp-gallery:0.1.0
curl --fail --show-error -I "http://${lan_ip}:8080/healthz"
~~~

Open `http://192.168.1.50:8080/` with your host's address on a phone or computer connected to the same network. Enter that origin in the publisher so copied links use the LAN address.

### Public HTTPS

Copy `deploy/wisp.env.example` to `deploy/wisp.env`, then fill in your HTTPS origin, actual published path, and numeric GID. Launch the gallery with Docker Compose.

~~~sh
docker compose --env-file deploy/wisp.env up -d --build
curl -I http://127.0.0.1:8080/healthz
~~~

Point your HTTPS reverse proxy or tunnel at `http://127.0.0.1:8080`. If you use a CDN, bypass its cache for the gallery hostname so fresh requests respect unpublishing. See the [Caddy example](deploy/Caddyfile).

For either setup, `docker load -i wisp-gallery-0.1.0-linux-amd64.tar.gz` can load an exported image in place of a local build. Keep the host awake and reachable for viewers.

## Gaming PC

1. Launch Wisp and set the local owner password.
2. Use **Add folder** to watch a capture or screenshot directory. Use **Add files** for individual captures. Select a watched folder in the sidebar to set its default game tag.
3. Open **Settings** and enter the host's address and SFTP port, the SFTP account, the dedicated private key path, and the verified host fingerprint. Enter the LAN or public HTTPS gallery origin separately.
4. Select a capture and check its title and tags. Choose Public or Unlisted and publish. Use **Copy link** after confirmation. For pending operations, **Retry** queries the host before resuming.

Wisp sends the chosen recording or image as-is alongside the generated thumbnail and manifest. The source media can carry embedded file metadata. The private desktop catalog and app password hash live under the OS app-data directory. Local playback of very large files requires a WebView that sends byte-range requests.

## VPS migration

Copy the contents of **published/** and preserve each share ID directory. Set up the same SFTP layout and Compose configuration on the VPS. Point the same public HTTPS origin at the VPS, then update the publisher's target and pinned fingerprint. Wisp verifies the last confirmed manifest on a newly configured destination before applying a change there. Resolve pending operations against their recorded host before retiring it.

## License

Wisp is licensed under the GNU Affero General Public License, version 3. See [LICENSE](LICENSE).
