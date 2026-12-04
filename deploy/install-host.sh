#!/usr/bin/env bash
# Install the Wisp gallery and its upload endpoint on a Linux computer.
#
# Run it in a terminal as your normal user (not root):
#   curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash
# Or from a checkout of the Wisp repository:
#   bash deploy/install-host.sh
#
# Run it again at any time to update Wisp or change its address. Use --help for options.

set -euo pipefail

REPO="${WISP_REPO:-myutx/Wisp}"
REF="${WISP_REF:-master}"
ASYNCSSH_VERSION="2.24.2"
MIN_RUST_MINOR=88
WISP_HOME="$HOME/.local/share/wisp"
CONFIG_DIR="$HOME/.config/wisp"
UNIT_DIR="$HOME/.config/systemd/user"
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/wisp"
ACCOUNT="wisp-publisher"

mode=install
assume_yes=0
key_arg=""
key_file=""
ip_arg=""
gallery_port=""
sftp_port=""
public_url_arg=""
gallery_bin=""
source_dir=""
local_checkout=0

if [ -t 1 ]; then
  bold=$'\033[1m' dim=$'\033[2m' red=$'\033[31m' green=$'\033[32m' yellow=$'\033[33m' cyan=$'\033[36m' reset=$'\033[0m'
else
  bold="" dim="" red="" green="" yellow="" cyan="" reset=""
fi

usage() {
  cat <<EOF
Install the Wisp gallery and upload endpoint as services for your user.

Usage: install-host.sh [options]
       curl -fsSL https://raw.githubusercontent.com/$REPO/$REF/deploy/install-host.sh | bash -s -- [options]

Options:
  --key "ssh-ed25519 AAAA..."  Publisher key copied from Wisp (Settings, Gallery connection)
  --key-file PATH              Read the publisher key from a file
  --ip ADDRESS                 This computer's address on your network (detected by default)
  --gallery-port PORT          Gallery web port (default 8080)
  --sftp-port PORT             Upload port (default 2222)
  --public-url URL             Address viewers use, such as https://clips.example.com
  --gallery-bin PATH           Use this wisp-gallery binary instead of downloading or building one
  --source DIR                 Use this Wisp checkout instead of downloading one
  --yes                        Accept the default answer to every question
  --code                       Print the setup code for an existing install and exit
  --uninstall                  Stop and remove Wisp, keeping published captures and keys
  -h, --help                   Show this help
EOF
}

step() { printf '\n%s==>%s %s%s%s\n' "$cyan" "$reset" "$bold" "$*" "$reset"; }
info() { printf '    %s\n' "$*"; }
ok() { printf '    %s✓%s %s\n' "$green" "$reset" "$*"; }
warn() { printf '    %s!%s %s\n' "$yellow" "$reset" "$*" >&2; }
die() {
  printf '\n%sError:%s %s\n' "$red" "$reset" "$1" >&2
  shift
  for line in "$@"; do printf '       %s\n' "$line" >&2; done
  exit 1
}

have_tty() { (: </dev/tty) 2>/dev/null; }

# Run a command that may ask for a password, reading from the terminal when there is one.
with_tty() {
  if have_tty; then "$@" </dev/tty; else "$@"; fi
}

# Print a question on the terminal and echo the answer, or the default without a terminal.
ask() {
  local prompt=$1 default=${2-} reply=""
  if ((assume_yes)) || ! have_tty; then
    printf '%s' "$default"
    return
  fi
  if [ -n "$default" ]; then
    printf '    %s %s[%s]%s: ' "$prompt" "$dim" "$default" "$reset" >/dev/tty
  else
    printf '    %s: ' "$prompt" >/dev/tty
  fi
  IFS= read -r reply </dev/tty || reply=""
  reply=${reply//$'\r'/}
  printf '%s' "${reply:-$default}"
}

confirm() {
  local prompt=$1 default=${2:-y} hint reply
  if ((assume_yes)) || ! have_tty; then
    [ "$default" = y ]
    return
  fi
  if [ "$default" = y ]; then hint="Y/n"; else hint="y/N"; fi
  while :; do
    printf '    %s %s[%s]%s ' "$prompt" "$dim" "$hint" "$reset" >/dev/tty
    IFS= read -r reply </dev/tty || reply=""
    case "${reply:-$default}" in
      [Yy]*) return 0 ;;
      [Nn]*) return 1 ;;
    esac
  done
}

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --proto '=https' --tlsv1.2 "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO- --https-only "$1"
  else
    die "Downloading needs curl or wget." "Install curl with your package manager, then run this installer again."
  fi
}

