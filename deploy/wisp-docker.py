#!/usr/bin/env python3
"""Sets up and runs Wisp's gallery and upload endpoint in containers.

Settings live in /config, captures in /data and the upload identity in /keys.
"""

import argparse
import base64
import ipaddress
import json
import os
import re
import sys
from pathlib import Path

import asyncssh

DATA = Path(os.environ.get("WISP_DATA", "/data"))
CONFIG = Path(os.environ.get("WISP_CONFIG", "/config"))
KEYS = Path(os.environ.get("WISP_KEYS", "/keys"))
SETTINGS = CONFIG / "wisp.json"
PUBLISHER_KEY = CONFIG / "publisher.pub"
CADDYFILE = CONFIG / "Caddyfile"
HOST_KEY = KEYS / "host-key"
ACCOUNT = "wisp-publisher"
GALLERY_BIN = os.environ.get("WISP_GALLERY_BIN", "/usr/local/bin/wisp-gallery")
UPLOADER = Path(__file__).resolve().with_name("wisp-sftp.py")
# The Wisp app accepts a plain HTTP gallery only at these addresses.
LOCAL_NETWORKS = [ipaddress.ip_network(block) for block in
                  ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8")]
DOMAIN = re.compile(r"(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]")
HOSTNAME = re.compile(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?")


class Invalid(ValueError):
    """An answer that Wisp can't use, with the reason to show."""


def publisher_key(text):
    text = text.strip()
    if text.startswith("-----BEGIN"):
        raise Invalid("That's a private key. Keep it secret and paste the public key, which starts with ssh-ed25519.")
    try:
        if not text.startswith(("ssh-", "ecdsa-")):
            raise ValueError
        asyncssh.import_public_key(text)
    except ValueError:
        raise Invalid("That isn't a complete public key. Copy the whole line from Wisp. It starts with ssh-ed25519.") from None
    return text


def network_address(text):
    try:
        address = ipaddress.ip_address(text.strip())
    except ValueError:
        raise Invalid("Enter an IPv4 address such as 192.168.1.50.") from None
    if not any(address in network for network in LOCAL_NETWORKS):
        raise Invalid("That isn't a home or office network address, such as 192.168.1.50. To share on the internet, use a domain.")
    return str(address)


def domain_name(text):
    name = re.sub(r"^https?://", "", text.strip().lower()).rstrip("/")
    if not DOMAIN.fullmatch(name):
        raise Invalid("Enter a domain such as clips.example.com.")
    return name


def upload_address(text):
    text = text.strip().lower()
    try:
        return str(ipaddress.ip_address(text))
    except ValueError:
        if not HOSTNAME.fullmatch(text):
            raise Invalid("Enter an IP address or host name, such as 192.168.1.50 or clips.example.com.") from None
        return text


def access_choice(text):
    if text not in ("1", "2"):
        raise Invalid("Enter 1 or 2.")
    return text


def port(name, default):
    value = os.environ.get(name) or str(default)
    if not value.isdigit() or not 1 <= int(value) <= 65535:
        raise SystemExit(f"{name} must be a port number.")
    return int(value)


def ask(question, check, default="", hint=None):
    hint = default if hint is None else hint
    while True:
        try:
            answer = input(f"{question}{f' [{hint}]' if hint else ''}: ").strip() or default
            if answer.startswith("-----BEGIN"):
                # Read past a pasted private key so its lines aren't taken as further answers.
                while not input().startswith("-----END"):
                    pass
        except EOFError:
            raise SystemExit("\nSetup asks a few questions, so run it in a terminal: docker compose run --rm setup") from None
        try:
            return check(answer)
        except Invalid as error:
            print(error)


def read_settings():
    try:
        return json.loads(SETTINGS.read_text())
    except FileNotFoundError:
        return {}


def require_settings():
    settings = read_settings()
    if not settings:
        raise SystemExit("Wisp isn't set up yet. Run: docker compose run --rm setup")
    return settings


def write(path, data, mode=0o644):
    temporary = path.with_name(f".{path.name}.new")
    temporary.unlink(missing_ok=True)
    with open(temporary, "xb", opener=lambda name, flags: os.open(name, flags, mode)) as file:
        file.write(data)
    temporary.chmod(mode)
    temporary.replace(path)


def ensure_host_key():
    if HOST_KEY.is_file():
        return
    key = asyncssh.generate_private_key("ssh-ed25519", comment="wisp-host")
    write(HOST_KEY.with_name("host-key.pub"), key.export_public_key())
    write(HOST_KEY, key.export_private_key(), 0o600)


def setup_code(settings, fingerprint):
    data = {"v": 1, "host": settings["host"], "port": settings["port"], "user": ACCOUNT,
            "fingerprint": fingerprint, "gallery": settings["gallery"]}
    return "wisp-setup:" + base64.urlsafe_b64encode(json.dumps(data, separators=(",", ":")).encode()).decode().rstrip("=")


def print_code(settings):
    fingerprint = asyncssh.read_private_key(HOST_KEY).get_fingerprint()
    print("In the Wisp app, open Settings, then Gallery connection, and paste this setup code:\n")
    print(f"    {setup_code(settings, fingerprint)}\n")
    print(f"Server fingerprint: {fingerprint}")
    print("Lost the code? Run: docker compose run --rm setup code")


def setup(args):
    previous = read_settings()
    gallery_port = port("WISP_GALLERY_PORT", 8080)
    upload_port = port("WISP_UPLOAD_PORT", 2222)
    print("Wisp gallery setup\n")

    current = PUBLISHER_KEY.read_text().strip() if PUBLISHER_KEY.is_file() else ""
    if args.key:
        key = publisher_key(args.key)
    elif current and (args.address or args.domain):
        key = current
    else:
        print("In the Wisp app, open Settings, then Gallery connection. Create your publisher key and copy it.")
        key = ask("Publisher key", publisher_key, current, "Enter keeps the current key" if current else "")

    if args.domain:
        domain = domain_name(args.domain)
    elif args.address:
        domain = None
    else:
        print("\nHow will friends open your gallery?")
        print("  1) Only on your home or office network")
        print("  2) From anywhere, with your own domain and HTTPS")
        domain = None
        if ask("Choice", access_choice, "2" if previous.get("domain") else "1") == "2":
            domain = ask("Your domain, for example clips.example.com", domain_name, previous.get("domain") or "")

    if domain:
        if args.upload_host:
            host = upload_address(args.upload_host)
        elif args.domain:
            host = domain
        else:
            print("\nWhere should the Wisp app send uploads?")
            print("On a VPS, keep your domain. At home, enter this computer's network address,")
            print("or 127.0.0.1 if the Wisp app runs on this computer.")
            host = ask("Upload address", upload_address,
                       previous["host"] if previous.get("domain") == domain else domain)
        gallery = f"https://{domain}"
    else:
        if args.address:
            host = network_address(args.address)
        else:
            print("\nOther devices reach this computer at its network address, usually 192.168.x.x or 10.x.x.x.")
            print("Find it with ipconfig on Windows, or ip -4 addr on Linux.")
            print("Enter 127.0.0.1 if only this computer needs to open the gallery.")
            host = ask("This computer's network address", network_address,
                       "" if previous.get("domain") else previous.get("host", ""))
        gallery = f"http://{host}:{gallery_port}"

    for folder in (DATA / "staging", DATA / "published"):
        folder.mkdir(mode=0o700, exist_ok=True)
    ensure_host_key()
    write(PUBLISHER_KEY, (key + "\n").encode())
    if domain:
        write(CADDYFILE, f"{domain} {{\n\treverse_proxy gallery:8080\n}}\n".encode())
    else:
        CADDYFILE.unlink(missing_ok=True)
    settings = {"gallery": gallery, "host": host, "port": upload_port, "domain": domain}
    write(SETTINGS, (json.dumps(settings, indent=2) + "\n").encode())

    compose = "docker compose --profile https" if domain else "docker compose"
    print("\nSaved. Next:\n")
    steps = []
    if domain:
        steps.append(f"Add a DNS record that points {domain} at your public IP address.")
        steps.append("At home, forward TCP ports 80 and 443 on your router to this computer.\n"
                     f"   On a VPS, allow TCP ports 80, 443 and {upload_port} in its firewall.")
        steps.append("On a VPS, keep unencrypted port 8080 private: add this line to a file named .env\n"
                     "   next to compose.yaml:  WISP_GALLERY_ADDRESS=127.0.0.1")
    elif previous.get("domain"):
        steps.append("Stop the HTTPS server:  docker compose --profile https rm --stop --force caddy")
    steps.append(f"Start the gallery:  {compose} up -d{' --force-recreate' if previous else ''}")
    for number, step in enumerate(steps, 1):
        print(f"{number}. {step}")
    print(f"\nFriends then open {gallery}\n")
    print_code(settings)


def run_gallery():
    settings = require_settings()
    environment = dict(os.environ, WISP_PUBLISHED_DIR=str(DATA / "published"), WISP_PUBLIC_URL=settings["gallery"])
    environment.setdefault("WISP_BIND", "0.0.0.0:8080")
    os.execve(GALLERY_BIN, [GALLERY_BIN], environment)


def run_uploads():
    require_settings()
    os.execv(sys.executable, [
        sys.executable, str(UPLOADER),
        "--bind", os.environ.get("WISP_SFTP_BIND", "0.0.0.0:2222"),
        "--data", str(DATA),
        "--host-key", str(HOST_KEY),
        "--publisher-key", str(PUBLISHER_KEY),
    ])


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    # "docker compose run --rm setup --domain …" replaces the command, so options alone mean setup.
    if argv and argv[0].startswith("--") and argv[0] != "--help":
        argv.insert(0, "setup")
    parser = argparse.ArgumentParser(prog="wisp-docker.py", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    setup_parser = commands.add_parser("setup", help="ask how to run Wisp and print the setup code")
    setup_parser.add_argument("--key", help="publisher key copied from the Wisp app")
    access = setup_parser.add_mutually_exclusive_group()
    access.add_argument("--address", help="this computer's network address, for sharing on your network")
    access.add_argument("--domain", help="your domain, for sharing on the internet over HTTPS")
    setup_parser.add_argument("--upload-host", help="with --domain, where the app sends uploads (default: the domain)")
    commands.add_parser("code", help="print the setup code again")
    commands.add_parser("gallery", help="run the gallery website")
    commands.add_parser("uploads", help="accept uploads from the Wisp app")
    args = parser.parse_args(argv)
    try:
        if args.command == "setup":
            setup(args)
        elif args.command == "code":
            print_code(require_settings())
        elif args.command == "gallery":
            run_gallery()
        else:
            run_uploads()
    except Invalid as error:
        raise SystemExit(str(error)) from None
    except KeyboardInterrupt:
        raise SystemExit(130) from None


if __name__ == "__main__":
    main()
