#!/usr/bin/env python3
"""Serve Wisp's staging and published directories over key-only SFTP."""

import argparse
import asyncio
import ipaddress
import os
from pathlib import Path

import asyncssh


class PublisherSession(asyncssh.SSHServer):
    def __init__(self, publisher_key):
        self.publisher_key = publisher_key

    def public_key_auth_supported(self):
        return True

    def validate_public_key(self, username, key):
        return username == "wisp-publisher" and key == self.publisher_key


class PublicationFiles(asyncssh.SFTPServer):
    def map_path(self, path):
        mapped = os.path.normpath(super().map_path(path))
        if os.path.realpath(mapped) != mapped:
            raise asyncssh.SFTPPermissionDenied("Symbolic links are disabled")
        return mapped

    def require_child_paths(self, *paths):
        for path in paths:
            if self.reverse_map_path(self.map_path(path)) in (b"/", b"/staging", b"/published"):
                raise asyncssh.SFTPPermissionDenied("Wisp data directories are fixed")

    def rmdir(self, path):
        self.require_child_paths(path)
        return super().rmdir(path)

    def rename(self, oldpath, newpath):
        self.require_child_paths(oldpath, newpath)
        return super().rename(oldpath, newpath)

    def posix_rename(self, oldpath, newpath):
        self.require_child_paths(oldpath, newpath)
        return super().posix_rename(oldpath, newpath)

    def setstat(self, path, attrs):
        self.require_child_paths(path)
        return super().setstat(path, attrs)

    def lsetstat(self, path, attrs):
        self.require_child_paths(path)
        return super().lsetstat(path, attrs)

    def link(self, oldpath, newpath):
        raise asyncssh.SFTPOpUnsupported("Hard links are disabled")

    def symlink(self, oldpath, newpath):
        raise asyncssh.SFTPOpUnsupported("Symbolic links are disabled")


async def serve(address, port, root, host_key, publisher_key):
    async with await asyncssh.listen(
        address,
        port,
        config=None,
        server_factory=lambda: PublisherSession(publisher_key),
        server_host_keys=[host_key],
        public_key_auth=True,
        password_auth=False,
        kbdint_auth=False,
        agent_forwarding=False,
        allow_scp=False,
        sftp_factory=lambda channel: PublicationFiles(channel, chroot=root),
        sftp_version=3,
    ):
        await asyncio.Future()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bind", required=True, help="IP address and TCP port to listen on")
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--host-key", type=Path, required=True)
    parser.add_argument("--publisher-key", type=Path, required=True)
    args = parser.parse_args()

    address, _, port = args.bind.rpartition(":")
    try:
        address = str(ipaddress.ip_address(address.strip("[]")))
        port = int(port)
        if not 1 <= port <= 65535:
            raise ValueError
    except ValueError:
        parser.error("--bind requires an IP address and a valid port")

    root = args.data.resolve(strict=True)
    staging = root / "staging"
    published = root / "published"
    if any(path.is_symlink() or not path.is_dir() for path in (staging, published)):
        parser.error("--data must contain staging and published directories")
    if staging.stat().st_dev != published.stat().st_dev:
        parser.error("staging and published must use the same filesystem")

    asyncio.run(serve(
        address,
        port,
        os.fsencode(root),
        asyncssh.read_private_key(args.host_key),
        asyncssh.read_public_key(args.publisher_key),
    ))


if __name__ == "__main__":
    main()
