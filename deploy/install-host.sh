#!/usr/bin/env bash
# Install the Wisp gallery and its upload endpoint on a Linux computer: a PC you use,
# another computer that stays on, or a VPS. It can set up HTTPS for your own domain.
#
# Run it in a terminal as your normal user (not root):
#   curl -fsSL https://raw.githubusercontent.com/myutx/Wisp/master/deploy/install-host.sh | bash
# Or from a checkout of the Wisp repository:
#   bash deploy/install-host.sh
#
# Run it again at any time to update Wisp or change how it's shared. Use --help for options.

set -euo pipefail

REPO="${WISP_REPO:-myutx/Wisp}"
REF="${WISP_REF:-master}"
ASYNCSSH_VERSION="2.24.2"
MIN_RUST_MINOR=88
WISP_HOME="$HOME/.local/share/wisp"
CONFIG_DIR="$HOME/.config/wisp"
UNIT_DIR="$HOME/.config/systemd/user"
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/wisp"
CADDYFILE="${WISP_CADDYFILE:-/etc/caddy/Caddyfile}"
ACCOUNT="wisp-publisher"

mode=install
assume_yes=0
key_arg=""
key_file=""
ip_arg=""
gallery_port=""
sftp_port=""
public_url_arg=""
access_arg=""
domain_arg=""
upload_host_arg=""
gallery_bin=""
source_dir=""
local_checkout=0
code_changed=0
ACCESS=network
DOMAIN=""
PREVIOUS_ACCESS=""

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
  --access network|domain|server
                               How friends open your gallery: only on your network, with
                               your domain from a computer at home, or from a VPS or server
  --domain NAME                Your domain, such as clips.example.com. Sets up HTTPS with Caddy
  --upload-host HOST           Address the Wisp app sends uploads to (default: this computer)
  --ip ADDRESS                 This computer's address on your network (detected by default)
  --gallery-port PORT          Gallery web port (default 8080)
  --sftp-port PORT             Upload port (default 2222)
  --public-url URL             Address viewers use, if your own web server handles HTTPS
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

as_root() {
  if [ "$(id -u)" -eq 0 ]; then "$@"; else with_tty sudo "$@"; fi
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

valid_domain() {
  ((${#1} <= 253)) && [[ $1 =~ ^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]$ ]]
}

clean_domain() {
  local name=${1,,}
  name=${name#http://}
  name=${name#https://}
  printf '%s' "${name%/}"
}

is_public_ip() {
  [ -n "$1" ] && "$PYTHON" -c 'import ipaddress, sys; sys.exit(not ipaddress.ip_address(sys.argv[1]).is_global)' "$1" 2>/dev/null
}

detect_ip() {
  local found
  found=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") { print $(i + 1); exit }}' || true)
  [ -n "$found" ] || found=$(hostname -I 2>/dev/null | awk '{print $1}' || true)
  printf '%s' "$found"
}

# Whether a web address answers successfully.
answers() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsS -o /dev/null --max-time "$2" "$1" 2>/dev/null
  else
    wget -q -O /dev/null --timeout="$2" "$1" 2>/dev/null
  fi
}

# ---------------------------------------------------------------------------

check_system() {
  step "Checking this computer"
  [ "$(uname -s)" = Linux ] || die "This installer runs on Linux." "To host on Windows, or with Docker on any system, follow docs/HOSTING.md in the Wisp repository."
  if [ "$(id -u)" -eq 0 ]; then
    die "Run this installer as a normal user, not as root or with sudo." \
      "It asks for the password only when it needs to install a package or change system settings." \
      "On a new Debian or Ubuntu server, create a user and log in as them:" \
      "  adduser wisp && usermod -aG sudo wisp" \
      "  ssh wisp@your-server"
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

# Sets ACCESS to network, domain (a computer at home with your domain) or server (a VPS), and DOMAIN.
choose_access() {
  step "Choosing how friends open your gallery"
  local previous_url default=1 choice
  PREVIOUS_ACCESS=$(env_value "$CONFIG_DIR/host.env" WISP_ACCESS)
  previous_url=$(env_value "$CONFIG_DIR/gallery.env" WISP_PUBLIC_URL)
  DETECTED_IP=$(detect_ip)
  case "$PREVIOUS_ACCESS" in
    domain) default=2 ;;
    server) default=3 ;;
    "") if is_public_ip "$DETECTED_IP"; then default=3; fi ;;
  esac

  if [ -n "$access_arg" ]; then
    ACCESS=$access_arg
  elif [ -n "$domain_arg" ]; then
    if [ "$default" = 3 ]; then ACCESS=server; else ACCESS=domain; fi
  elif [ -n "$public_url_arg" ] || { [ -z "$PREVIOUS_ACCESS" ] && [[ $previous_url == https://* ]]; }; then
    ACCESS=network
    ok "Your own web server handles HTTPS, so the installer leaves it alone"
    info "To let the installer set up HTTPS instead, run it again with --access domain or --access server."
    return
  elif ((assume_yes)) || ! have_tty; then
    case "$PREVIOUS_ACCESS" in domain | server) ACCESS=$PREVIOUS_ACCESS ;; *) ACCESS=network ;; esac
  else
    info "1) Only devices on your home or office network"
    info "2) Anyone, with your own domain: this computer is at home or in an office"
    info "3) Anyone, with your own domain: this is a VPS or another server on the internet"
    while :; do
      choice=$(ask "Choose 1, 2 or 3" "$default")
      case "$choice" in
        1) ACCESS=network ;;
        2) ACCESS=domain ;;
        3) ACCESS=server ;;
        *) warn "Answer 1, 2 or 3."; continue ;;
      esac
      break
    done
  fi
  if [ "$ACCESS" = domain ] && is_public_ip "$DETECTED_IP"; then
    info "This computer has a public address, so Wisp sets it up like a server."
    ACCESS=server
  fi
  if [ "$ACCESS" = network ]; then
    ok "Only your network opens the gallery"
  else
    choose_domain
  fi
}