# Install a package with the system package manager: pkg_install APT DNF PACMAN ZYPPER
pkg_install() {
  local run=()
  if [ "$(id -u)" -ne 0 ]; then run=(sudo); fi
  if command -v apt-get >/dev/null 2>&1; then
    info "Running: ${run[*]} apt-get install -y $1"
    with_tty "${run[@]}" apt-get update -qq && with_tty "${run[@]}" apt-get install -y "$1"
  elif command -v dnf >/dev/null 2>&1; then
    info "Running: ${run[*]} dnf install -y $2"
    with_tty "${run[@]}" dnf install -y "$2"
  elif command -v pacman >/dev/null 2>&1; then
    info "Running: ${run[*]} pacman -S --needed --noconfirm $3"
    with_tty "${run[@]}" pacman -S --needed --noconfirm "$3"
  elif command -v zypper >/dev/null 2>&1; then
    info "Running: ${run[*]} zypper install -y $4"
    with_tty "${run[@]}" zypper --non-interactive install "$4"
  else
    return 1
  fi
}

# Offer to install a missing package: need_package DESCRIPTION APT DNF PACMAN ZYPPER
need_package() {
  local what=$1
  shift
  warn "This computer is missing $what."
  if confirm "Install it now with your package manager? It may ask for your password." y && pkg_install "$@"; then
    return 0
  fi
  die "Wisp needs $what." "Install the '$1' package (Debian/Ubuntu) or your distribution's equivalent, then run this installer again."
}

env_value() {
  local file=$1 name=$2
  [ -f "$file" ] || return 0
  sed -n "s/^$name=//p" "$file" | tail -n 1
}

host_fingerprint() { ssh-keygen -lf "$WISP_HOME/sftp/host-key.pub" -E sha256 | awk '{print $2}'; }

valid_port() { [[ $1 =~ ^[0-9]+$ ]] && (($1 >= 1 && $1 <= 65535)); }

port_in_use() { ss -Hltn "sport = :$1" 2>/dev/null | grep -q .; }

# ---------------------------------------------------------------------------

check_system() {
  step "Checking this computer"
  [ "$(uname -s)" = Linux ] || die "This installer runs on Linux." "For Windows or Docker hosts, follow docs/HOSTING.md in the Wisp repository."
  if [ "$(id -u)" -eq 0 ]; then
    die "Run this installer as your normal user, not as root or with sudo." "It asks for your password only when it needs to install a package."
  fi
  if ! ((assume_yes)) && ! have_tty; then
    die "This installer asks a few questions, so run it in a terminal." "To skip the questions, pass --yes and --key."
  fi
  command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1 ||
    die "Wisp runs as a systemd user service, and no user session was found." "Log in to this computer as your normal user, locally or over SSH, and run the installer again."
  command -v ip >/dev/null 2>&1 && command -v ss >/dev/null 2>&1 ||
    need_package "the ip and ss network tools" iproute2 iproute iproute2 iproute2
  command -v ssh-keygen >/dev/null 2>&1 ||
    need_package "ssh-keygen" openssh-client openssh-clients openssh openssh-clients

  PYTHON=""
  find_python || need_package "Python 3.10 or newer" python3 python3 python python3
  find_python || die "Wisp needs Python 3.10 or newer, and this computer has an older version."
  ok "Python $("$PYTHON" -c 'import platform; print(platform.python_version())') at $PYTHON"
  if ! "$PYTHON" -m pip --version >/dev/null 2>&1; then
    need_package "Python's pip installer" python3-pip python3-pip python-pip python3-pip
    "$PYTHON" -m pip --version >/dev/null 2>&1 || die "pip still isn't available for $PYTHON."
  fi
  ok "systemd user services and ssh-keygen are available"
}

