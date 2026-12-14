# What FlynnOS runs on a PiKVM for the `screen` tool (FT-751). It is sent with
# every call and nothing stays there: no file of it, no picture, no typed text.
# It needs root and what a PiKVM has: kvmd, ustreamer, Pillow, tesseract.
# In: one JSON request. Out: one line of JSON, then the picture's bytes.
import fcntl
import glob
import http.client
import io
import json
import os
import select
import signal
import socket
import stat
import subprocess
import sys
import time

KEYBOARD, MOUSE = "/dev/kvmd-hid-keyboard", "/dev/kvmd-hid-mouse"
KEYMAP_FILE = "/usr/share/kvmd/keymaps/en-us"
GADGET = "/sys/kernel/config/usb_gadget/kvmd"
LUN = GADGET + "/functions/mass_storage.usb0/lun.0/"
IMAGES = "/var/lib/kvmd/msd"
VIDEO = "/dev/kvmd-video"
WEB_VIEW, OWN = "/run/kvmd/ustreamer.sock", "/run/flynnos-screen.sock"
LOCK = "/run/flynnos-screen.lock"
# what every chat model sees without making it smaller first
EDGE, PIXELS, BYTES = 1568, 1_150_000, 600_000
# the same with a picture after every step: the steps' ones are for proof
STEP_EDGE, STEPS_BYTES, LAST_BYTES = 1000, 420_000, 250_000
# one call answers within this many seconds; the connector ends it at 60
TIME = 40
# the most all pictures of one answer have; FlynnOS reads no more than 2 MB
TOTAL = 900_000
NO_PICTURE = "the PiKVM gets no picture: the computer is asleep or off, or the HDMI cable is out"


class No(Exception):
    """Why not, in plain words. `record` is what the ledger may keep of it,
    when the words themselves hold something the chat typed."""

    def __init__(self, words, record=None):
        super().__init__(words)
        self.record = record or words


class Stop(Exception):
    """An act that ends early on purpose: a text is not there."""


class Ended(BaseException):
    """Somebody ends this program. It unwinds, so every key is let go."""


sent = False  # did anything reach the computer?
stuck = []  # what may still be pressed, because letting go failed
began = time.time()
SIGNALS = (signal.SIGTERM, signal.SIGHUP, signal.SIGINT)


def calm():
    """From here on nothing interrupts: something is being let go."""
    for s in SIGNALS:
        signal.signal(s, signal.SIG_IGN)


def ended(*_):
    calm()
    raise Ended("the program on the PiKVM was ended from outside")


def left():
    return began + TIME - time.time()


def read(path):
    with open(path) as f:
        return f.read().strip()


def write(path, value):
    with open(path, "w") as f:
        f.write(value + "\n")


def usb():
    return read(glob.glob("/sys/class/udc/*/state")[0])


# ---- the picture


class Unix(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=4)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


def fetch(sock, path):
    c = Unix(sock)
    try:
        c.request("GET", path)
        return c.getresponse().read()
    finally:
        c.close()


def online(sock):
    """None: nobody streams there. Else whether the computer sends a picture."""
    try:
        return bool(json.loads(fetch(sock, "/state"))["result"]["source"]["online"])
    except (OSError, ValueError, KeyError, http.client.HTTPException):
        return None


