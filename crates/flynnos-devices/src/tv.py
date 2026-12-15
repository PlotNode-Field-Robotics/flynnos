# What FlynnOS runs on ARCADE for the `tv` tool (FT-756). It is sent with
# every call; it talks to a screen's FlynnOS TV app over TLS, trusting only
# the certificate whose SHA-256 the screen's record names, and sends the key
# that was set when it was paired. Keys stay in KEYS, readable by claude only,
# named by the pin they belong to; nothing else stays.
# Pictures and PDF pages are drawn here, by a child as user nobody: a PDF
# page with poppler's pdftoppm (Fire OS has no PDF engine), a picture turned
# upright and shrunk to the screen with Pillow when it can read it.
# In: one JSON request. Out: one line of JSON.
import base64
import hashlib
import http.client
import json
import os
import pwd
import re
import resource
import secrets
import socket
import ssl
import subprocess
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
    "picture": ("POST", "/show/picture"),
    "pdf": ("POST", "/show/picture"),
}
TIMEOUT = 35
# The screen a picture or page is drawn for; the app fits it to its own.
SCREEN = (1920, 1080)
# Most one child may take, and the limits it runs under (user nobody).
DRAW_S = 25
LIMITS = (
    (resource.RLIMIT_AS, 512 * 1024 * 1024),
    (resource.RLIMIT_CPU, DRAW_S),
    (resource.RLIMIT_NPROC, 64),
    (resource.RLIMIT_FSIZE, 1024 * 1024),
    (resource.RLIMIT_CORE, 0),
)
# UPRIGHT's exit when Pillow does not know the picture (HEIC, say): then the
# app may still read it, so the bytes go as they came. Any other failure
# (too big, too slow, broken) sends nothing.
UNKNOWN = 3
# Run by nobody: the picture on stdin, upright and at most SCREEN, out as
# JPEG (PNG when it has see-through parts). An animation: its first frame.
UPRIGHT = """
import io, sys
from PIL import Image, ImageOps, UnidentifiedImageError
Image.MAX_IMAGE_PIXELS = 50_000_000
try:
    im = Image.open(io.BytesIO(sys.stdin.buffer.read()), formats=["JPEG", "PNG", "GIF", "WEBP", "BMP"])
except UnidentifiedImageError:
    sys.exit(%d)
im.draft("RGB", (%d, %d))
im = ImageOps.exif_transpose(im)
im.thumbnail((%d, %d))
o = io.BytesIO()
if im.mode in ("RGBA", "LA", "P"):
    im.save(o, "PNG")
else:
    im.convert("RGB").save(o, "JPEG", quality=90)
sys.stdout.buffer.write(o.getvalue())
""" % ((UNKNOWN,) + SCREEN * 2)
# The whole call's end on the monotonic clock: set from the request.
DEADLINE = [time.monotonic() + TIMEOUT]


def left():
    """Seconds left of the call; none left: nothing more is started."""
    t = DEADLINE[0] - time.monotonic()
    if t < 1:
        raise No("ARCADE ran out of time before it could send it: nothing was shown")
    return t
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


# A page the TV could not load (FT-762): the app's phrase and the web view's
# error name or the HTTP status, nothing else of what the page said.
PAGE_FAILED = re.compile(
    r"the TV could not load it: (net::ERR_[A-Z0-9_]{1,60}|HTTP [1-5][0-9][0-9]( [A-Za-z][A-Za-z '-]{0,40})?)"
)


def said_plainly(status, said):
    e = said.get("error")
    if isinstance(e, str) and (e in KNOWN or PAGE_FAILED.fullmatch(e)):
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
    c = Pinned(req["host"], int(req["port"]), req["pin"], min(TIMEOUT, left()))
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


def limited():
    for what, most in LIMITS:
        resource.setrlimit(what, (most, most))


def nobody(cmd, data):
    """cmd as user nobody, under LIMITS, data on stdin: (exit, stdout, stderr);
    exit None when it ran too long or could not start."""
    who = pwd.getpwnam("nobody")
    try:
        r = subprocess.run(cmd, input=data, capture_output=True, timeout=min(DRAW_S, left()),
                           user=who.pw_uid, group=who.pw_gid, extra_groups=[],
                           preexec_fn=limited, cwd="/", env={"PATH": "/usr/bin:/bin"})
    except (OSError, subprocess.SubprocessError):
        return None, b"", b""
    return r.returncode, r.stdout, r.stderr


def upright(data):
    """The picture upright and screen-sized; as it came only when Pillow does
    not know its kind."""
    code, out, _ = nobody([sys.executable, "-I", "-c", UPRIGHT], data)
    if code == 0 and out:
        return out
    if code == UNKNOWN:
        return data
    raise No("ARCADE could not prepare this picture (too big, too slow or broken): nothing was shown")


def pdf_page(data, page):
    """Page `page` of the PDF in `data`, drawn to fit SCREEN, and the page count."""
    code, info, err = nobody(["pdfinfo", "-f", str(page), "-l", str(page), "-"], data)
    past = re.search(rb"after the last page \((\d+)\)", err)
    if past:
        raise No("no page %d: the PDF has %s" % (page, past.group(1).decode()))
    m = re.search(rb"^Pages:\s+(\d+)", info, re.M)
    if code != 0 or not m:
        raise No("ARCADE could not read this PDF (is it a PDF, and is poppler-utils installed?)")
    pages = int(m.group(1))
    text = info.decode("utf-8", "replace")
    size = re.search(r"^Page\s+%d size:\s+([\d.]+) x ([\d.]+)" % page, text, re.M)
    rot = re.search(r"^Page\s+%d rot:\s+(\d+)" % page, text, re.M)
    w, h = (float(size.group(1)), float(size.group(2))) if size else (0.0, 0.0)
    if w < 1 or h < 1:
        raise No("page %d of this PDF has no size to draw" % page)
    if rot and int(rot.group(1)) % 180 == 90:
        w, h = h, w
    scale = min(SCREEN[0] / w, SCREEN[1] / h)
    code, png, _ = nobody(["pdftoppm", "-png", "-singlefile", "-f", str(page), "-l", str(page),
                           "-scale-to-x", str(max(1, round(w * scale))),
                           "-scale-to-y", str(max(1, round(h * scale))), "-"], data)
    if code != 0 or not png:
        raise No("ARCADE could not draw page %d of this PDF" % page)
    return png, pages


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
    limit = req.get("limit_s")
    if isinstance(limit, int) and limit > 0:
        DEADLINE[0] = time.monotonic() + limit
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
    extra = {}
    if what in ("picture", "pdf"):
        try:
            data = base64.b64decode(req.get("data", ""), validate=True)
        except ValueError:
            raise No("the file did not arrive whole")
        if what == "pdf":
            page = req.get("page")
            if not isinstance(page, int) or page < 1:
                raise No("page is a number from 1")
            body, extra["pages"] = pdf_page(data, page)
            extra["page"] = page
        else:
            body = upright(data)
    else:
        body = req.get("body", "").encode("utf-8")
    status, said = ask(req, method, path, body, key)
    if status == 403 and said.get("error") == "wrong key":
        raise No("the screen does not know ARCADE's key any more: pair it again")
    out = {"ok": status == 200 and said.get("ok") is True, "status": status}
    out.update(extra)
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