find_python() {
  local candidate
  for candidate in "${WISP_PYTHON:-}" /usr/bin/python3 "$(command -v python3 2>/dev/null || true)"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ] &&
      "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; then
      PYTHON=$candidate
      return 0
    fi
  done
  return 1
}

choose_address() {
  step "Choosing this computer's network address"
  local detected previous
  previous=$(env_value "$CONFIG_DIR/sftp.env" WISP_SFTP_BIND)
  detected=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") { print $(i + 1); exit }}' || true)
  [ -n "$detected" ] || detected=$(hostname -I 2>/dev/null | awk '{print $1}' || true)
  if [ -n "$ip_arg" ]; then
    IP=$ip_arg
  else
    info "Other devices reach Wisp at this address. It's usually 192.168.x.x or 10.x.x.x."
    IP=$(ask "Address" "$detected")
  fi
  [ -n "$IP" ] || die "Couldn't find this computer's network address." "Pass it with --ip, for example --ip 192.168.1.50."
  ip -4 -o addr show 2>/dev/null | awk '{print $4}' | grep -q "^${IP//./\\.}/" ||
    die "$IP isn't an address of this computer." "Check it with: ip -4 addr"
  NETWORK=$("$PYTHON" -c 'import ipaddress, sys; print(ipaddress.ip_interface(sys.argv[1]).network)' \
    "$(ip -4 -o addr show | awk '{print $4}' | grep "^${IP//./\\.}/" | head -n 1)")
  if ! "$PYTHON" -c 'import ipaddress, sys; sys.exit(not ipaddress.ip_address(sys.argv[1]).is_private)' "$IP"; then
    warn "$IP is a public address. Anyone on the internet who finds it can see your public captures."
    confirm "Use it anyway?" n || die "Choose a private address with --ip."
  fi
  if [ -n "$previous" ] && [ "${previous%:*}" != "$IP" ]; then
    warn "Wisp used ${previous%:*} before. You'll paste a new setup code into Wisp after this."
  fi
  ok "Using $IP on network $NETWORK"
  info "${dim}Tip: reserve this address for this computer in your router so it doesn't change.${reset}"

  GALLERY_PORT=$(pick_port "gallery" "$gallery_port" "$(env_value "$CONFIG_DIR/gallery.env" WISP_BIND)" 8080 wisp-gallery.service)
  SFTP_PORT=$(pick_port "upload" "$sftp_port" "$previous" 2222 wisp-sftp.service)
  [ "$GALLERY_PORT" != "$SFTP_PORT" ] || die "The gallery and upload ports must be different."
  ok "Gallery port $GALLERY_PORT, upload port $SFTP_PORT"

  local previous_url
  previous_url=$(env_value "$CONFIG_DIR/gallery.env" WISP_PUBLIC_URL)
  if [ -n "$public_url_arg" ]; then
    PUBLIC_URL=${public_url_arg%/}
  elif [[ $previous_url == https://* ]]; then
    PUBLIC_URL=$previous_url
    info "Keeping your public gallery address $PUBLIC_URL"
  else
    PUBLIC_URL="http://$IP:$GALLERY_PORT"
  fi
}

# pick_port NAME REQUESTED PREVIOUS_BIND DEFAULT UNIT
pick_port() {
  local name=$1 port=$2 previous=$3 default=$4 unit=$5 ours=""
  if systemctl --user is-active --quiet "$unit" 2>/dev/null && [ -n "$previous" ]; then ours=${previous##*:}; fi
  [ -n "$port" ] || port=${previous##*:}
  [ -n "$port" ] || port=$default
  while :; do
    valid_port "$port" || die "$port isn't a valid $name port."
    if [ "$port" = "$ours" ] || ! port_in_use "$port"; then
      printf '%s' "$port"
      return
    fi
    warn "Another program already uses port $port." >&2
    if ((assume_yes)); then
      port=$((port + 1))
    else
      port=$(ask "Choose a different $name port" "$((port + 1))")
    fi
  done
}

read_publisher_key() {
  step "Adding your publisher key"
  local authorized="$WISP_HOME/sftp/authorized.pub" key=""
  if [ -n "$key_file" ]; then
    [ -r "$key_file" ] || die "Can't read $key_file."
    key=$(grep -m 1 -v '^[[:space:]]*$' "$key_file" || true)
  elif [ -n "$key_arg" ]; then
    key=$key_arg
  elif [ -s "$authorized" ]; then
    info "Wisp already accepts uploads from $(ssh-keygen -lf "$authorized" -E sha256 | awk '{print $2}')."
    if confirm "Keep that publisher key?" y; then
      PUBLISHER_KEY=$(cat "$authorized")
      ok "Kept the existing publisher key"
      return
    fi
  fi
  while :; do
    if [ -z "$key" ]; then
      ((assume_yes)) && die "Pass your publisher key with --key." "Copy it from Wisp: Settings, Gallery connection, step 1."
      info "In the Wisp app on your gaming PC, open Settings, then Gallery connection."
      info "Create your publisher key, copy it, and paste it here. It starts with ssh-ed25519."
      key=$(ask "Publisher key")
    fi
    key=$(printf '%s' "$key" | tr -d '\r' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
    if [[ $key == -----BEGIN* ]]; then
      if have_tty; then while IFS= read -r -t 0.3 _ </dev/tty; do :; done; fi
      warn "That's a private key. Keep it secret. Paste the public key instead, which starts with ssh-ed25519."
      [ -z "$key_arg$key_file" ] || die "The key you passed is a private key."
      key=""
      continue
    fi
    if valid_public_key "$key"; then
      PUBLISHER_KEY=$key
      ok "Publisher key accepted"
      return
    fi
    [ -z "$key_arg$key_file" ] || die "That isn't a valid SSH public key." "Copy the whole line from Wisp. It starts with ssh-ed25519."
    warn "That isn't a complete public key. Copy the whole line from Wisp and try again."
    key=""
  done
}

valid_public_key() {
  [[ $1 =~ ^(ssh-ed25519|ssh-rsa|ecdsa-sha2-nistp(256|384|521))\ AAAA[A-Za-z0-9+/]+=*(\ .*)?$ ]] || return 1
  local file status=0
  file=$(mktemp)
  printf '%s\n' "$1" >"$file"
  ssh-keygen -lf "$file" >/dev/null 2>&1 || status=1
  rm -f "$file"
  return $status
}

locate_source() {
  step "Getting Wisp"
  local here=""
  if [ -n "$source_dir" ]; then
    here=$(cd "$source_dir" && pwd)
  elif [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
  fi
  if [ -n "$here" ] && [ -f "$here/deploy/wisp-sftp.py" ] && [ -f "$here/crates/gallery/Cargo.toml" ]; then
    SRC=$here
    TARGET_DIR="$SRC/target"
    local_checkout=1
    ok "Using the Wisp files in $SRC"
    return
  fi
  [ -z "$source_dir" ] || die "$source_dir isn't a Wisp checkout."
  command -v tar >/dev/null 2>&1 || need_package "tar" tar tar tar tar
  local url="https://github.com/$REPO/archive/$REF.tar.gz"
  info "Downloading $url"
  mkdir -p "$CACHE_DIR"
  rm -rf "$CACHE_DIR/source.new"
  mkdir -p "$CACHE_DIR/source.new"
  fetch "$url" | tar -xz -C "$CACHE_DIR/source.new" --strip-components=1 ||
    die "Couldn't download Wisp from GitHub." "Check this computer's internet connection and try again."
  rm -rf "$CACHE_DIR/source"
  mv "$CACHE_DIR/source.new" "$CACHE_DIR/source"
  SRC="$CACHE_DIR/source"
  TARGET_DIR="$CACHE_DIR/target"
  ok "Downloaded Wisp ($REF)"
}

rust_new_enough() {
  local version minor
  version=$(rustc --version 2>/dev/null | awk '{print $2}') || return 1
  [[ $version =~ ^1\.([0-9]+)\. ]] || return 1
  minor=${BASH_REMATCH[1]}
  ((minor >= MIN_RUST_MINOR))
}

ensure_rust() {
  PATH="$HOME/.cargo/bin:$PATH"
  if command -v rustup >/dev/null 2>&1; then
    export RUSTUP_TOOLCHAIN=stable
    if ! rust_new_enough; then
      info "Updating Rust's stable toolchain"
      rustup toolchain install stable --profile minimal >/dev/null || true
    fi
  fi
  if command -v cargo >/dev/null 2>&1 && rust_new_enough; then
    ok "Rust $(rustc --version | awk '{print $2}')"
    return
  fi
  warn "Building the gallery needs Rust 1.$MIN_RUST_MINOR or newer."
  info "rustup installs Rust for your user only, in ~/.cargo and ~/.rustup."
  if ! confirm "Download and install Rust with rustup from rust-lang.org?" y; then
    die "Wisp needs Rust to build the gallery." \
      "Install it from https://rustup.rs and run this installer again," \
      "or pass --gallery-bin with a prebuilt wisp-gallery binary."
  fi
  fetch https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path ||
    die "Rust couldn't be installed." "Try the instructions at https://rustup.rs."
  export RUSTUP_TOOLCHAIN=stable
  rust_new_enough || die "Rust was installed but isn't working." "Open a new terminal and run this installer again."
  ok "Rust $(rustc --version | awk '{print $2}')"
}

# Fetch the latest release's gallery for this processor into the cache. Fails when there's none to use.
download_gallery() {
  local arch name url dir expected actual
  arch=$(uname -m)
  case "$arch" in
    x86_64 | aarch64) ;;
    *)
      info "There's no prebuilt gallery for $arch processors."
      return 1
      ;;
  esac
  name="wisp-gallery-linux-$arch.tar.gz"
  url="https://github.com/$REPO/releases/latest/download/$name"
  dir="$CACHE_DIR/release"
  rm -rf "$dir" && mkdir -p "$dir" || return 1
  info "Downloading $url"
  if ! fetch "$url" >"$dir/$name" 2>/dev/null || ! fetch "$url.sha256" >"$dir/$name.sha256" 2>/dev/null; then
    warn "Couldn't download a prebuilt gallery."
    return 1
  fi
  expected=$(awk 'NR == 1 {print $1}' "$dir/$name.sha256")
  actual=$(sha256sum "$dir/$name" | awk '{print $1}')
  if [ -z "$expected" ] || [ "$actual" != "$expected" ]; then
    warn "The downloaded gallery doesn't match its checksum, so it won't be used."
    return 1
  fi
  if ! tar -xzf "$dir/$name" -C "$dir" wisp-gallery || [ ! -f "$dir/wisp-gallery" ]; then
    warn "Couldn't unpack the prebuilt gallery."
    return 1
  fi
  chmod 700 "$dir/wisp-gallery"
  GALLERY_BIN="$dir/wisp-gallery"
  ok "Downloaded the gallery"
}

build_gallery() {
  if [ -n "$gallery_bin" ]; then
    [ -x "$gallery_bin" ] || die "$gallery_bin isn't an executable file."
    GALLERY_BIN=$gallery_bin
    ok "Using the gallery at $GALLERY_BIN"
    return
  fi
  # Releases are built from master, so a checkout or another ref is built from its own source.
  if ((!local_checkout)) && [ "$REF" = master ]; then
    step "Downloading the gallery"
    download_gallery && return
    info "Building it on this computer instead."
  fi
  step "Building the gallery"
  ensure_rust
  command -v cc >/dev/null 2>&1 || need_package "a C compiler, which Rust uses to link programs" build-essential gcc gcc gcc
  info "The first build takes a few minutes. Later updates are faster."
  (cd "$SRC" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build --locked --release -p wisp-gallery) ||
    die "The gallery didn't build." "The messages above explain why. Fix the problem and run this installer again."
  GALLERY_BIN="$TARGET_DIR/release/wisp-gallery"
  ok "Built the gallery"
}

install_upload_support() {
  step "Installing upload support"
  local lib="$WISP_HOME/lib/sftp-python"
  if PYTHONPATH="$lib" "$PYTHON" -c "import asyncssh, sys; sys.exit(asyncssh.__version__ != '$ASYNCSSH_VERSION')" 2>/dev/null; then
    ok "asyncssh $ASYNCSSH_VERSION is already installed"
    return
  fi
  mkdir -p "$WISP_HOME/lib"
  rm -rf "$lib.new"
  PIP_USER=0 "$PYTHON" -m pip install --quiet --disable-pip-version-check --no-warn-script-location \
    --target "$lib.new" "asyncssh==$ASYNCSSH_VERSION" ||
    die "pip couldn't install asyncssh." "Check this computer's internet connection and try again."
  rm -rf "$lib"
  mv "$lib.new" "$lib"
  ok "Installed asyncssh $ASYNCSSH_VERSION"
}

install_files() {
  step "Installing Wisp"
  install -d -m 700 "$WISP_HOME" "$WISP_HOME/bin" "$WISP_HOME/data" "$WISP_HOME/data/staging" \
    "$WISP_HOME/data/published" "$WISP_HOME/sftp" "$WISP_HOME/lib" "$CONFIG_DIR"
  mkdir -p "$UNIT_DIR"

  install -m 700 "$GALLERY_BIN" "$WISP_HOME/bin/wisp-gallery.new"
  mv -f "$WISP_HOME/bin/wisp-gallery.new" "$WISP_HOME/bin/wisp-gallery"
  install -m 700 "$SRC/deploy/wisp-sftp.py" "$WISP_HOME/bin/wisp-sftp.py"

  local authorized="$WISP_HOME/sftp/authorized.pub"
  (umask 077 && printf '%s\n' "$PUBLISHER_KEY" >"$authorized.new")
  mv -f "$authorized.new" "$authorized"
  chmod 600 "$authorized"
  if [ ! -s "$WISP_HOME/sftp/host-key" ]; then
    ssh-keygen -q -t ed25519 -N '' -C wisp-host -f "$WISP_HOME/sftp/host-key"
    ok "Created this computer's upload identity"
  fi

  (
    umask 077
    printf 'WISP_BIND=%s:%s\nWISP_PUBLIC_URL=%s\n' "$IP" "$GALLERY_PORT" "$PUBLIC_URL" >"$CONFIG_DIR/gallery.env"
    printf 'WISP_SFTP_BIND=%s:%s\n' "$IP" "$SFTP_PORT" >"$CONFIG_DIR/sftp.env"
  )
  install -m 644 "$SRC/deploy/wisp-gallery.service" "$UNIT_DIR/wisp-gallery.service"
  sed "s#/usr/bin/python3#$PYTHON#" "$SRC/deploy/wisp-sftp.service" >"$UNIT_DIR/wisp-sftp.service"
  chmod 644 "$UNIT_DIR/wisp-sftp.service"
  ok "Installed to $WISP_HOME"
}

start_services() {
  step "Starting Wisp"
  systemctl --user daemon-reload
  systemctl --user enable --quiet wisp-gallery.service wisp-sftp.service ||
    die "Couldn't turn on the Wisp services." "Check the message above, then run this installer again."
  systemctl --user restart wisp-gallery.service wisp-sftp.service ||
    die "Couldn't start the Wisp services." "Check the message above, then run this installer again."

  local tries
  for tries in $(seq 1 30); do
    gallery_healthy && break
    sleep 0.5
  done
  gallery_healthy || service_failed wisp-gallery "The gallery didn't start."
  ok "Gallery is running at http://$IP:$GALLERY_PORT"
  for tries in $(seq 1 30); do
    upload_healthy && break
    sleep 0.5
  done
  upload_healthy || service_failed wisp-sftp "The upload endpoint didn't start."
  ok "Uploads are accepted on port $SFTP_PORT"
}

gallery_healthy() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsS -o /dev/null --max-time 2 "http://$IP:$GALLERY_PORT/healthz" 2>/dev/null
  else
    wget -q -O /dev/null --timeout=2 "http://$IP:$GALLERY_PORT/healthz" 2>/dev/null
  fi
}

upload_healthy() {
  local banner
  banner=$(timeout 2 bash -c 'exec 3<>"/dev/tcp/$0/$1" && head -c 4 <&3' "$IP" "$SFTP_PORT" 2>/dev/null || true)
  [ "$banner" = "SSH-" ]
}

service_failed() {
  printf '\n' >&2
  journalctl --user -u "$1.service" -n 15 --no-pager >&2 2>/dev/null || systemctl --user status "$1.service" --no-pager >&2 || true
  die "$2" "The log above shows why. See it again with: journalctl --user -u $1 -n 50"
}

keep_running() {
  local user linger
  user=$(id -un)
  linger=$(loginctl show-user "$user" -p Linger --value 2>/dev/null || true)
  [ "$linger" = yes ] && return
  info "Right now Wisp stops when you log out of this computer."
  if confirm "Keep Wisp running after you log out?" y; then
    if loginctl enable-linger "$user" 2>/dev/null || with_tty sudo loginctl enable-linger "$user"; then
      ok "Wisp keeps running after you log out"
    else
      warn "Couldn't change that. Run 'sudo loginctl enable-linger $user' later."
    fi
  fi
}

open_firewall() {
  local run=() description=""
  [[ $IP != 127.* ]] || return 0
  if command -v ufw >/dev/null 2>&1 && grep -qs '^ENABLED=yes' /etc/ufw/ufw.conf; then
    description="ufw"
    run=("sudo ufw allow from $NETWORK to any port $GALLERY_PORT proto tcp comment Wisp-gallery"
      "sudo ufw allow from $NETWORK to any port $SFTP_PORT proto tcp comment Wisp-uploads")
  elif command -v firewall-cmd >/dev/null 2>&1 && systemctl is-active --quiet firewalld 2>/dev/null; then
    description="firewalld"
    run=("sudo firewall-cmd --permanent --add-port=$GALLERY_PORT/tcp --add-port=$SFTP_PORT/tcp"
      "sudo firewall-cmd --reload")
  else
    return 0
  fi
  info "Your firewall ($description) may block other devices from reaching Wisp."
  if confirm "Allow devices on $NETWORK to reach Wisp? It may ask for your password." y; then
    local command
    for command in "${run[@]}"; do
      info "Running: $command"
      # shellcheck disable=SC2086
      with_tty $command >/dev/null || {
        warn "That didn't work. Run these commands yourself:"
        printf '      %s\n' "${run[@]}" >&2
        return
      }
    done
    ok "Firewall allows Wisp on your network"
  else
    info "To allow it later, run:"
    printf '      %s\n' "${run[@]}"
  fi
}

setup_code() {
  "$PYTHON" - "$1" "$2" "$3" "$4" "$ACCOUNT" <<'PY'
import base64, json, sys
host, port, fingerprint, gallery, user = sys.argv[1:6]
data = {"v": 1, "host": host, "port": int(port), "user": user, "fingerprint": fingerprint, "gallery": gallery}
encoded = base64.urlsafe_b64encode(json.dumps(data, separators=(",", ":")).encode()).decode().rstrip("=")
print("wisp-setup:" + encoded)
PY
}

print_code() {
  local code fingerprint
  fingerprint=$(host_fingerprint)
  code=$(setup_code "$IP" "$SFTP_PORT" "$fingerprint" "$PUBLIC_URL")
  printf '\n%sWisp is ready.%s Open %s%s%s on any device on your network.\n' "$green$bold" "$reset" "$bold" "$PUBLIC_URL" "$reset"
  printf '\nLast step: in the Wisp app, open Settings, then Gallery connection, and paste this setup code:\n\n'
  printf '  %s%s%s\n\n' "$bold" "$code" "$reset"
  printf 'Server fingerprint: %s\n\n' "$fingerprint"
  printf '%sLost it? Run this installer again with --code to print it.%s\n' "$dim" "$reset"
  printf '%sKeep this computer awake and connected so viewers can watch your clips.%s\n' "$dim" "$reset"
}

show_existing_code() {
  [ -s "$WISP_HOME/sftp/host-key.pub" ] && [ -f "$CONFIG_DIR/sftp.env" ] ||
    die "Wisp isn't installed on this computer yet." "Run this installer without --code first."
  find_python || die "Python 3.10 or newer is needed to print the setup code."
  local sftp_bind
  sftp_bind=$(env_value "$CONFIG_DIR/sftp.env" WISP_SFTP_BIND)
  IP=${sftp_bind%:*}
  SFTP_PORT=${sftp_bind##*:}
  PUBLIC_URL=$(env_value "$CONFIG_DIR/gallery.env" WISP_PUBLIC_URL)
  print_code
}

uninstall() {
  step "Removing Wisp"
  systemctl --user disable --now wisp-gallery.service wisp-sftp.service >/dev/null 2>&1 || true
  rm -f "$UNIT_DIR/wisp-gallery.service" "$UNIT_DIR/wisp-sftp.service"
  systemctl --user daemon-reload 2>/dev/null || true
  rm -rf "$WISP_HOME/bin" "$WISP_HOME/lib"
  rm -f "$CONFIG_DIR/gallery.env" "$CONFIG_DIR/sftp.env"
  rmdir "$CONFIG_DIR" 2>/dev/null || true
  ok "Stopped and removed the Wisp services"
  info "Your published captures and keys are still in $WISP_HOME."
  info "Delete that folder to remove them permanently. That can't be undone."
}

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --key | --key-file | --ip | --gallery-port | --sftp-port | --public-url | --gallery-bin | --source)
        [ $# -ge 2 ] || die "$1 needs a value." ;;
    esac
    case "$1" in
      --key) key_arg=${2-}; shift ;;
      --key=*) key_arg=${1#*=} ;;
      --key-file) key_file=${2-}; shift ;;
      --key-file=*) key_file=${1#*=} ;;
      --ip) ip_arg=${2-}; shift ;;
      --ip=*) ip_arg=${1#*=} ;;
      --gallery-port) gallery_port=${2-}; shift ;;
      --gallery-port=*) gallery_port=${1#*=} ;;
      --sftp-port) sftp_port=${2-}; shift ;;
      --sftp-port=*) sftp_port=${1#*=} ;;
      --public-url) public_url_arg=${2-}; shift ;;
      --public-url=*) public_url_arg=${1#*=} ;;
      --gallery-bin) gallery_bin=${2-}; shift ;;
      --gallery-bin=*) gallery_bin=${1#*=} ;;
      --source) source_dir=${2-}; shift ;;
      --source=*) source_dir=${1#*=} ;;
      -y | --yes) assume_yes=1 ;;
      --code) mode=code ;;
      --uninstall) mode=uninstall ;;
      -h | --help) usage; exit 0 ;;
      *) usage >&2; die "Unknown option: $1" ;;
    esac
    shift
  done
  if [ -n "$public_url_arg" ] && ! [[ $public_url_arg =~ ^https?://[^/[:space:]]+/?$ ]]; then
    die "--public-url needs an address like https://clips.example.com."
  fi
}

main() {
  parse_args "$@"
  case "$mode" in
    code) show_existing_code; return ;;
    uninstall) uninstall; return ;;
  esac
  printf '%sWisp host installer%s\n' "$bold" "$reset"
  info "This sets up the gallery and uploads for your user. Nothing runs as root."
  check_system
  read_publisher_key
  choose_address
  locate_source
  build_gallery
  install_upload_support
  install_files
  start_services
  step "Finishing up"
  keep_running
  open_firewall
  print_code
}

main "$@"