class Camera:
    """The open web view's stream when there is one, else an own short one."""

    def __enter__(self):
        self.own = self.sock = None
        end = time.time() + 6
        try:
            while time.time() < end:
                for s in (WEB_VIEW, OWN):
                    if (s == WEB_VIEW or self.own) and online(s):
                        self.sock = s
                        if s == OWN:
                            time.sleep(0.3)
                        return self
                if online(WEB_VIEW) is None and (self.own is None or self.own.poll() is not None):
                    self.own = subprocess.Popen(
                        ["ustreamer", "--device=" + VIDEO, "--dv-timings", "--format=uyvy",
                         "--encoder=m2m-image", "--workers=3", "--quality=90",
                         "--unix=" + OWN, "--unix-rm", "--exit-on-parent-death"],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                time.sleep(0.2)
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        if self.own:
            self.own.terminate()
            try:
                self.own.wait(2)
            except subprocess.TimeoutExpired:
                self.own.kill()
                self.own.wait()
            if os.path.exists(OWN):
                os.remove(OWN)

    def shot(self):
        if not self.sock:
            return None
        from PIL import Image
        return Image.open(io.BytesIO(fetch(self.sock, "/snapshot"))).convert("RGB")


def bars(w, h, lit):
    """The computer's screen inside a picture of w x h, from the box that is
    not black. Black bars are two equal ones, left and right or above and
    below, around a screen of a usual shape. None: can't tell, it is dark."""
    if not lit:
        return None
    x0, y0, x1, y1 = lit
    left, right, top, bottom = x0, w - x1, y0, h - y1
    wide, high = max(left, right) <= 2, max(top, bottom) <= 2
    if wide and high:
        return [0, 0, w, h]
    if (high and abs(left - right) <= 4 or wide and abs(top - bottom) <= 4) and (
            1.2 <= (x1 - x0) / (y1 - y0) <= 2.5):
        return [x0, 0, x1, h] if high else [0, y0, w, y1]
    return None


def screen_of(img, known):
    """The computer's screen in this picture; `known` is what the last one said."""
    lit = img.convert("L").point(lambda v: 255 if v > 20 else 0).getbbox()
    found = bars(*img.size, lit)
    if found:
        return found
    if known and known["frame"] == list(img.size):
        return known["screen"]
    return [0, 0, *img.size]


def cut(img, screen, part):
    """The part of the screen a box means, in whole pixels of the frame."""
    if part:
        a, b, c, d = screen
        box = [max(a, int(part[0])), max(b, int(part[1])),
               min(c, int(part[2] + 0.999)), min(d, int(part[3] + 0.999))]
        if box[2] - box[0] >= 8 and box[3] - box[1] >= 8:
            return box
    return screen


def small(img, edge, most):
    """A JPEG of at most `most` bytes, and its size in pixels."""
    w, h = img.size
    k = min(1, edge / max(w, h), (PIXELS / (w * h)) ** 0.5)
    if k < 1:
        img = img.resize((max(1, int(w * k)), max(1, int(h * k))))
    for quality in (88, 70, 50, 30, 15):
        raw = io.BytesIO()
        img.save(raw, "JPEG", quality=quality)
        if raw.tell() <= most:
            break
    return raw.getvalue(), list(img.size)


def words(img):
    """The text on a picture. Small parts are read better when they are bigger."""
    img = img.convert("L")
    if img.size[0] * img.size[1] < 400_000:
        img = img.resize((img.size[0] * 2, img.size[1] * 2))
    raw = io.BytesIO()
    img.save(raw, "PNG")
    try:
        r = subprocess.run(["tesseract", "-", "-"], input=raw.getvalue(),
                           capture_output=True, timeout=max(1, left() + 10))
    except subprocess.TimeoutExpired:
        raise No("reading the text took too long: take the picture, or a smaller part")
    if r.returncode:
        raise No("the text could not be read: take the picture")
    return r.stdout.decode("utf-8", "replace").strip()


def loose(text):
    """Case, spaces and the shape of quotes don't count."""
    for a, b in (("\u2018", "'"), ("\u2019", "'"), ("\u201c", '"'), ("\u201d", '"')):
        text = text.replace(a, b)
    return "".join(text.casefold().split())


def answer(img, req, most=BYTES):
    """What the chat gets of a picture: its header and its bytes."""
    if img is None:
        return {"no_picture": NO_PICTURE}, b""
    known = req.get("known")
    screen = screen_of(img, known)
    fits = known and known["frame"] == list(img.size)
    shown = cut(img, screen, req.get("part") if fits else None)
    head = {"frame": list(img.size), "screen": screen, "shown": shown}
    if req.get("text"):
        head["text"] = words(img.crop(shown))
        return head, b""
    raw, head["size"] = small(img.crop(shown), EDGE, most)
    return head, raw


# ---- the hands


class Hands:
    """The keyboard and mouse the computer sees."""

    def __init__(self):
        from kvmd.keyboard.keysym import build_symmap
        from kvmd.keyboard.mappings import KEYMAP
        from kvmd.keyboard.printer import text_to_web_keys
        from kvmd.plugins.hid.otg.events import make_keyboard_report, make_mouse_report
        self.keymap, self.symbols = KEYMAP, build_symmap(KEYMAP_FILE)
        self.keys_of = text_to_web_keys
        self.keyboard, self.mouse = make_keyboard_report, make_mouse_report
        self.files, self.mods, self.held = {}, set(), []
        self.at, self.buttons = (0, 0), 0
        self.moved = self.keyed = False  # was it used at all?
        self.report = int(read(GADGET + "/functions/hid.usb1/report_length"))

    def out(self, dev, report):
        global sent
        try:
            if dev not in self.files:
                self.files[dev] = os.open(dev, os.O_WRONLY | os.O_NONBLOCK)
            end = time.time() + 2
            while True:
                try:
                    os.write(self.files[dev], report)
                    sent = True
                    return
                except BlockingIOError:
                    if time.time() > end:
                        raise No("the computer does not take keys or the mouse: it is asleep or off, or the USB cable is out")
                    select.select([], [self.files[dev]], [], 0.05)
        except OSError as e:
            raise No("the keyboard and mouse are not connected to a computer (%s)" % e.strerror)

    def key(self, name, down):
        u = self.keymap[name].usb
        if u.is_modifier:
            (self.mods.add if down else self.mods.discard)(u)
        elif down and u not in self.held:
            self.held.append(u)
        elif not down and u in self.held:
            self.held.remove(u)
        self.keyed = True
        self.out(KEYBOARD, self.keyboard(self.mods, (self.held + [None] * 6)[:6]))
        time.sleep(0.003)

    def point(self, wheel=0):
        if self.report < 6:
            raise No("the PiKVM's mouse is set to relative: points can't be used")
        self.moved = True
        # a report that is too short is dropped without a word
        self.out(MOUSE, self.mouse(True, self.buttons, *self.at, 0 if self.report > 6 else None, wheel))
        time.sleep(0.02)

    def release(self):
        """Let go of everything, each on its own: one that fails does not
        stop the other, and the chat is told."""
        self.buttons, self.mods, self.held = 0, set(), []
        for used, what, let_go in (
                (self.keyed, "a key", lambda: self.out(KEYBOARD, bytes(8))),
                (self.moved, "a mouse button", self.point)):
            if used:
                try:
                    let_go()
                except Exception:
                    stuck.append(what)

    def check(self, steps):
        """Say no before the first step, not in the middle."""
        for s in steps:
            if s[0] == "type":
                bad = [c for c in sorted(set(s[1])) if not list(self.keys_of(c, self.symbols))]
                if bad:
                    says = "nothing was typed: the keyboard has no key for "
                    raise No(says + " ".join(bad), says + "%d of the characters" % len(bad))
            elif s[0] == "keys":
                for k in sum(s[1], []):
                    if k not in self.keymap:
                        raise No("the PiKVM knows no key " + k, "the PiKVM does not know a key")

    def do(self, step):
        what, *a = step
        if what == "type":
            for k, down in self.keys_of(a[0], self.symbols):
                self.key(k, down)
        elif what == "keys":
            for chord in a[0]:
                for k in chord:
                    self.key(k, True)
                time.sleep(0.04)
                for k in reversed(chord):
                    self.key(k, False)
                time.sleep(0.04)
        elif what == "wait":
            time.sleep(a[0])
        else:
            self.at = (a[0], a[1])
            self.point()
            time.sleep(0.05)
            if what == "click":
                for _ in range(a[3]):
                    self.buttons = a[2]
                    self.point()
                    time.sleep(0.03)
                    self.buttons = 0
                    self.point()
                    time.sleep(0.04)
            elif what == "drag":
                self.buttons = 1
                self.point()
                time.sleep(0.15)
                for i in range(1, 21):
                    self.at = tuple(round(p + (q - p) * i / 20) for p, q in zip(a[:2], a[2:]))
                    self.point()
                time.sleep(0.15)
                self.buttons = 0
                self.point()
            elif what == "scroll":
                left = abs(a[2])
                while left:
                    n = min(5, left)
                    left -= n
                    self.point(n if a[2] > 0 else -n)
                    time.sleep(0.03)


def same(a, b):
    return all(abs(p - q) <= 4 for p, q in zip(a, b))


def seen(cam, req, part):
    img = cam.shot()
    if img is None:
        raise Stop(NO_PICTURE)
    return img.crop(cut(img, screen_of(img, req["known"]), part))


def wait_text(cam, req, limit, text, part, there):
    """Until `text` is there, or gone. One look when `limit` is 0."""
    end = time.time() + min(limit, left())
    while True:
        if (loose(text) in loose(words(seen(cam, req, part)))) == there:
            return
        if time.time() >= end:
            raise Stop("the text %s on the screen%s" % (
                "is not" if there else "is still", " part" if part else ""))
        time.sleep(0.3)


def wait_still(cam, req, limit, part):
    """Until nothing moves for a second; a blinking cursor doesn't count."""
    from PIL import ImageChops
    end, old, since = time.time() + min(limit, left()), None, time.time()
    while True:
        new = seen(cam, req, part).convert("L").resize((240, 150))
        if old is None or sum(ImageChops.difference(old, new).histogram()[12:]) > 18:
            old, since = new, time.time()
        elif time.time() - since >= 1:
            return
        if time.time() >= end:
            raise Stop("the screen is still changing")
        time.sleep(0.15)


def takes(step):
    """The seconds a step needs, where it says so."""
    return {"type": lambda: len(step[1]) * 0.012, "wait": lambda: step[1]}.get(step[0], lambda: 0)()


def act(req):
    hands, steps = Hands(), req["steps"]
    hands.check(steps)
    done, why, proof = 0, None, []
    with Camera() as cam:
        if req["exact"]:
            # the points were read from an earlier picture
            img, known = cam.shot(), req["known"]
            if img is None:
                raise No(NO_PICTURE + ". Keys still work, like shift to wake it")
            if list(img.size) != known["frame"] or not same(screen_of(img, known), known["screen"]):
                raise No("the computer's screen changed its size since that picture: look again")
        try:
            for s in steps:
                if left() < takes(s):
                    raise Stop("the time of one call is over: send the steps that are left in a new call")
                if s[0] == "expect":
                    wait_text(cam, req, 0, s[1], s[2], True)
                elif s[0] in ("for", "gone"):
                    wait_text(cam, req, s[1], s[2], s[3], s[0] == "for")
                elif s[0] == "still":
                    wait_still(cam, req, s[1], s[2])
                else:
                    hands.do(s)
                done += 1
                if req["each"] and done < len(steps):
                    time.sleep(0.4)
                    img = cam.shot()
                    if img:
                        raw, _ = small(img.crop(screen_of(img, req["known"])),
                                       STEP_EDGE, STEPS_BYTES // len(steps))
                        proof.append((done, raw))
        except Stop as e:
            why = str(e)
        except No as e:
            if not sent:
                raise
            why = str(e)
        finally:
            calm()
            hands.release()
        time.sleep(0.6)
        try:
            if cam.sock is None or not online(cam.sock):
                # keys may have woken it
                cam.__exit__()
                cam.__enter__()
            head, raw = answer(cam.shot(), req, LAST_BYTES if proof else BYTES)
        except Exception:
            head, raw = {"no_picture": "the picture after the steps failed: look"}, b""
    head["done"] = done
    if why:
        head["stopped"] = why
    # the steps ran: an answer that is too big must not hide that
    room, fit = TOTAL - len(raw), []
    for n, p in proof:
        if len(p) <= room:
            room -= len(p)
            fit.append((n, p))
    if len(fit) < len(proof):
        head["dropped"] = len(proof) - len(fit)
    head["proof"] = [[n, len(p)] for n, p in fit]
    return head, b"".join(p for _, p in fit) + raw


def look(req):
    with Camera() as cam:
        return answer(cam.shot(), req)


# ---- the drive


def in_drive():
    f = read(LUN + "file")
    return {"image": f, "as": "cd" if read(LUN + "cdrom") == "1" else "stick",
            "writable": read(LUN + "ro") == "0"} if f else None


def image(name):
    """The file of an image. Only a real file inside the images folder is
    one: this runs as root, and the computer could read anything else."""
    top = os.path.realpath(IMAGES)
    path = os.path.realpath(os.path.join(top, name))
    if path.startswith(top + "/"):
        try:
            if stat.S_ISREG(os.stat(path).st_mode):
                return path
        except OSError:
            pass
    return None


def images():
    names = sorted(os.path.relpath(os.path.join(d, n), IMAGES)
                   for d, _, names in os.walk(IMAGES) for n in names if not n.startswith("."))
    return [{"image": n, "mb": round(os.path.getsize(image(n)) / 1e6, 1)}
            for n in names if image(n)][:50]


def drive(req):
    global sent
    if req["as"] == "out":
        write(LUN + "forced_eject", "")
        sent = True
        return {"drive": in_drive(), "usb": usb()}, b""
    path = image(req["image"])
    if not path:
        raise No("there is no such image: status lists the ones there are")
    if os.path.getsize(path) < 512:
        raise No("that image is empty")
    cd = "1" if req["as"] == "cd" else "0"
    turn = read(LUN + "cdrom") != cd
    if turn and not req["replug"]:
        raise No("the computer knows the drive as a %s. To turn it into a %s the PiKVM's USB is unplugged and plugged in again: keyboard and mouse are gone for some seconds, and the computer may ask somebody at it to allow the accessory. If that is fine, send this again with replug true"
                 % (("stick", "cd") if cd == "1" else ("cd", "stick")))
    write(LUN + "forced_eject", "")
    sent = True
    write(LUN + "cdrom", cd)
    write(LUN + "ro", "0" if req["writable"] and cd == "0" else "1")
    try:
        write(LUN + "file", path)
    except OSError as e:
        raise No("the image could not go in (%s); the drive is empty" % e.strerror)
    finally:
        if turn:
            calm()
            port = read(GADGET + "/UDC")
            write(GADGET + "/UDC", "")
            time.sleep(1)
            write(GADGET + "/UDC", port)
    end = time.time() + 10
    while usb() != "configured" and time.time() < end:
        time.sleep(0.2)
    return {"drive": in_drive(), "usb": usb(), "replugged": turn}, b""


# ---- power


def board():
    """The power board's pins as kvmd has them; None: it is set to none."""
    import yaml
    r = subprocess.run(["kvmd", "-m"], capture_output=True, timeout=15)
    c = yaml.safe_load(r.stdout)["kvmd"]["atx"]
    return c if c.get("type") == "gpio" else None


def pinctrl(*words):
    return subprocess.run(["pinctrl", *words], capture_output=True, text=True,
                          check=True, timeout=3).stdout


def high(pin):
    return "| hi" in pinctrl("get", str(pin))


def light(c):
    return "on" if high(c["power_led_pin"]) != bool(c["power_led_inverted"]) else "off"


def let_go(pin):
    """pinctrl does not say when a pin did not change, so look."""
    for _ in range(4):
        try:
            pinctrl("set", pin, "op", "dl")
            if "| lo" in pinctrl("get", pin):
                return True
        except (OSError, subprocess.SubprocessError):
            pass
        time.sleep(0.2)
    return False


def power(req):
    global sent
    c = board()
    if not c:
        raise No("this PiKVM is set up without the power board")
    pin = str(c["reset_switch_pin" if req["press"] == "reset" else "power_switch_pin"])
    before, free = light(c), True
    try:
        try:
            # kvmd holds these pins and its web login is Flynn's, so this goes
            # around it. The pins are outputs already; op keeps them so
            pinctrl("set", pin, "op", "dh")
            sent = True
        except subprocess.TimeoutExpired:
            sent = True
            raise
        if not high(pin):
            sent = False
            raise No("the button was not pressed: the PiKVM's pin did not change")
        time.sleep(5.5 if req["press"] == "hold" else 0.3)
    finally:
        calm()
        free = let_go(pin)
        if not free and sent:
            stuck.append("the %s button of the computer" % ("reset" if req["press"] == "reset" else "power"))
    if not free:
        raise No("the button was pressed, but letting it go failed")
    time.sleep(2)
    return {"power_light_before": before, "power_light": light(c)}, b""


def status(_):
    r = subprocess.run(["v4l2-ctl", "-d", VIDEO, "--query-dv-timings"], capture_output=True, text=True)
    size = [w.split()[-1] for w in r.stdout.splitlines() if "Active" in w]
    try:
        c = board()
        power_light = light(c) if c else None
    except Exception:
        power_light = "could not be read"
    return {"picture": "x".join(size) if size and "0" not in size else None,
            "usb": usb(), "web_view_open": online(WEB_VIEW) is not None,
            "drive": in_drive(), "images": images(),
            "power_light": power_light}, b""


def main():
    req = json.loads(sys.stdin.buffer.read())
    for s in SIGNALS:
        signal.signal(s, ended)
    try:
        with open(LOCK, "w") as lock:
            end = time.time() + 8
            while True:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    if time.time() > end:
                        raise No("the PiKVM is still busy with the call before this one")
                    time.sleep(0.1)
            head, raw = {"look": look, "act": act, "drive": drive, "power": power,
                         "status": status}[req["do"]](req)
    except (Exception, Ended) as e:
        kind = "the PiKVM failed: " + type(e).__name__
        why, record = {No: lambda: (str(e), e.record), Ended: lambda: (str(e), str(e))}.get(
            type(e), lambda: ("%s: %s" % (kind, e), kind))()
        head, raw = {"error": why[:600], "record": record[:200], "sent": sent}, b""
    if stuck:
        head["stuck"] = " and ".join(stuck)
    sys.stdout.buffer.write(json.dumps(head).encode() + b"\n" + raw)


if __name__ == "__main__":
    main()
