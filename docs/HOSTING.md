# Host the Wisp gallery

The [README](../README.md#get-started) covers the quickest setups. This guide explains what they do, how to share with friends anywhere, and other ways to host.

- [Where the gallery can run](#where-the-gallery-can-run)
- [The Linux installer](#the-linux-installer)
- [Docker](#docker)
- [Share with friends anywhere](#share-with-friends-anywhere)
- [Manual Linux setup](#manual-linux-setup)
- [Windows without Docker](#windows-without-docker)
- [Move to another host](#move-to-another-host)

Every setup ends with the same values in Wisp under **Settings → Gallery connection**: the upload address and port, the account `wisp-publisher`, the host's SHA256 fingerprint, and the gallery address. The installer and Docker setup pack these into a setup code. For the other setups, open **Connection details** under step 3 and enter them yourself. **Read from host** fills in the fingerprint; compare it with the one on the host before saving.

## Where the gallery can run

| Computer | Set it up with |
| --- | --- |
| Linux, including the PC that runs the Wisp app | [The installer](#the-linux-installer), or [Docker](#docker) |
| Windows, including the PC that runs the Wisp app | [Docker](#docker), or [Windows' own SSH server](#windows-without-docker) |
| VPS or rented server | [The installer](#the-linux-installer) or [Docker](#docker), [with your domain](#share-with-friends-anywhere) |

Friends can watch while the gallery computer is on and connected. If it's also your PC, turn off sleep or expect links to stop working while it sleeps.

## The Linux installer

`deploy/install-host.sh` runs as your normal user and sets up two systemd user services. Wisp itself never runs as root. The installer asks for your password only to install a missing package, set up HTTPS, open the firewall, or keep Wisp running after you log out.

It asks how friends will open your gallery:

1. **Only your network.** The gallery and uploads listen on the computer's network address. Links look like `http://192.168.1.50:8080`.
2. **Your domain, from a computer at home or in an office.** Caddy serves `https://your-domain` and forwards to the gallery. Uploads still go to the network address.
3. **Your domain, from a VPS.** Caddy serves `https://your-domain`. The gallery listens only on the server itself, and uploads go to your domain.

| Path | Contents |
| --- | --- |
| `~/.local/share/wisp/bin` | The `wisp-gallery` web server and the `wisp-sftp.py` upload endpoint |
| `~/.local/share/wisp/data/published` | Published captures. Back this up. |
| `~/.local/share/wisp/data/staging` | Uploads in progress |
| `~/.local/share/wisp/sftp` | The publisher key Wisp accepts and the host's own SSH key |
| `~/.local/share/wisp/lib/sftp-python` | [asyncssh](https://asyncssh.readthedocs.io/) 2.24.2, installed with pip |
| `~/.config/wisp/*.env` | Addresses, ports and how you share |
| `~/.config/systemd/user/wisp-*.service` | The two services |
| `/etc/caddy/Caddyfile` | With a domain, a block between `# >>> wisp` and `# <<< wisp`. Everything else is kept, and the previous file is saved as `Caddyfile.wisp-backup`. |

The upload endpoint accepts only the `wisp-publisher` account with your publisher key. It can write only to the staging and published folders.

The installer downloads the gallery for x86_64 or aarch64 from the [latest release](https://github.com/myutx/Wisp/releases/latest) and checks its SHA-256 checksum. To use your own binary instead, pass `--gallery-bin`.

The installer builds the gallery itself if there's no release for your computer, or if the download or checksum check fails. It also builds when you run it from a checkout, pass `--source`, or set `WISP_REF` to something other than `master`. Building uses Rust 1.88 or newer. If Rust is missing it offers to install it with [rustup](https://rustup.rs) for your user. A build needs about 1 GB of free space and a few minutes the first time.

The installer requires systemd, Python 3.10 or newer with pip, and `ssh-keygen`. It offers to install anything missing, including Caddy, with apt, dnf, pacman, or zypper. Run it as a normal user; on a new VPS, create one first with `adduser wisp && usermod -aG sudo wisp` and log in with `ssh wisp@your-server`.

### Options

Pass options after `bash -s --` when you pipe the script, or directly when you run it from a checkout.

~~~sh
curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash -s -- --access server --domain clips.example.com
~~~

| Option | Effect |
| --- | --- |
| `--key "ssh-ed25519 …"`, `--key-file PATH` | Publisher key, instead of pasting it |
| `--access network\|domain\|server` | How friends connect: your network, your domain from home, or your domain on a VPS |
| `--domain NAME` | Domain for HTTPS with Caddy |
| `--upload-host HOST` | Where the app sends uploads, if not the default |
| `--ip ADDRESS` | Address to listen on, instead of the detected one |
| `--gallery-port PORT`, `--sftp-port PORT` | Ports, instead of 8080 and 2222 |
| `--public-url URL` | Address in share links, if your own web server handles HTTPS |
| `--gallery-bin PATH` | Use this `wisp-gallery` instead of downloading or building one |
| `--source DIR` | Build from a local checkout instead of downloading Wisp |
| `--yes` | Accept every default answer, for unattended installs |
| `--code` | Print the setup code again |
| `--uninstall` | Remove the services, programs and Wisp's Caddy block. Published captures and keys stay in `~/.local/share/wisp`. |

Run the installer again to update Wisp or change how you share. It keeps your keys, so the fingerprint stays the same, and keeps your earlier answers as defaults. If the setup code changes, it says so; paste the new one into Wisp.

### Check on the services

~~~sh
systemctl --user status wisp-gallery wisp-sftp
journalctl --user -u wisp-gallery -u wisp-sftp -n 50
journalctl -u caddy -n 50
~~~

## Docker

The same steps work with Docker Desktop on Windows, Docker Engine on Linux, and on a VPS. From Wisp's source folder:

~~~sh
docker compose build
docker compose run --rm setup
docker compose up -d
~~~

Setup asks for your publisher key and how friends connect, then prints the setup code and the next command. With a domain, start with `docker compose --profile https up -d`, which adds Caddy for HTTPS. To skip the questions, pass options such as `docker compose run --rm setup --key "ssh-ed25519 …" --address 192.168.1.50`, or `--domain clips.example.com` with `--upload-host` for where the app sends uploads.

| Service | Role |
| --- | --- |
| `gallery` | The website, on port 8080 |
| `uploads` | The upload endpoint for the Wisp app, on port 2222 |
| `setup` | Runs once, when you call it |
| `caddy` | HTTPS for your domain, on ports 80 and 443, only with `--profile https` |

Published captures are in the `wisp_data` volume, settings in `wisp_config`, and the upload endpoint's identity in `wisp_keys`. Back up captures with `docker compose cp gallery:/data/published ./wisp-backup`. `docker compose --profile https down` stops everything and keeps the volumes; adding `-v` deletes them permanently.

To change ports or limit where the gallery listens, create a file named `.env` next to `compose.yaml`, then run setup again:

~~~ini
WISP_GALLERY_PORT=8090
WISP_UPLOAD_PORT=2223
# On a VPS with a domain, keep the unencrypted port private:
WISP_GALLERY_ADDRESS=127.0.0.1
~~~

**On Windows**, keep Docker Desktop running; turn on **Start Docker Desktop when you sign in** in its settings. If Windows asks, allow Docker through the firewall for private networks. Use `ipconfig` to find the PC's address; if the Wisp app runs on the same PC, uploads can also use `127.0.0.1`.

A computer that can't build can load the image exported by **Build Wisp packages** in GitHub Actions with `docker load -i wisp-host-0.1.0-linux-amd64.tar.gz`, then skip `docker compose build`.

## Share with friends anywhere

Friends outside your network need a public HTTPS address. You need a domain or subdomain you control; free dynamic DNS services give you a name that follows a changing home IP address.

**From a computer at home**

1. Add a DNS A record for the domain with your public IP address. Your router's status page shows it.
2. Forward TCP ports 80 and 443 on your router to the gallery computer, and reserve that computer's address in the router.
3. Run the installer and choose 2, or run Docker setup and choose your own domain.

If your router's public address differs from what websites report as your IP, your provider likely shares it between customers (CGNAT), and port forwarding won't work. Use a VPS instead, or ask your provider for a public address.

Uploads stay on your network. To upload while away, forward TCP port 2222 as well and set the upload address to your domain (`--upload-host`, or answer Docker setup with the domain).

**On a VPS**

1. Add a DNS A record for the domain with the server's address.
2. Allow TCP ports 80, 443 and 2222 in the provider's firewall.
3. Run the installer and choose 3, or run Docker setup with your domain and keep the upload address as the domain.

The upload port accepts only your publisher key.

### Your own web server

If you already run a web server, point it at the gallery, for example `http://192.168.1.50:8080`, and run the installer with `--public-url https://clips.example.com`. The [Caddy example](../deploy/Caddyfile) shows the idea. If you put a CDN in front, bypass its cache for the gallery so unpublishing takes effect right away. Check a CDN or tunnel's terms before sending video through it; Cloudflare, for example, [limits video on its Free, Pro and Business plans](https://developers.cloudflare.com/fundamentals/reference/policies-compliances/delivering-videos-with-cloudflare/).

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

In Wisp, open **Settings → Gallery connection** and choose **Create a key**, or **Use an existing key…** for an Ed25519 key without a passphrase. Copy the public key to `~/.local/share/wisp/sftp/authorized.pub` on the host and set that file to mode 600. The private key stays on the PC with the Wisp app. On the host, generate a separate key for the SFTP service and set the bind addresses to the host's private IPv4 address.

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

In Wisp, enter the host's address, port `2222`, account `wisp-publisher`, the SHA256 fingerprint from the last command, and `http://192.168.1.50:8080` with your host's address as the gallery address. To keep the services running after logout, run `loginctl enable-linger`. For access outside your network, put your own [web server](#your-own-web-server) in front.

## Windows without Docker

[Docker](#docker) is the simpler way to host on Windows. To use Windows' own SSH server instead, build the gallery with `cargo build --locked --release -p wisp-gallery` or use the Windows gallery artifact from GitHub Actions. Install Windows OpenSSH Server and create a dedicated local non-administrator account named `wisp-publisher`. Add your publisher key from Wisp to the account's `.ssh\authorized_keys`. [Microsoft OpenSSH setup](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_install_firstuse) · [Key authentication](https://learn.microsoft.com/en-us/windows-server/administration/openssh/openssh_keymanagement)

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

## Move to another host

Copy the contents of **published/** and keep each share ID folder. Set up the gallery on the new computer, point your domain at it, and paste its setup code into Wisp. Wisp verifies the last confirmed manifest on a newly configured destination before applying a change there. Resolve pending operations against their recorded host before retiring it.
