# Host the Wisp gallery

The [README](../README.md#2-set-up-the-gallery-computer) covers the quickest setup: one command on a Linux computer on your home network. This guide covers what that installer does and the other ways to host the gallery.

- [What the installer does](#what-the-installer-does)
- [Share outside your home network](#share-outside-your-home-network)
- [Manual Linux setup](#manual-linux-setup)
- [Windows host](#windows-host)
- [Docker with the system SSH server](#docker-with-the-system-ssh-server)
- [Move to a VPS](#move-to-a-vps)

Every setup ends with the same values in Wisp under **Settings → Gallery connection**: the host's address, its upload (SFTP) port, the account `wisp-publisher`, the host's SHA256 fingerprint, and the gallery address. The installer packs these into a setup code. For the other setups, open **Connection details** under step 3 and enter them yourself. **Read from host** fills in the fingerprint; compare it with the one on the host before saving.

## What the installer does

`deploy/install-host.sh` runs as your normal user and sets up two systemd user services. Nothing runs as root. It asks for your password only to install a missing package, open the firewall, or keep Wisp running after you log out.

| Path | Contents |
| --- | --- |
| `~/.local/share/wisp/bin` | The `wisp-gallery` web server and the `wisp-sftp.py` upload endpoint |
| `~/.local/share/wisp/data/published` | Published captures. Back this up. |
| `~/.local/share/wisp/data/staging` | Uploads in progress |
| `~/.local/share/wisp/sftp` | The publisher key Wisp accepts and the host's own SSH key |
| `~/.local/share/wisp/lib/sftp-python` | [asyncssh](https://asyncssh.readthedocs.io/) 2.24.2, installed with pip |
| `~/.config/wisp/gallery.env`, `sftp.env` | Addresses and ports |
| `~/.config/systemd/user/wisp-*.service` | The two services |

The upload endpoint accepts only the `wisp-publisher` account with your publisher key. It can write only to the staging and published folders.

The installer downloads the gallery for x86_64 or aarch64 from the [latest release](https://github.com/myutx/Wisp/releases/latest) and checks its SHA-256 checksum. To use your own binary instead, pass `--gallery-bin`.

The installer builds the gallery itself if there's no release for your computer, or if the download or checksum check fails. It also builds when you run it from a checkout, pass `--source`, or set `WISP_REF` to something other than `master`. Building uses Rust 1.88 or newer. If Rust is missing it offers to install it with [rustup](https://rustup.rs) for your user. A build needs about 1 GB of free space and a few minutes the first time.

The installer requires systemd, Python 3.10 or newer with pip, and `ssh-keygen`. It offers to install anything missing with apt, dnf, pacman, or zypper.

### Options

Pass options after `bash -s --` when you pipe the script, or directly when you run it from a checkout.

~~~sh
curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash -s -- --gallery-port 8090
~~~

| Option | Effect |
| --- | --- |
| `--key "ssh-ed25519 …"`, `--key-file PATH` | Publisher key, instead of pasting it |
| `--ip ADDRESS` | Address to listen on, instead of the detected one |
| `--gallery-port PORT`, `--sftp-port PORT` | Ports, instead of 8080 and 2222 |
| `--public-url URL` | Address in share links, such as `https://clips.example.com` |
| `--gallery-bin PATH` | Use this `wisp-gallery` instead of downloading or building one |
| `--source DIR` | Build from a local checkout instead of downloading Wisp |
| `--yes` | Accept every default answer, for unattended installs |
| `--code` | Print the setup code again |
| `--uninstall` | Remove the services and programs. Published captures and keys stay in `~/.local/share/wisp`. |

Run the installer again to update Wisp or change its address. It keeps your keys, so the fingerprint stays the same. If the address or ports change, paste the new setup code into Wisp.

### Check on the services

~~~sh
systemctl --user status wisp-gallery wisp-sftp
journalctl --user -u wisp-gallery -u wisp-sftp -n 50
~~~

## Share outside your home network

By default, share links work only for devices on your network. To share with anyone, put the gallery behind HTTPS on a domain you control. The upload port stays on your home network.

1. Point a reverse proxy or tunnel at the gallery, for example `http://192.168.1.50:8080`. The [Caddy example](../deploy/Caddyfile) gets a certificate automatically. If you use a CDN, bypass its cache for the gallery hostname so unpublishing takes effect right away.
2. Run the installer again with your public address so share links use it.

   ~~~sh
   curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash -s -- --public-url https://clips.example.com
   ~~~

3. Paste the new setup code into Wisp, or change **Gallery address** under **Connection details**.

## Manual Linux setup

With systemd, Python 3.10 or newer, and pip on the host, you can do what the installer does by hand. Build the gallery on the host from the repository root and install both services.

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

In Wisp, open **Settings → Gallery connection** and choose **Create a key**, or **Use an existing key…** for an Ed25519 key without a passphrase. Copy the public key to `~/.local/share/wisp/sftp/authorized.pub` on the host and set that file to mode 600. The private key stays on the gaming PC. On the host, generate a separate key for the SFTP service and set the bind addresses to the host's private IPv4 address.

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

In Wisp, enter the host's address, port `2222`, account `wisp-publisher`, the SHA256 fingerprint from the last command, and `http://192.168.1.50:8080` with your host's address as the gallery address. To keep the services running after logout, run `loginctl enable-linger`.

## Windows host

Build the gallery with `cargo build --locked --release -p wisp-gallery` or use the Windows gallery artifact from GitHub Actions. Install Windows OpenSSH Server and create a dedicated local non-administrator account named `wisp-publisher`. Add your publisher key from Wisp to the account's `.ssh\authorized_keys`. [Microsoft OpenSSH setup](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_install_firstuse) · [Key authentication](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_keymanagement)

Create `C:\Wisp\staging` and `C:\Wisp\published` on the same local filesystem. Give Administrators or SYSTEM ownership of the `C:\Wisp` root. Give the publishing account Modify access to its two child directories and the gallery account Read access to `published`. Add this match block to `%ProgramData%\ssh\sshd_config`. Validate it with `sshd.exe -t` before restarting the OpenSSH Server service. [Microsoft server configuration](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh-server-configuration) · [Chroot permissions](https://learn.microsoft.com/en-us/troubleshoot/windows-server/system-management-components/troubleshoot-sftp-issues-using-openssh)

~~~text
Match User wisp-publisher
    AuthenticationMethods publickey
    PubkeyAuthentication yes
    PasswordAuthentication no
    ChrootDirectory C:/Wisp
    ForceCommand internal-sftp -d /
    DisableForwarding yes
    PermitTTY no
Match all
~~~

Run the gallery in PowerShell. Replace the example address with your host's private IPv4 address, and allow traffic to your gallery and SFTP ports from the local network in Windows Firewall.

~~~powershell
$env:WISP_PUBLISHED_DIR = 'C:\Wisp\published'
$env:WISP_BIND = '192.168.1.50:8080'
$env:WISP_PUBLIC_URL = 'http://192.168.1.50:8080'
.\wisp-gallery.exe
~~~

In Wisp, use your host's address, the configured SSH port, and `wisp-publisher`. Get the SFTP server fingerprint with `ssh-keygen -lf "$env:ProgramData\ssh\ssh_host_ed25519_key.pub" -E sha256` on the host. Use the gallery address from `WISP_PUBLIC_URL`.

## Docker with the system SSH server

This setup runs the gallery in a container and receives uploads through the host's OpenSSH server.

### Set up uploads

Create a dedicated account and a root-owned chroot. Give the publisher write access to its two child directories. The gallery process receives the numeric **wisp-read** GID, which grants read access to the published mount.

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

Copy your publisher key from Wisp. Put it on a single line prefixed with **restrict** in **/etc/ssh/wisp-keys/wisp-publisher**, and make that file root-owned and mode 0644.

Install **deploy/sshd-wisp.conf** in the host's SSH configuration include directory. Verify the settings with **sudo sshd -t** before reloading the SSH service. Keep the SFTP port reachable from the LAN. Read the host fingerprint from the host's SSH public host key and enter it in Wisp. Wisp verifies the negotiated Ed25519 host key before authenticating the publishing account.

~~~sh
sudo ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub -E sha256
~~~

### Run the gallery on your network

Run these commands on the host from the repository root. Replace the example address with the host's private IPv4 address. The gallery listens on that address and reads from the `published` directory created above. See the [Docker run reference](https://docs.docker.com/reference/cli/docker/container/run/).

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

Open `http://192.168.1.50:8080/` with your host's address on a device on the same network. Enter that address in Wisp so copied links use it.

### Run the gallery behind HTTPS

Copy `deploy/wisp.env.example` to `deploy/wisp.env`, then fill in your HTTPS origin, actual published path, and numeric GID. Launch the gallery with Docker Compose.

~~~sh
docker compose --env-file deploy/wisp.env up -d --build
curl -I http://127.0.0.1:8080/healthz
~~~

Point your HTTPS reverse proxy or tunnel at `http://127.0.0.1:8080`. If you use a CDN, bypass its cache for the gallery hostname so fresh requests respect unpublishing. See the [Caddy example](../deploy/Caddyfile).

For either Docker setup, `docker load -i wisp-gallery-0.1.0-linux-amd64.tar.gz` can load an exported image in place of a local build. Keep the host awake and reachable for viewers.

## Move to a VPS

Copy the contents of **published/** and preserve each share ID directory. Set up the same SFTP layout and gallery on the VPS. Point the same public HTTPS origin at the VPS, then update the host and fingerprint in Wisp. Wisp verifies the last confirmed manifest on a newly configured destination before applying a change there. Resolve pending operations against their recorded host before retiring it.