choose_domain() {
  local previous
  previous=$(env_value "$CONFIG_DIR/host.env" WISP_DOMAIN)
  if [ -n "$domain_arg" ]; then
    DOMAIN=$(clean_domain "$domain_arg")
    valid_domain "$DOMAIN" || die "$domain_arg isn't a domain." "Use one such as clips.example.com."
  else
    if [ -z "$previous" ] && { ((assume_yes)) || ! have_tty; }; then
      die "Pass your domain with --domain, such as --domain clips.example.com."
    fi
    info "Use a domain or subdomain you control. A free dynamic DNS name works too."
    while :; do
      DOMAIN=$(clean_domain "$(ask "Domain for your gallery, such as clips.example.com" "$previous")")
      valid_domain "$DOMAIN" && break
      warn "That isn't a domain. Use one such as clips.example.com."
    done
  fi
  if { port_in_use 80 || port_in_use 443; } && ! systemctl is-active --quiet caddy 2>/dev/null; then
    die "Another web server already uses port 80 or 443." \
      "To keep it, point it at the gallery yourself and run the installer with --public-url https://$DOMAIN instead."
  fi
  ok "Friends will open https://$DOMAIN"
}

# The subnet of one of this computer's addresses, such as 192.168.1.0/24.
network_of() {
  local entry
  entry=$(ip -4 -o addr show 2>/dev/null | awk '{print $4}' | grep "^${1//./\\.}/" | head -n 1 || true)
  [ -n "$entry" ] || die "$1 isn't an address of this computer." "Check it with: ip -4 addr"
  "$PYTHON" -c 'import ipaddress, sys; print(ipaddress.ip_interface(sys.argv[1]).network)' "$entry"
}

