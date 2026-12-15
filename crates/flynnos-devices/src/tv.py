# What FlynnOS runs on ARCADE for the `tv` tool (FT-756). It is sent with
# every call; it talks to a screen's FlynnOS TV app over TLS, trusting only
# the certificate whose SHA-256 the screen's record names, and sends the key
# that was set when it was paired. Keys stay in KEYS, readable by claude only,
# named by the pin they belong to; nothing else stays.
# In: one JSON request. Out: one line of JSON.
import hashlib
import http.client
import json
import os
import pwd
import re
import secrets
import socket
import ssl
import sys
import time

KEYS = "/home/claude/.flynnos-tv"
PENDING = KEYS + "/pending"
HEX64, HEX32 = re.compile(r"[0-9a-f]{64}"), re.compile(r"[0-9a-f]{32}")
PATHS = {
    "ping": ("GET", "/ping"),
    "text": ("POST", "/show/text"),
    "web": ("POST", "/show/web"),
    "youtube": ("POST", "/show/youtube"),
    "home": ("POST", "/home"),
    "rest": ("POST", "/rest"),
}
TIMEOUT = 35
# A pairing not finished in this long is over; its pending key is removed.
PENDING_S = 600
# What a screen said, passed on only when it is one of the app's own phrases;
# anything else becomes a fixed phrase for its status.
KNOWN = {
    "replaced by a newer request",
    "not a web address",
    "not a YouTube link",
    "YouTube app did not start",
    "not a picture this screen can read",
    "too big for this screen's memory",
    "the screen did not draw in time",
    "width is 320 to 3840 CSS pixels",
}
BY_STATUS = {
    400: "the screen refused it as a bad request",
    403: "the screen refused ARCADE",
    404: "the TV app does not know this request: it may need an update",
    408: "it reached the screen too slowly",
    413: "it is too big for the screen",
    422: "the screen could not show it",
    500: "the TV app failed",
    504: "the screen did not draw in time",
}


class No(Exception):
    pass


class Unreachable(No):
    """Nothing answered: the screen may be asleep or off."""


def folder(path):
    """KEYS and PENDING: claude's, nobody else may look in."""
    claude = pwd.getpwnam("claude")
    os.makedirs(path, mode=0o700, exist_ok=True)
    os.chown(path, claude.pw_uid, claude.pw_gid)
    os.chmod(path, 0o700)


def write_secret(path, text):
    claude = pwd.getpwnam("claude")
    tmp = path + ".new"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(text)
        f.flush()
        os.fsync(f.fileno())
    os.chown(tmp, claude.pw_uid, claude.pw_gid)
    os.replace(tmp, path)


def read_secret(path):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except FileNotFoundError:
        return None
    with os.fdopen(fd) as f:
        return f.read().strip()


def said_plainly(status, said):
    e = said.get("error")
    if isinstance(e, str) and e in KNOWN:
        return e
    return BY_STATUS.get(status, "the screen said no (status %d)" % status)


def clean_pending():
    """Pairings started long ago and never finished: their keys go."""
    now = time.time()
    for name in os.listdir(PENDING):
        p = os.path.join(PENDING, name)
        try:
            if now - os.lstat(p).st_mtime > PENDING_S:
                os.unlink(p)
        except OSError:
            pass


class Pinned(http.client.HTTPConnection):
    """TLS 1.2 or newer; the only trust is the pinned certificate."""

    def __init__(self, host, port, pin, timeout=TIMEOUT):
        super().__init__(host, port, timeout=timeout)
        self.pin = pin

    def connect(self):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        ctx.minimum_version = ssl.TLSVersion.TLSv1_2
        try:
            raw = socket.create_connection((self.host, self.port), 8)
            s = ctx.wrap_socket(raw)
        except OSError as e:
            raise Unreachable("the screen did not answer (%s)" % type(e).__name__)
        got = hashlib.sha256(s.getpeercert(binary_form=True)).hexdigest()
        if got != self.pin:
            s.close()
            raise No("the screen at that address has another certificate than its record names: pair it again, or look who answers there")
        s.settimeout(self.timeout)
        self.sock = s


def ask(req, method, path, body, key):
    limit = req.get("limit_s")
    limit = min(TIMEOUT, limit) if isinstance(limit, int) and limit > 0 else TIMEOUT
    c = Pinned(req["host"], int(req["port"]), req["pin"], limit)
    headers = {"Content-Length": str(len(body))}
    if key:
        headers["X-FlynnOS-Key"] = key
    try:
        c.request(method, path, body=body, headers=headers)
        r = c.getresponse()
        text = r.read(65536).decode("utf-8", "replace")
    except (OSError, http.client.HTTPException) as e:
        # it was reached: what was sent may be on the screen, so never again
        raise No("the screen stopped answering (%s): look before sending it again" % type(e).__name__)
    finally:
        c.close()
    try:
        said = json.loads(text)
    except ValueError:
        said = {"ok": False, "error": text[:300]}
    return r.status, said


def options(req):
    q = []
    w = req.get("width")
    if isinstance(w, int) and w > 0:
        q.append("width=%d" % w)
    for k in ("bare", "fit"):
        if req.get(k) is True:
            q.append(k + "=1")
    return ("?" + "&".join(q)) if q else ""


def run(req):
    what = req.get("do")
    if what == "pair_prepare":
        folder(KEYS)
        folder(PENDING)
        clean_pending()
        code, key = secrets.token_hex(16), secrets.token_hex(32)
        write_secret(os.path.join(PENDING, code), key)
        return {"ok": True, "code": code}
    pin = req.get("pin", "")
    if not HEX64.fullmatch(pin):
        raise No("the screen's record has no pin to check it by")
    if what == "pair":
        code = req.get("code", "")
        if not HEX32.fullmatch(code):
            raise No("pairing needs the code it was opened with")
        pending = os.path.join(PENDING, code)
        key = read_secret(pending)
        if key is None:
            raise No("that pairing was not started here, or is over: start again")
        try:
            status, said = ask(req, "POST", "/pair", ("%s\n%s" % (code, key)).encode(), None)
            if status != 200:
                raise No("the screen refused the pairing (its two minutes may be over): start again")
            write_secret(os.path.join(KEYS, pin + ".key"), key)
        finally:
            os.unlink(pending)
        return {"ok": True}
    if what not in PATHS:
        raise No("unknown do")
    key = read_secret(os.path.join(KEYS, pin + ".key"))
    if not key:
        raise No("ARCADE holds no key for this screen: pair it again")
    method, path = PATHS[what]
    if what in ("web", "rest"):
        path += options(req)
    body = req.get("body", "").encode("utf-8")
    status, said = ask(req, method, path, body, key)
    if status == 403 and said.get("error") == "wrong key":
        raise No("the screen does not know ARCADE's key any more: pair it again")
    out = {"ok": status == 200 and said.get("ok") is True, "status": status}
    for k in ("drawn_ms", "total_ms", "front", "resting", "api", "css_width"):
        if k in said:
            out[k] = said[k]
    if not out["ok"]:
        out["error"] = said_plainly(status, said)
    return out


def main():
    try:
        req = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        out = run(req)
    except Unreachable as e:
        out = {"ok": False, "error": str(e), "unreachable": True}
    except No as e:
        out = {"ok": False, "error": str(e)}
    except Exception as e:  # noqa: BLE001 - one plain line, never a trace
        out = {"ok": False, "error": "the sender on ARCADE failed: %s" % type(e).__name__}
    sys.stdout.write(json.dumps(out) + "\n")


main()
