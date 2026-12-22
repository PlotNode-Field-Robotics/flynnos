#!/usr/bin/env python3
"""Check the Mac `tentacle` file on Linux, where otool and codesign do not exist.

Usage: check-macho.py BINARY MAX_MINOS VERSION

It reads the Mach-O file itself and fails unless:
- it is a thin arm64 Mach-O executable for macOS, loaded by /usr/lib/dyld;
- every library it links is under /usr/lib/ or /System/Library/, and it has
  no rpath;
- its minimum macOS version is not newer than MAX_MINOS;
- it carries an ad-hoc code signature whose SHA-256 hashes cover every byte
  up to the signature and match (arm64 macOS kills unsigned programs);
- nothing follows the signature: it and __LINKEDIT end where the file ends;
- it holds the whole line "User-Agent: tentacle/VERSION" (compiled in from the
  crate version).
It also requires these checks to fail on a copy with one byte changed, on
copies with bytes appended, and for the version with its last character cut.
"""
import hashlib
import struct
import sys

MH_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_ARM64 = 0x0100000C
MH_EXECUTE = 2
LC_SEGMENT_64 = 0x19
LC_LOAD_DYLINKER = 0x0E
LC_CODE_SIGNATURE = 0x1D
LC_VERSION_MIN_MACOSX = 0x24
LC_BUILD_VERSION = 0x32
LC_RPATH = 0x8000001C
# load, weak, reexport, lazy, upward
LC_DYLIBS = {0x0C, 0x80000018, 0x8000001F, 0x20, 0x80000023}
PLATFORM_MACOS = 1

SUPERBLOB_MAGIC = 0xFADE0CC0
CODEDIRECTORY_MAGIC = 0xFADE0C02
CS_ADHOC = 0x2
CS_HASHTYPE_SHA256 = 2


class Bad(Exception):
    pass


def need(ok, why):
    if not ok:
        raise Bad(why)


def version_text(v):
    return f"{v >> 16}.{(v >> 8) & 0xFF}.{v & 0xFF}"


def load_commands(data):
    need(len(data) >= 32, "too short for a Mach-O header")
    magic, cpu, _sub, filetype, ncmds, sizeofcmds = struct.unpack_from("<6I", data)
    need(magic == MH_MAGIC_64, "not a thin 64-bit Mach-O file")
    need(cpu == CPU_TYPE_ARM64, f"cpu type {cpu:#x} is not arm64")
    need(filetype == MH_EXECUTE, f"file type {filetype} is not an executable")
    at = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<2I", data, at)
        need(size >= 8 and at + size <= 32 + sizeofcmds, "bad load command")
        yield cmd, data[at : at + size]
        at += size


def string_at(command, offset):
    return command[offset:].split(b"\0", 1)[0].decode()


def check_end(data):
    """The signature is the last thing in the file and in __LINKEDIT."""
    ends, signatures = [], []
    for cmd, c in load_commands(data):
        if cmd == LC_SEGMENT_64 and c[8:24].rstrip(b"\0") == b"__LINKEDIT":
            ends.append(sum(struct.unpack_from("<2Q", c, 40)))
        elif cmd == LC_CODE_SIGNATURE:
            signatures.append(struct.unpack_from("<2I", c, 8))
    need(len(signatures) == 1, "not exactly one code signature")
    start, size = signatures[0]
    need(ends == [len(data)], "__LINKEDIT does not end where the file ends")
    need(start + size == len(data), "the signature does not end the file")


def version_marker(version):
    # delimited on both sides, so 0.3.4 does not match 0.3.41
    return f"User-Agent: tentacle/{version}\r\n".encode()


