#!/usr/bin/env python3
"""Give WebKitGTK's compositor vertex shader highp precision before the AppImage bundles the library.

WebKit's TextureMapper vertex shader picks highp only when GL_FRAGMENT_PRECISION_HIGH is defined.
NVIDIA's GLES driver leaves that macro undefined in vertex shaders and runs mediump as 16-bit float,
so composited layers whose edges pass x=2048 snap to even pixels and their text is stretched and blurred.
Highp is mandatory in GLSL ES vertex shaders, so the replacement is valid on every driver.
"""

import os
import sys
import tempfile

PREFIX = b"precision TextureSpaceMatrixPrecision float;"
SUFFIX = b"attribute vec4 a_vertex;"
ORIGINAL = PREFIX + SUFFIX
PATCHED = b"precision highp float;".ljust(len(PREFIX)) + SUFFIX


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} path/to/libwebkit2gtk-4.1.so.0", file=sys.stderr)
        return 2
    path = os.path.realpath(sys.argv[1])
    with open(path, "rb") as library:
        data = library.read()
    original, patched = data.count(ORIGINAL), data.count(PATCHED)
    if original == 0 and patched == 1:
        print(f"{path}: already patched")
        return 0
    if original != 1 or patched != 0:
        print(f"{path}: expected one compositor vertex shader, found {original} original and {patched} patched", file=sys.stderr)
        return 1
    # Same-length replacement keeps every offset in the library unchanged.
    data = data.replace(ORIGINAL, PATCHED)
    directory = os.path.dirname(path)
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as replacement:
        replacement.write(data)
    os.chmod(replacement.name, os.stat(path).st_mode & 0o7777)
    os.replace(replacement.name, path)
    print(f"{path}: patched compositor vertex shader to highp")
    return 0


if __name__ == "__main__":
    sys.exit(main())
