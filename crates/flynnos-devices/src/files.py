# Reads one file from the files folder of a login on ARCADE (FT-790), for
# `upload {"path": ...}` and `device_copy` with `store_blob`. Runs as root,
# sent with every call. Input on stdin, one JSON object:
#   {"login": "claude", "dir": "files", "path": "/home/claude/files/x", "max": N}
# Answer on stdout: one JSON line, {"ok": true, "size": N} followed by the
# bytes, or {"ok": false, "why": "...", "kind": "..."} and nothing else.
# "kind" says why: "missing" (no such file or folder under the files
# folder), "not_file" (there, but not a regular file), "big" (over the
# limit) or "refused" (anything else, such as a path outside the folder: the
# answer for it never depends on what is there).
#
# Only a regular file under <home of login>/<dir> is read. The folder itself
# and every part of the path below it are opened relative to the one
# before, never following a link (the folder may not be a link either), so
# a link anywhere below the folder, `.` or `..`, a FIFO, a device or a
# folder is refused, and so is a file with a second hard link (it may be a
# file from elsewhere).
import errno
import json
import os
import pwd
import stat
import sys

CLOEXEC = getattr(os, "O_CLOEXEC", 0)


class No(Exception):
    kind = "refused"


class Big(No):
    kind = "big"


class Missing(No):
    kind = "missing"


class NotFile(No):
    kind = "not_file"


def root_of(login, sub):
    return os.path.join(pwd.getpwnam(login).pw_dir, sub)


def parts(root, path):
    """The parts of `path` below `root` (as written, or as it really is), or
    None when the path is not plainly below it."""
    if "\0" in path:
        return None
    for r in (root, os.path.realpath(root)):
        if path.startswith(r.rstrip("/") + "/"):
            ps = path[len(r.rstrip("/")) + 1:].split("/")
            if all(p not in ("", ".", "..") for p in ps):
                return ps
    return None


def read_under(root, ps, cap):
    """The bytes of the regular file `ps` below `root`, at most `cap`."""
    try:
        fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | CLOEXEC)
    except OSError as e:
        if os.path.islink(root):
            raise No("the files folder %s is a link; it must be a real folder" % root)
        if e.errno == errno.ENOENT:
            raise No("the files folder %s is not there yet (device_copy makes it)" % root)
        raise No("the files folder %s cannot be opened" % root)
    shown = "/".join(ps)
    try:
        for p in ps[:-1]:
            try:
                n = os.open(p, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | CLOEXEC, dir_fd=fd)
            except OSError as e:
                if e.errno == errno.ENOENT:
                    raise Missing("no folder on the way to %s under %s" % (shown, root))
                raise No("no folder on the way to %s under %s (or a link is in the way; links are not followed)" % (shown, root))
            os.close(fd)
            fd = n
        try:
            f = os.open(ps[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | CLOEXEC, dir_fd=fd)
        except OSError as e:
            if e.errno == errno.ENOENT:
                raise Missing("no file %s under %s" % (shown, root))
            raise No("%s under %s cannot be read (it may be a link; links are not followed)" % (shown, root))
    finally:
        os.close(fd)
    try:
        st = os.fstat(f)
        if not stat.S_ISREG(st.st_mode):
            raise NotFile("%s under %s is not a regular file (a folder? pack it with tar first)" % (shown, root))
        if st.st_nlink != 1:
            raise No("%s under %s has another hard link; copy it to a file of its own first" % (shown, root))
        if st.st_size > cap:
            raise Big("%s is %d bytes; this route takes at most %d" % (shown, st.st_size, cap))
        chunks, got = [], 0
        while got <= cap:
            b = os.read(f, min(1 << 16, cap + 1 - got))
            if not b:
                break
            chunks.append(b)
            got += len(b)
        if got > cap:
            raise Big("%s grew past %d bytes while it was read" % (shown, cap))
        return b"".join(chunks)
    finally:
        os.close(f)


def run(req):
    login, sub, path, cap = req["login"], req["dir"], req["path"], int(req["max"])
    if not isinstance(path, str) or not path.startswith("/"):
        raise No("the path must be absolute")
    try:
        root = root_of(login, sub)
    except KeyError:
        raise No("ARCADE has no login %s, so it has no files folder" % login)
    ps = parts(root, path)
    if ps is None:
        raise No("only files under %s (ARCADE's files folder, where device_copy puts files) can be uploaded by path, with no . or .. in the path" % root)
    return read_under(root, ps, cap)


def main():
    try:
        req = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        data = run(req)
        head = {"ok": True, "size": len(data)}
    except No as e:
        data, head = b"", {"ok": False, "why": str(e), "kind": e.kind}
    except Exception as e:  # noqa: BLE001 - one plain line, never a trace
        data, head = b"", {"ok": False, "why": "the reader on ARCADE failed: %s" % type(e).__name__, "kind": "refused"}
    sys.stdout.buffer.write(json.dumps(head).encode("utf-8") + b"\n" + data)
    sys.stdout.buffer.flush()


# run as a program (python3 -c): __main__; the tests load it under another name
if __name__ == "__main__":
    main()