def check_header(data, max_minos):
    libs, loader, minos, signature = [], None, [], None
    for cmd, c in load_commands(data):
        if cmd in LC_DYLIBS:
            libs.append(string_at(c, struct.unpack_from("<I", c, 8)[0]))
        elif cmd == LC_LOAD_DYLINKER:
            loader = string_at(c, struct.unpack_from("<I", c, 8)[0])
        elif cmd == LC_RPATH:
            raise Bad("has an rpath")
        elif cmd == LC_BUILD_VERSION:
            platform, low = struct.unpack_from("<2I", c, 8)
            need(platform == PLATFORM_MACOS, f"platform {platform} is not macOS")
            minos.append(low)
        elif cmd == LC_VERSION_MIN_MACOSX:
            minos.append(struct.unpack_from("<I", c, 8)[0])
        elif cmd == LC_CODE_SIGNATURE:
            signature = struct.unpack_from("<2I", c, 8)
    for lib in libs:
        print(f"links {lib}")
        need(
            lib.startswith(("/usr/lib/", "/System/Library/")) and "/../" not in lib,
            f"links a library outside the OS: {lib}",
        )
    need("/usr/lib/libSystem.B.dylib" in libs, "does not link libSystem")
    need(loader == "/usr/lib/dyld", f"loader is {loader}")
    need(len(minos) == 1, "no single minimum macOS version")
    major, minor = (int(x) for x in max_minos.split("."))
    print(f"minimum macOS {version_text(minos[0])} (limit {max_minos})")
    need(minos[0] <= (major << 16 | minor << 8), "needs a newer macOS than allowed")
    need(signature is not None, "no code signature")
    return signature


def check_signature(data, signature):
    start, size = signature
    need(start + size <= len(data), "the signature runs past the file")
    blob = data[start : start + size]
    magic, length, count = struct.unpack_from(">3I", blob)
    need(magic == SUPERBLOB_MAGIC and length <= size, "bad signature blob")
    # only zero padding up to 16-byte alignment may follow the blob
    need(
        size - length < 16 and blob[length:] == bytes(size - length),
        "bytes after the signature blob",
    )
    slots = {}
    for i in range(count):
        kind, offset = struct.unpack_from(">2I", blob, 12 + 8 * i)
        n = struct.unpack_from(">I", blob, offset + 4)[0]
        need(offset + n <= length, "bad entry in the signature blob")
        slots[kind] = blob[offset : offset + n]
    # slot 0, and the alternates at 0x1000 and up
    directories = [b for k, b in slots.items() if k == 0 or 0x1000 <= k < 0x1006]
    need(0 in slots, "no code directory")
    for cd in directories:
        (magic, _len, _ver, flags, hash_at, _ident, n_special, n_code, limit) = (
            struct.unpack_from(">9I", cd)
        )
        hash_size, hash_type, _platform, page_bits = struct.unpack_from(">4B", cd, 36)
        need(magic == CODEDIRECTORY_MAGIC, "bad code directory")
        need(flags & CS_ADHOC, "the signature is not ad hoc")
        need(
            hash_type == CS_HASHTYPE_SHA256 and hash_size == 32,
            "the hashes are not SHA-256",
        )
        need(limit == start, "the signature does not cover the whole file before it")
        page = 1 << page_bits
        need(page in (4096, 16384), f"page size {page}")
        need(n_code == (limit + page - 1) // page, "wrong number of page hashes")
        for i in range(n_code):
            want = cd[hash_at + 32 * i : hash_at + 32 * (i + 1)]
            got = hashlib.sha256(data[i * page : min((i + 1) * page, limit)]).digest()
            need(got == want, f"page {i} does not match its hash")
        for kind in range(1, n_special + 1):
            want = cd[hash_at - 32 * kind : hash_at - 32 * (kind - 1)]
            if kind in slots:
                need(hashlib.sha256(slots[kind]).digest() == want, f"slot {kind} hash")
            else:
                need(want == bytes(32), f"slot {kind} is hashed but missing")
        print(f"ad-hoc signature: {n_code} page hashes of {page} bytes match")


def must_fail(what, check, data, *args):
    try:
        check(data, *args)
    except Bad as e:
        print(f"{what} is refused: {e}")
    else:
        raise Bad(f"{what} still passes")


def main():
    path, max_minos, version = sys.argv[1:]
    with open(path, "rb") as f:
        data = f.read()
    signature = check_header(data, max_minos)
    check_end(data)
    check_signature(data, signature)
    need(version_marker(version) in data, f"the file is not tentacle {version}")
    print(f"holds tentacle {version}")
    # The checks must be able to fail.
    changed = bytearray(data)
    changed[signature[0] - 1] ^= 1
    must_fail("a changed byte", check_signature, bytes(changed), signature)
    for extra in (b"\0", b"appended"):
        must_fail(f"a copy with {len(extra)} bytes appended", check_end, data + extra)
    need(
        version_marker(version[:-1]) not in data,
        f"version {version[:-1]} also matches",
    )
    print(f"version {version[:-1]} does not match")


if __name__ == "__main__":
    try:
        main()
    except Bad as e:
        sys.exit(f"check-macho: {e}")