choose_address() {
  step "Choosing addresses and ports"
  local previous previous_host previous_url override=$upload_host_arg
  previous=$(env_value "$CONFIG_DIR/sftp.env" WISP_SFTP_BIND)
  previous_host=$(env_value "$CONFIG_DIR/host.env" WISP_CODE_HOST)
  [ -n "$previous_host" ] || previous_host=${previous%:*}
  previous_url=$(env_value "$CONFIG_DIR/gallery.env" WISP_PUBLIC_URL)
  if [ -z "$override" ] && [ "$PREVIOUS_ACCESS" = "$ACCESS" ]; then
    override=$(env_value "$CONFIG_DIR/host.env" WISP_UPLOAD_OVERRIDE)
  fi

  if [ "$ACCESS" = server ]; then
    # Caddy faces the internet and proxies to the gallery here. Uploads arrive directly.
    IP=${ip_arg:-$DETECTED_IP}
    [ -z "$ip_arg" ] || network_of "$ip_arg" >/dev/null
    GALLERY_ADDR=127.0.0.1
    SFTP_ADDR=${ip_arg:-0.0.0.0}
    UPLOAD_HOST=${override:-$DOMAIN}
  else
    if [ -n "$ip_arg" ]; then
      IP=$ip_arg
    else
      info "Devices on your network reach Wisp at this address. It's usually 192.168.x.x or 10.x.x.x."
      IP=$(ask "Address" "$DETECTED_IP")
    fi
    [ -n "$IP" ] || die "Couldn't find this computer's network address." "Pass it with --ip, for example --ip 192.168.1.50."
    NETWORK=$(network_of "$IP")
    if ! "$PYTHON" -c 'import ipaddress, sys; sys.exit(not ipaddress.ip_address(sys.argv[1]).is_private)' "$IP"; then
      warn "$IP is a public address. Anyone on the internet who finds it can see your public captures."
      confirm "Use it anyway?" n || die "Choose a private address with --ip, or run the installer with --access server."
    fi
    GALLERY_ADDR=$IP
    SFTP_ADDR=$IP
    UPLOAD_HOST=${override:-$IP}
    ok "Using $IP on network $NETWORK"
    info "${dim}Tip: reserve this address for this computer in your router so it doesn't change.${reset}"
  fi
  UPLOAD_OVERRIDE=$override

  GALLERY_PORT=$(pick_port "gallery" "$gallery_port" "$(env_value "$CONFIG_DIR/gallery.env" WISP_BIND)" 8080 wisp-gallery.service)
  SFTP_PORT=$(pick_port "upload" "$sftp_port" "$previous" 2222 wisp-sftp.service)
  [ "$GALLERY_PORT" != "$SFTP_PORT" ] || die "The gallery and upload ports must be different."
  ok "Gallery port $GALLERY_PORT, upload port $SFTP_PORT"

  if [ -n "$DOMAIN" ]; then
    PUBLIC_URL="https://$DOMAIN"
  elif [ -n "$public_url_arg" ]; then
    PUBLIC_URL=${public_url_arg%/}
  elif [[ $previous_url == https://* && $PREVIOUS_ACCESS != domain && $PREVIOUS_ACCESS != server ]]; then
    PUBLIC_URL=$previous_url
    info "Keeping your public gallery address $PUBLIC_URL"
  else
    PUBLIC_URL="http://$IP:$GALLERY_PORT"
  fi
  if [ -n "$previous" ] &&
    { [ "$previous_host" != "$UPLOAD_HOST" ] || [ "${previous##*:}" != "$SFTP_PORT" ] || [ "$previous_url" != "$PUBLIC_URL" ]; }; then
    code_changed=1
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
      info "In the Wisp app, open Settings, then Gallery connection."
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
    printf 'WISP_BIND=%s:%s\nWISP_PUBLIC_URL=%s\n' "$GALLERY_ADDR" "$GALLERY_PORT" "$PUBLIC_URL" >"$CONFIG_DIR/gallery.env"
    printf 'WISP_SFTP_BIND=%s:%s\n' "$SFTP_ADDR" "$SFTP_PORT" >"$CONFIG_DIR/sftp.env"
    printf 'WISP_ACCESS=%s\nWISP_DOMAIN=%s\nWISP_CODE_HOST=%s\nWISP_UPLOAD_OVERRIDE=%s\n' \
      "$ACCESS" "$DOMAIN" "$UPLOAD_HOST" "$UPLOAD_OVERRIDE" >"$CONFIG_DIR/host.env"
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
  ok "Gallery is running at http://$GALLERY_ADDR:$GALLERY_PORT"
  for tries in $(seq 1 30); do
    upload_healthy && break
    sleep 0.5
  done
  upload_healthy || service_failed wisp-sftp "The upload endpoint didn't start."
  ok "Uploads are accepted on port $SFTP_PORT"
}

gallery_healthy() { answers "http://$GALLERY_ADDR:$GALLERY_PORT/healthz" 2; }

upload_healthy() {
  local banner address=$SFTP_ADDR
  [ "$address" != 0.0.0.0 ] || address=127.0.0.1
  banner=$(timeout 2 bash -c 'exec 3<>"/dev/tcp/$0/$1" && head -c 4 <&3' "$address" "$SFTP_PORT" 2>/dev/null || true)
  [ "$banner" = "SSH-" ]
}

# Writes Wisp's site into the Caddyfile, or removes it when SITE is empty, and keeps everything else.
# Puts the previous file back and fails if Caddy rejects the result.
update_caddyfile() {
  local site=$1 upstream=${2-} work backup="$CADDYFILE.wisp-backup" existed=0 output
  work=$(mktemp)
  if [ -f "$CADDYFILE" ]; then
    existed=1
    sed '/^# >>> wisp/,/^# <<< wisp/d' "$CADDYFILE" >"$work"
  fi
  [ -z "$(tail -c 1 "$work")" ] || printf '\n' >>"$work"
  if [ -n "$site" ]; then
    printf '# >>> wisp: the Wisp installer replaces this block\n%s {\n\treverse_proxy %s\n}\n# <<< wisp\n' "$site" "$upstream" >>"$work"
  fi
  if ((existed)) && [ "$(cat "$work")" = "$(cat "$CADDYFILE")" ]; then
    rm -f "$work"
    return 0
  fi
  if ((existed)); then as_root cp -p "$CADDYFILE" "$backup" || return 1; fi
  as_root install -D -m 644 "$work" "$CADDYFILE" || return 1
  rm -f "$work"
  if ! output=$(as_root caddy validate --config "$CADDYFILE" --adapter caddyfile 2>&1); then
    printf '%s\n' "$output" | tail -n 5 >&2
    if ((existed)); then as_root cp -p "$backup" "$CADDYFILE"; else as_root rm -f "$CADDYFILE"; fi
    return 1
  fi
}

setup_https() {
  step "Setting up HTTPS for $DOMAIN"
  command -v caddy >/dev/null 2>&1 ||
    need_package "Caddy, the web server that gets a certificate and serves your gallery over HTTPS" caddy caddy caddy caddy
  update_caddyfile "$DOMAIN" "$GALLERY_ADDR:$GALLERY_PORT" ||
    die "Caddy didn't accept Wisp's site, so $CADDYFILE was left as it was." \
      "If it already has a site for $DOMAIN, remove that site and run the installer again." \
      "Or add this yourself and use --public-url https://$DOMAIN instead:" \
      "$DOMAIN {" "    reverse_proxy $GALLERY_ADDR:$GALLERY_PORT" "}"
  { as_root systemctl enable --quiet caddy && as_root systemctl restart caddy; } ||
    die "Caddy didn't start." "See why with: journalctl -u caddy -n 50"
  ok "Caddy serves https://$DOMAIN"
}

remove_https() {
  [ -f "$CADDYFILE" ] && grep -q '^# >>> wisp' "$CADDYFILE" || return 0
  if update_caddyfile ""; then
    as_root systemctl reload caddy 2>/dev/null || true
    ok "Removed Wisp's site from Caddy, which stays installed"
  else
    warn "Couldn't update $CADDYFILE. Remove the lines from '# >>> wisp' to '# <<< wisp' yourself."
  fi
}

configure_web() {
  if [ -n "$DOMAIN" ]; then
    setup_https
  elif [[ $PREVIOUS_ACCESS == domain || $PREVIOUS_ACCESS == server ]]; then
    step "Removing the HTTPS site"
    remove_https
  fi
}

check_https() {
  step "Checking https://$DOMAIN"
  info "Getting the certificate can take a minute."
  local tries address="your public IP address"
  for tries in $(seq 1 10); do
    if answers "https://$DOMAIN/healthz" 5; then
      ok "https://$DOMAIN works"
      return
    fi
    sleep 3
  done
  warn "https://$DOMAIN doesn't answer from this computer yet. Check these:"
  if [ "$ACCESS" = server ]; then
    ! is_public_ip "$IP" || address=$IP
    info "- A DNS A record points $DOMAIN to $address."
    info "- Your provider's firewall allows TCP ports 80 and 443."
  else
    info "- A DNS A record points $DOMAIN to your public IP address, which your router shows."
    info "- Your router forwards TCP ports 80 and 443 to $IP."
    info "- Some routers can't open their own public address from inside. Try from a phone on mobile data."
  fi
  info "Caddy keeps trying. Its log: journalctl -u caddy -n 50"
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
  local run=() description="" question ports=""
  [ -n "$DOMAIN" ] || [[ $IP != 127.* ]] || return 0
  if command -v ufw >/dev/null 2>&1 && grep -qs '^ENABLED=yes' /etc/ufw/ufw.conf; then
    description="ufw"
    if [ "$ACCESS" = server ]; then
      run=("sudo ufw allow $SFTP_PORT/tcp comment Wisp-uploads")
    else
      run=("sudo ufw allow from $NETWORK to any port $GALLERY_PORT proto tcp comment Wisp-gallery"
        "sudo ufw allow from $NETWORK to any port $SFTP_PORT proto tcp comment Wisp-uploads")
    fi
    [ -z "$DOMAIN" ] || run+=("sudo ufw allow 80/tcp comment Wisp-https" "sudo ufw allow 443/tcp comment Wisp-https")
  elif command -v firewall-cmd >/dev/null 2>&1 && systemctl is-active --quiet firewalld 2>/dev/null; then
    description="firewalld"
    [ "$ACCESS" = server ] || ports="--add-port=$GALLERY_PORT/tcp "
    ports+="--add-port=$SFTP_PORT/tcp"
    [ -z "$DOMAIN" ] || ports+=" --add-service=http --add-service=https"
    run=("sudo firewall-cmd --permanent $ports" "sudo firewall-cmd --reload")
  else
    return 0
  fi
  case "$ACCESS" in
    server) question="Open ports 80, 443 and $SFTP_PORT for friends and uploads?" ;;
    domain) question="Allow your network, and web visitors on ports 80 and 443, to reach Wisp?" ;;
    *) question="Allow devices on $NETWORK to reach Wisp?" ;;
  esac
  info "Your firewall ($description) may block other devices from reaching Wisp."
  if confirm "$question It may ask for your password." y; then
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
    ok "Firewall allows Wisp"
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
  code=$(setup_code "$UPLOAD_HOST" "$SFTP_PORT" "$fingerprint" "$PUBLIC_URL")
  printf '\n%sWisp is ready.%s ' "$green$bold" "$reset"
  if [ -n "$DOMAIN" ]; then
    printf 'Friends can open %s%s%s from anywhere.\n' "$bold" "$PUBLIC_URL" "$reset"
  elif [[ $PUBLIC_URL == https://* ]]; then
    printf 'Your gallery address is %s%s%s.\n' "$bold" "$PUBLIC_URL" "$reset"
  else
    printf 'Open %s%s%s on any device on your network.\n' "$bold" "$PUBLIC_URL" "$reset"
  fi
  if [ "$ACCESS" = server ]; then
    printf "Uploads use TCP port %s. Allow it in your provider's firewall too.\n" "$SFTP_PORT"
  elif [ "$ACCESS" = domain ] && [ "$UPLOAD_HOST" = "$IP" ]; then
    printf 'Uploads go to %s, so publish while your computer is on this network.\n' "$UPLOAD_HOST"
  elif [ "$ACCESS" = domain ]; then
    printf 'Uploads go to %s. Make sure TCP port %s reaches this computer from there.\n' "$UPLOAD_HOST" "$SFTP_PORT"
  fi
  printf '\nLast step: in the Wisp app, open Settings, then Gallery connection, and paste this setup code:\n\n'
  printf '  %s%s%s\n\n' "$bold" "$code" "$reset"
  printf 'Server fingerprint: %s\n\n' "$fingerprint"
  ((!code_changed)) || warn "The setup code changed since the last install. Paste the new one into Wisp."
  printf '%sLost it? Run this installer again with --code to print it.%s\n' "$dim" "$reset"
  printf '%sKeep this computer awake and connected so friends can watch your clips.%s\n' "$dim" "$reset"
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
  ACCESS=$(env_value "$CONFIG_DIR/host.env" WISP_ACCESS)
  DOMAIN=$(env_value "$CONFIG_DIR/host.env" WISP_DOMAIN)
  UPLOAD_HOST=$(env_value "$CONFIG_DIR/host.env" WISP_CODE_HOST)
  [ -n "$UPLOAD_HOST" ] || UPLOAD_HOST=$IP
  [ "$IP" != 0.0.0.0 ] || IP=$UPLOAD_HOST
  print_code
}

uninstall() {
  step "Removing Wisp"
  systemctl --user disable --now wisp-gallery.service wisp-sftp.service >/dev/null 2>&1 || true
  rm -f "$UNIT_DIR/wisp-gallery.service" "$UNIT_DIR/wisp-sftp.service"
  systemctl --user daemon-reload 2>/dev/null || true
  remove_https
  rm -rf "$WISP_HOME/bin" "$WISP_HOME/lib"
  rm -f "$CONFIG_DIR/gallery.env" "$CONFIG_DIR/sftp.env" "$CONFIG_DIR/host.env"
  rmdir "$CONFIG_DIR" 2>/dev/null || true
  ok "Stopped and removed the Wisp services"
  info "Your published captures and keys are still in $WISP_HOME."
  info "Delete that folder to remove them permanently. That can't be undone."
}

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --key | --key-file | --access | --domain | --upload-host | --ip | --gallery-port | --sftp-port | --public-url | --gallery-bin | --source)
        [ $# -ge 2 ] || die "$1 needs a value." ;;
    esac
    case "$1" in
      --key) key_arg=${2-}; shift ;;
      --key=*) key_arg=${1#*=} ;;
      --key-file) key_file=${2-}; shift ;;
      --key-file=*) key_file=${1#*=} ;;
      --access) access_arg=${2-}; shift ;;
      --access=*) access_arg=${1#*=} ;;
      --domain) domain_arg=${2-}; shift ;;
      --domain=*) domain_arg=${1#*=} ;;
      --upload-host) upload_host_arg=${2-}; shift ;;
      --upload-host=*) upload_host_arg=${1#*=} ;;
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
  case "$access_arg" in "" | network | domain | server) ;; *) die "--access is network, domain or server." ;; esac
  if [ -n "$public_url_arg" ] && { [ -n "$domain_arg" ] || [[ $access_arg == domain || $access_arg == server ]]; }; then
    die "Use --domain so the installer sets up HTTPS, or --public-url with your own web server, not both."
  fi
  if [ "$access_arg" = network ] && [ -n "$domain_arg" ]; then
    die "--domain shares on the internet. Use it with --access domain or --access server."
  fi
  if [ -n "$upload_host_arg" ] && ! [[ $upload_host_arg =~ ^[A-Za-z0-9.:-]{1,253}$ ]]; then
    die "--upload-host needs an IP address or host name."
  fi
}

main() {
  parse_args "$@"
  case "$mode" in
    code) show_existing_code; return ;;
    uninstall) uninstall; return ;;
  esac
  printf '%sWisp host installer%s\n' "$bold" "$reset"
  info "This sets up the gallery and uploads as services for your user."
  check_system
  read_publisher_key
  choose_access
  choose_address
  locate_source
  build_gallery
  install_upload_support
  install_files
  start_services
  configure_web
  step "Finishing up"
  keep_running
  open_firewall
  [ -z "$DOMAIN" ] || check_https
  print_code
}

main "$@"
