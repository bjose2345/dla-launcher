"""The mini player's window checks, inside the e2e container only (container.sh starts it).

Each scenario starts the program as the launcher would, talks the protocol on its stdin and
stdout, and looks at the X server: properties, focus, stacking, positions and the pixels of the
bar. All text is made up. Results are appended to /out/results.json.
"""

import ctypes
import json
import os
import queue
import struct
import subprocess
import sys
import threading
import time
import zlib

PROGRAM = "/opt/dla-miniplayer"
OUT = "/out"
RESULTS = f"{OUT}/results.json"
# Look B (layout.rs), logical pixels: 470 wide, 94 high, 211 with the deck at its tallest. The
# deck opens to the rows a line takes: 161 for one row of each script, 211 for two of each.
WIDTH, SHORT, TALL = 470, 94, 211
ONE_EACH, TWO_EACH = 161, 211
# Above the deck's rows: the short bar less its bottom padding, a margin, the rule, a margin.
DECK_TEXT_TOP = 99
BACKGROUND = "#15171d"
RAISED = "#2c303a"
MUTED = "#9aa0ad"
DEFAULT_ACCENT = "#fc65b6"
COVER = (10, 8, 48, 48)
TITLE = (68, 15, 236, 18)
SOURCE = (68, 33, 236, 16)
PREVIOUS = (328, 32)
PLAY = (359, 32)
NEXT = (390, 32)
RESTORE = (424, 32)
CLOSE = (448, 32)
# Inside the play button's accent circle, above its icon.
PLAY_FILL = (359, 21)
BARS = (58, 62, 354, 24)
SEEK_MIDDLE = (235, 74)
BODY = (150, 40)
DECK = (12, 99, 446, 104)
# The middle of the deck's first row when the deck holds one row of each script.
JAPANESE_ROW = (100, 101, 270, 15)
# A column in the bar's plain left margin, inside its rounded corners: only the bar's background.
MARGIN_COLUMN = 11
# Below and right of the pointer on the next button, where its tooltip opens, outside the
# button's round hover; and a strip of that hover left of the icon.
TIP_AREA = (400, 50, 20, 4)
RING_AREA = (378, 28, 3, 8)
# What a launcher or a player can set to keep Vulkan from the program, so that wgpu uses GL.
NO_VULKAN = {"VK_DRIVER_FILES": "/nonexistent/vulkan.json", "VK_ICD_FILENAMES": "/nonexistent/vulkan.json"}

HELLO = {
    "type": "hello",
    "protocol": 2,
    "labels": {"title": "Mini player", "play": "Play", "pause": "Pause"},
    "place": {"x": 200, "y": 300},
    "futureField": {"ignored": True},
}
TRACK = {
    "type": "track",
    "workTitle": "Sample work · 雨の夜 (made up)",
    "trackTitle": "Sample track 03",
    "trackNumber": 3,
    "trackCount": 12,
    "cover": "/tmp/cover.png",
    "duration": 180,
}
LONG_TITLE = "Sample track 07 · a long made-up title that keeps going well past its box ～雨の夜～"
LONG_WORK = "Sample work · a long made-up name that never fits beside its track count ～雨の夜～"
LINES = [
    ("今日はゆっくり休んでね。", "Kyō wa yukkuri yasunde ne.", "Take it easy today."),
    ("雨の音が聞こえる？", "Ame no oto ga kikoeru?", "Can you hear the rain?"),
    (
        "窓の外では静かな雨が降り続いていて、遠くの踏切の音がかすかに聞こえてくる夜です。"
        "傘を持たずに出かけた人たちは、軒下で雨宿りをしながら空を見上げています。",
        "Mado no soto de wa shizuka na ame ga furitsuzuite ite, tōku no fumikiri no oto ga kasuka ni "
        "kikoete kuru yoru desu. Kasa o motazu ni dekaketa hitotachi wa, nokishita de amayadori o "
        "shinagara sora o miagete imasu.",
        "Outside the window a quiet rain keeps falling, and the far-off railway crossing is faintly "
        "heard tonight. People who went out without umbrellas wait under the eaves, looking up at "
        "the sky.",
    ),
]
PEAKS = [round(0.15 + 0.8 * abs(((index * 37) % 96) / 95 - 0.5) * 2 * (0.6 + 0.4 * ((index * 7) % 5) / 4), 3)
         for index in range(96)]

results = []


def record(scenario, name, ok, detail=""):
    results.append({"scenario": scenario, "check": name, "ok": bool(ok), "detail": str(detail)})
    print(f"{'PASS' if ok else 'FAIL'} {scenario}: {name} {detail}".rstrip(), flush=True)


def note(scenario, name, detail):
    results.append({"scenario": scenario, "check": name, "ok": None, "detail": str(detail)})
    print(f"NOTE {scenario}: {name} {detail}", flush=True)


def run(*args, timeout=15):
    return subprocess.run(args, capture_output=True, text=True, timeout=timeout)


def line_message(index):
    japanese, romaji, english = LINES[index % len(LINES)]
    return {"type": "line", "japanese": japanese, "romaji": romaji, "english": english}


def write_cover(path):
    size = 128
    rows = b"".join(
        b"\0" + bytes(value for x in range(size) for value in (40 + x, 60 + y, 160, 255))
        for y in range(size)
    )

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(rows))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as file:
        file.write(png)


def write_plain_picture(path, width, height, colour):
    rows = b"".join(b"\0" + bytes(colour) * width for _ in range(height))

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(rows))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as file:
        file.write(png)


def write_broken_cover(path):
    """A PNG whose header is right and whose picture data is not, so that only decoding fails."""
    header = b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR" + struct.pack(">IIBBBBB", 64, 64, 8, 6, 0, 0, 0)
    header += struct.pack(">I", zlib.crc32(header[12:29]))
    with open(path, "wb") as file:
        file.write(header + struct.pack(">I", 64) + b"IDAT" + bytes(range(64)) + b"\0\0\0\0")


class Bar:
    def __init__(self, scenario, environment=None):
        self.scenario = scenario
        env = dict(os.environ)
        env.update(environment or {})
        self.stderr_path = f"{OUT}/{scenario}-stderr.log"
        self.stderr = open(self.stderr_path, "w")
        self.process = subprocess.Popen(
            [PROGRAM], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr, env=env
        )
        self.messages = queue.Queue()
        self.seen = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.process.stdout:
            try:
                message = json.loads(raw)
            except ValueError:
                message = {"type": "unreadable", "raw": raw.decode(errors="replace")}
            self.seen.append(message)
            self.messages.put(message)

    def send(self, message):
        self.write((json.dumps(message, ensure_ascii=False) + "\n").encode())

    def write(self, data):
        try:
            self.process.stdin.write(data)
            self.process.stdin.flush()
        except BrokenPipeError:
            pass

    def wait_for(self, kind, timeout=5.0, **fields):
        deadline = time.monotonic() + timeout
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                return None
            try:
                message = self.messages.get(timeout=left)
            except queue.Empty:
                return None
            if message.get("type") == kind and all(message.get(k) == v for k, v in fields.items()):
                return message

    def drain(self):
        drained = []
        while True:
            try:
                drained.append(self.messages.get_nowait())
            except queue.Empty:
                return drained

    def stderr_text(self):
        self.stderr.flush()
        with open(self.stderr_path, encoding="utf-8", errors="replace") as file:
            return file.read()

    def window(self, timeout=10.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for line in self.stderr_text().splitlines():
                if " window 0x" in line:
                    return line.split(" window ")[1].split()[0]
            time.sleep(0.1)
        return None

    def close_stdin(self):
        try:
            self.process.stdin.close()
        except BrokenPipeError:
            pass

    def exit_code(self, timeout):
        try:
            return self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            return None

    def stop(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        self.stderr.close()


class Desktop:
    def __init__(self, scenario, manager):
        self.processes = []
        self.terminal = None
        self.typed = f"/tmp/typed-{scenario}.txt"
        if manager == "mutter":
            self.start(["mutter", "--x11", "--replace"], f"{OUT}/{scenario}-mutter.log")
        elif manager == "openbox":
            self.start(["openbox"], f"{OUT}/{scenario}-openbox.log")
        if manager:
            self.wait_for_manager()

    def start(self, command, log):
        self.processes.append(
            subprocess.Popen(command, stdout=open(log, "w"), stderr=subprocess.STDOUT)
        )

    def wait_for_manager(self):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if "window id" in run("xprop", "-root", "_NET_SUPPORTING_WM_CHECK").stdout:
                time.sleep(1)
                return
            time.sleep(0.2)

    def open_terminal(self):
        self.start(
            [
                "xterm", "-fa", "DejaVu Sans Mono", "-fs", "10", "-geometry", "50x8+20+20",
                "-title", "focus-target", "-e", "sh", "-c", f"cat > {self.typed}",
            ],
            "/dev/null",
        )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            found = run("xdotool", "search", "--class", "xterm").stdout.split()
            if found:
                self.terminal = found[0]
                time.sleep(0.5)
                return self.terminal
            time.sleep(0.2)
        return None

    def focus_terminal(self):
        if run("xdotool", "windowactivate", "--sync", self.terminal, timeout=5).returncode != 0:
            run("xdotool", "windowfocus", "--sync", self.terminal, timeout=5)
        time.sleep(0.3)

    def close(self):
        for process in reversed(self.processes):
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
        time.sleep(0.5)


def position(window):
    info = run("xwininfo", "-id", window).stdout
    values = {}
    for line in info.splitlines():
        line = line.strip()
        if line.startswith("Absolute upper-left X:"):
            values["x"] = int(line.split(":")[1])
        if line.startswith("Absolute upper-left Y:"):
            values["y"] = int(line.split(":")[1])
    return values.get("x"), values.get("y")


def window_state(window):
    return run("xprop", "-id", window, "_NET_WM_STATE").stdout


def wait_for_state(window, wanted, timeout=6.0):
    deadline = time.monotonic() + timeout
    state = ""
    while time.monotonic() < deadline:
        state = window_state(window)
        if all(name in state for name in wanted):
            return True, state.strip()
        time.sleep(0.2)
    return False, state.strip()


def screen(path):
    run("import", "-window", "root", path, timeout=20)
    return path


def measure(path, rect, operation, color=BACKGROUND, fuzz="4%"):
    """The share of the rectangle that is `color` ("colour"), the bar's background
    ("background") or bright ("ink")."""
    x, y, width, height = rect
    crop = f"{width}x{height}+{x}+{y}"
    if operation == "background":
        color = BACKGROUND
    if operation in ("background", "colour"):
        arguments = ["-fuzz", fuzz, "-fill", "black", "+opaque", color, "-fill", "white", "-opaque", color]
    else:
        arguments = ["-colorspace", "Gray", "-threshold", "45%"]
    out = run("convert", path, "-crop", crop, "+repage", *arguments, "-format", "%[fx:mean]", "info:")
    try:
        return float(out.stdout.strip())
    except ValueError:
        return -1.0


def ink_height(path, rect):
    """The height of the box around the bright pixels in the rectangle."""
    x, y, width, height = rect
    out = run("convert", path, "-crop", f"{width}x{height}+{x}+{y}", "+repage", "-colorspace", "Gray",
              "-threshold", "45%", "-format", "%@", "info:").stdout.strip()
    try:
        return int(out.split("x")[1].split("+")[0])
    except (IndexError, ValueError):
        return -1


def differing(first, second, rect):
    """How many pixels of the rectangle differ between two screens."""
    x, y, width, height = rect
    crop = f"{width}x{height}+{x}+{y}"
    out = run("compare", "-metric", "AE", "(", first, "-crop", crop, "+repage", ")",
              "(", second, "-crop", crop, "+repage", ")", "null:")
    try:
        return int(float(out.stderr.split()[0]))
    except (IndexError, ValueError):
        return -1


def grab(rect):
    """The raw pixels of a rectangle of the screen, read straight from the X server: a few
    milliseconds, where a whole screen through ImageMagick takes about a second."""
    x, y, width, height = rect
    libc = ctypes.CDLL("libc.so.6")
    xcb = ctypes.CDLL("libxcb.so.1")

    class Cookie(ctypes.Structure):
        _fields_ = [("sequence", ctypes.c_uint)]

    class Screens(ctypes.Structure):
        _fields_ = [("data", ctypes.c_void_p), ("rem", ctypes.c_int), ("index", ctypes.c_int)]

    xcb.xcb_connect.restype = ctypes.c_void_p
    xcb.xcb_get_setup.restype = ctypes.c_void_p
    xcb.xcb_get_setup.argtypes = [ctypes.c_void_p]
    xcb.xcb_setup_roots_iterator.restype = Screens
    xcb.xcb_setup_roots_iterator.argtypes = [ctypes.c_void_p]
    xcb.xcb_get_image.restype = Cookie
    xcb.xcb_get_image.argtypes = [ctypes.c_void_p, ctypes.c_uint8, ctypes.c_uint32, ctypes.c_int16,
                                  ctypes.c_int16, ctypes.c_uint16, ctypes.c_uint16, ctypes.c_uint32]
    xcb.xcb_get_image_reply.restype = ctypes.c_void_p
    xcb.xcb_get_image_reply.argtypes = [ctypes.c_void_p, Cookie, ctypes.c_void_p]
    xcb.xcb_get_image_data.restype = ctypes.c_void_p
    xcb.xcb_get_image_data.argtypes = [ctypes.c_void_p]
    xcb.xcb_get_image_data_length.restype = ctypes.c_int
    xcb.xcb_get_image_data_length.argtypes = [ctypes.c_void_p]
    xcb.xcb_disconnect.argtypes = [ctypes.c_void_p]
    libc.free.argtypes = [ctypes.c_void_p]
    connection = xcb.xcb_connect(None, None)
    try:
        root = ctypes.c_uint32.from_address(xcb.xcb_setup_roots_iterator(xcb.xcb_get_setup(connection)).data).value
        reply = xcb.xcb_get_image_reply(connection, xcb.xcb_get_image(connection, 2, root, x, y, width, height,
                                                                      0xFFFFFFFF), None)
        if not reply:
            return b""
        data = ctypes.string_at(xcb.xcb_get_image_data(reply), xcb.xcb_get_image_data_length(reply))
        libc.free(reply)
        return data
    finally:
        xcb.xcb_disconnect(connection)


def visible(origin, height, scale=1):
    """The first and last rows of the window that show the bar, read in a column of its plain
    margin; (None, None) when the bar is not there."""
    column = grab((origin[0] + MARGIN_COLUMN * scale, origin[1], 1, height * scale))
    want = (0x1d, 0x17, 0x15)
    rows = [row for row in range(len(column) // 4)
            if all(abs(column[row * 4 + channel] - value) <= 6 for channel, value in enumerate(want))]
    if not rows:
        return None, None
    return origin[1] + rows[0], origin[1] + rows[-1]


def bar_height(extent):
    top, bottom = extent
    return None if top is None else bottom - top + 1


def bright(rect):
    """How many pixels of the rectangle are text: light in every channel."""
    if rect[2] <= 0 or rect[3] <= 0:
        return 0
    data = grab(rect)
    return sum(1 for index in range(0, len(data), 4) if min(data[index:index + 3]) > 150)


def changed_pixels(first, second):
    return sum(1 for index in range(0, min(len(first), len(second)), 4)
               if first[index:index + 3] != second[index:index + 3])


def window_size(window):
    info = run("xwininfo", "-id", window).stdout
    values = {}
    for line in info.splitlines():
        line = line.strip()
        if line.startswith("Width:"):
            values["width"] = int(line.split(":")[1])
        if line.startswith("Height:"):
            values["height"] = int(line.split(":")[1])
    return values.get("width"), values.get("height")


def wait_for_size(window, wanted, timeout=4.0):
    deadline = time.monotonic() + timeout
    found = window_size(window)
    while time.monotonic() < deadline and found != wanted:
        time.sleep(0.1)
        found = window_size(window)
    return found


def pixel(path, x, y):
    return run("convert", path, "-format", f"%[pixel:p{{{x},{y}}}]", "info:").stdout.strip()


def save_crop(path, rect, target):
    x, y, width, height = rect
    run("convert", path, "-crop", f"{width}x{height}+{x}+{y}", "+repage", target)


def offset(origin, point):
    return origin[0] + point[0], origin[1] + point[1]


def click(at):
    run("xdotool", "mousemove", str(at[0]), str(at[1]), "click", "1")


def drag(start, by, steps=10):
    run("xdotool", "mousemove", str(start[0]), str(start[1]))
    time.sleep(0.3)
    run("xdotool", "mousedown", "1")
    for step in range(1, steps + 1):
        run("xdotool", "mousemove",
            str(start[0] + by[0] * step // steps), str(start[1] + by[1] * step // steps))
        time.sleep(0.05)
    run("xdotool", "mouseup", "1")


def cpu_ticks(pid):
    with open(f"/proc/{pid}/stat") as file:
        fields = file.read().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def rss(pid):
    with open(f"/proc/{pid}/status") as file:
        for line in file:
            if line.startswith("VmRSS"):
                return line.split(":")[1].strip()
    return "?"


def shared_memory_works():
    """Whether the X server attaches a 0600 segment of this user, as Mesa's software
    renderers need (MIT-SHM)."""
    libc = ctypes.CDLL("libc.so.6", use_errno=True)
    xcb = ctypes.CDLL("libxcb.so.1")
    shm = ctypes.CDLL("libxcb-shm.so.0")

    class Cookie(ctypes.Structure):
        _fields_ = [("sequence", ctypes.c_uint)]

    xcb.xcb_connect.restype = ctypes.c_void_p
    xcb.xcb_generate_id.restype = ctypes.c_uint32
    xcb.xcb_generate_id.argtypes = [ctypes.c_void_p]
    xcb.xcb_request_check.restype = ctypes.c_void_p
    xcb.xcb_request_check.argtypes = [ctypes.c_void_p, Cookie]
    xcb.xcb_disconnect.argtypes = [ctypes.c_void_p]
    shm.xcb_shm_attach_checked.restype = Cookie
    shm.xcb_shm_attach_checked.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32,
                                           ctypes.c_uint8]
    libc.shmat.restype = ctypes.c_void_p
    connection = xcb.xcb_connect(None, None)
    segment = libc.shmget(0, 4096, 0o1000 | 0o600)
    libc.shmat(segment, None, 0)
    error = xcb.xcb_request_check(
        connection, shm.xcb_shm_attach_checked(connection, xcb.xcb_generate_id(connection), segment, 0))
    libc.shmctl(segment, 0, None)
    xcb.xcb_disconnect(connection)
    return not error


def cpu_use(bar, updates):
    pid = bar.process.pid
    start = cpu_ticks(pid)
    time.sleep(10)
    idle = (cpu_ticks(pid) - start) / 10
    start = cpu_ticks(pid)
    for step in range(40):
        if updates:
            bar.send({"type": "playback", "playing": True, "position": 42 + step / 4, "duration": 180})
            if step % 8 == 0:
                bar.send(line_message(step // 8 % 2))
        time.sleep(0.25)
    busy = (cpu_ticks(pid) - start) / 10
    return f"idle {idle:.1f} %, 4 updates a second {busy:.1f} %, RSS {rss(pid)}"


def cpu_over(bar, seconds, step=None):
    """Percent of one core over `seconds`, calling `step(n)` four times a second if given."""
    pid = bar.process.pid
    start = cpu_ticks(pid)
    for tick in range(int(seconds * 4)):
        if step:
            step(tick)
        time.sleep(0.25)
    return (cpu_ticks(pid) - start) / seconds


def start_playing(bar, hello=None, track=None, captions=True, line=1):
    bar.send(hello or HELLO)
    bar.send(track or TRACK)
    bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
    bar.send({"type": "waveform", "peaks": PEAKS})
    bar.send({"type": "captions", "on": captions})
    if line is not None:
        bar.send(line_message(line))


def short_place(tall_at, scale=1, screen_height=800, height=TALL):
    """The short bar's place for a bar `height` high at `tall_at` on the bench's one 1280 by 800
    screen (ADR 0114): its bottom edge in the lower half, its top edge in the upper half."""
    short, tall = SHORT * scale, height * scale
    up = (tall_at[0], tall_at[1] + tall - short)
    down = tall_at
    lower = [place[1] * 2 + short > screen_height for place in (up, down)]
    if lower == [True, True]:
        return up
    if lower == [False, False]:
        return down
    return up if (tall_at[1] + (tall - short) // 2) * 2 + short > screen_height else down


def bar_rect(origin, height=TALL, scale=1):
    return origin[0], origin[1], WIDTH * scale, height * scale


def opened(scenario, bar, environment_note=""):
    ready = bar.wait_for("ready", timeout=20)
    record(scenario, "ready", ready is not None, json.dumps(ready, ensure_ascii=False) + environment_note)
    window = bar.window() if ready else None
    record(scenario, "window reported", window is not None, window or bar.stderr_text()[-300:])
    return ready, window


def scenario_main():
    s = "main"
    record(s, "the X server takes this user's shared memory", shared_memory_works())
    desktop = Desktop(s, "mutter")
    terminal = desktop.open_terminal()
    record(s, "terminal for focus", terminal is not None)
    bar = Bar(s, {"WAYLAND_DISPLAY": "wayland-nowhere", "XDG_SESSION_TYPE": "wayland",
                  "DLA_MINIPLAYER_LOG": "info"})
    try:
        start_playing(bar)
        ready, window = opened(s, bar, " (WAYLAND_DISPLAY and XDG_SESSION_TYPE=wayland set)")
        if not window:
            return
        record(s, "protocol 2 handshake", ready.get("protocol") == 2 and ready.get("program") == "dla-miniplayer"
               and ready.get("japaneseFont") is True, ready)
        chosen = [line for line in bar.stderr_text().splitlines() if "Selected GPU" in line or "fonts " in line]
        note(s, "renderer and fonts", " | ".join(chosen))
        ok, state = wait_for_state(window, ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_SKIP_TASKBAR",
                                            "_NET_WM_STATE_SKIP_PAGER"])
        record(s, "above, off taskbar and pager", ok, state)
        size = wait_for_size(window, (WIDTH, TALL))
        origin = position(window)
        placed = time.monotonic()
        extent = visible(origin, TALL)
        while extent[0] is None and time.monotonic() - placed < 5:
            time.sleep(0.05)
            extent = visible(origin, TALL)
        shown = time.monotonic() - placed
        record(s, "the bar shows once its window has its place and size", extent[0] is not None and shown < 3,
               f"its first frame {shown:.2f} s later (software rendering)")
        time.sleep(1)
        extent = visible(origin, TALL)
        record(s, "opens at the given place, the deck open to the line's one row of each script",
               origin == (200, 300) and size == (WIDTH, TALL) and extent == (300, 300 + ONE_EACH - 1),
               f"window {size} at {origin}, bar from {extent[0]} to {extent[1]}")
        hints = run("xprop", "-id", window, "WM_HINTS", "WM_PROTOCOLS", "_MOTIF_WM_HINTS").stdout
        record(s, "never asks for the keyboard", "input focus: False" in hints
               and "WM_TAKE_FOCUS" not in hints, " / ".join(line.strip() for line in hints.splitlines()))
        time.sleep(0.5)
        shot = screen(f"{OUT}/main-start.png")
        rect = bar_rect(origin, ONE_EACH)
        drawn = measure(shot, rect, "background")
        record(s, "bar drawn", drawn > 0.5, f"bar background on {drawn:.2f} of the bar")
        japanese_ink = measure(shot, offset_rect(origin, JAPANESE_ROW), "ink")
        record(s, "Japanese row has text", japanese_ink > 0.03, f"{japanese_ink:.3f} bright")
        accent = measure(shot, offset_rect(origin, (*PLAY_FILL, 1, 1)), "colour", DEFAULT_ACCENT, "3%")
        record(s, "play button in the launcher's accent", accent == 1.0,
               pixel(shot, origin[0] + PLAY_FILL[0], origin[1] + PLAY_FILL[1]))
        bars = measure(shot, offset_rect(origin, BARS), "colour", "#3a3f4b", "3%")
        played = measure(shot, offset_rect(origin, BARS), "colour", DEFAULT_ACCENT, "3%")
        record(s, "waveform bars drawn, played part in the accent", bars > 0.05 and played > 0.02,
               f"grey {bars:.3f}, accent {played:.3f}")
        corner = pixel(shot, origin[0], origin[1])
        record(s, "rounded corner shows what is behind", corner not in ("srgb(21,23,29)",), corner)
        short_ink = ink_height(shot, offset_rect(origin, DECK))
        save_crop(shot, rect, f"{OUT}/main-bar.png")

        desktop.focus_terminal()
        focus_before = run("xdotool", "getwindowfocus").stdout.strip()
        bar.drain()
        click(offset(origin, PLAY))
        pressed = bar.wait_for("command", name="playPause")
        record(s, "play press reported", pressed is not None, pressed)
        time.sleep(0.5)
        focus_after = run("xdotool", "getwindowfocus").stdout.strip()
        active = run("xprop", "-root", "_NET_ACTIVE_WINDOW").stdout.strip()
        record(s, "click leaves the keyboard where it was", focus_before == focus_after
               and focus_after != window, f"before {focus_before}, after {focus_after}, {active}")
        run("xdotool", "type", "--delay", "30", "typed after click\n")
        time.sleep(0.8)
        typed = open(desktop.typed).read() if os.path.exists(desktop.typed) else ""
        record(s, "typing still reaches the terminal", "typed after click" in typed, repr(typed))

        run("xdotool", "windowmove", terminal, "150", "260")
        desktop.focus_terminal()
        run("xdotool", "windowraise", terminal)
        time.sleep(1)
        stacking = run("xprop", "-root", "_NET_CLIENT_LIST_STACKING").stdout
        ids = [int(value.strip(), 16) for value in stacking.split("#")[-1].split(",") if value.strip()]
        bar_index = ids.index(int(window, 16)) if int(window, 16) in ids else -1
        term_index = ids.index(int(terminal)) if int(terminal) in ids else -1
        covered = screen(f"{OUT}/main-terminal-raised.png")
        still = measure(covered, rect, "background")
        record(s, "stays above a raised, focused window", bar_index > term_index >= 0 and still > 0.5,
               f"stacking index bar {bar_index}, terminal {term_index}; bar visible {still:.2f}")
        run("xdotool", "windowmove", terminal, "800", "20")
        time.sleep(0.5)

        bar.drain()
        click(offset(origin, SEEK_MIDDLE))
        seek = bar.wait_for("seek")
        record(s, "a press on the waveform seeks", seek is not None and abs(seek["position"] - 90) < 2, seek)
        bar.drain()
        start = offset(origin, (BARS[0] + BARS[2] // 4, SEEK_MIDDLE[1]))
        drag(start, (BARS[2] // 2, 0), steps=12)
        time.sleep(0.5)
        seeks = [m["position"] for m in bar.drain() if m.get("type") == "seek"]
        record(s, "a drag on the waveform seeks along and ends where it is let go",
               len(seeks) >= 2 and abs(seeks[0] - 45) < 3 and abs(seeks[-1] - 135) < 3
               and position(window) == origin, f"{[round(p, 1) for p in seeks]}")

        bar.send(line_message(2))
        time.sleep(1)
        long_shot = screen(f"{OUT}/main-long-line.png")
        long_ink = ink_height(long_shot, offset_rect(origin, DECK))
        grown = visible(origin, TALL)
        record(s, "long lines wrap to two lines each and the deck grows to hold them",
               window_size(window) == (WIDTH, TALL) and grown == (300, 300 + TWO_EACH - 1)
               and long_ink > 80 and 0 < short_ink < 65,
               f"text {short_ink} px high for one line each, {long_ink} px for the long line, "
               f"bar from {grown[0]} to {grown[1]}")
        save_crop(long_shot, bar_rect(origin), f"{OUT}/main-bar-long-line.png")
        bar.send(line_message(1))
        time.sleep(1)
        kept = visible(origin, TALL)
        record(s, "a shorter line leaves the deck as tall as it is", kept == grown, f"bar from {kept[0]} to {kept[1]}")

        bar.drain()
        drag(offset(origin, BODY), (200, 120))
        moved = bar.wait_for("moved", timeout=4)
        after = position(window)
        expected = (origin[0] + 200, origin[1] + 120)
        record(s, "a drag of the tall bar by its body reports the short bar's place", moved is not None
               and after == expected and (moved["x"], moved["y"]) == short_place(after),
               f"{moved} for the tall bar at {after}")

        bar.drain()
        bar.send({"type": "place", "x": 5000, "y": 5000})
        time.sleep(1.2)
        placed = position(window)
        extra = [m for m in bar.drain() if m.get("type") == "moved"]
        record(s, "place is kept on the monitor", placed == (1280 - WIDTH, 800 - TALL) and not extra,
               f"{placed}, moved messages {extra}")
        bar.send({"type": "place", "x": 200, "y": 300})
        time.sleep(1)

        bar.write(b"{not json\n")
        bar.write(b"x" * 20000 + b"\n")
        bar.write(b"\xff\xfe\n")
        bar.send({"type": "volume", "level": 3})
        bar.send({"type": "playback", "playing": False, "position": 10, "rate": 2})
        bar.send({"type": "waveform", "peaks": [-1, 0.5, 7, 0.2]})
        time.sleep(0.5)
        bar.drain()
        click(offset(position(window), PLAY))
        alive = bar.wait_for("command", name="playPause")
        skipped = [line for line in bar.stderr_text().splitlines() if "skipped" in line]
        record(s, "bad lines are skipped and counted, bad peaks are held", alive is not None
               and len(skipped) == 4 and "4 so far" in skipped[-1], " | ".join(skipped))
        bar.send({"type": "waveform", "peaks": PEAKS})

        usage = cpu_use(bar, True)
        origin = position(window)
        hover = offset(origin, (NEXT[0] + 1, NEXT[1] + 1))
        run("xdotool", "mousemove", str(hover[0]), str(hover[1]))
        time.sleep(1.2)
        shown = screen(f"{OUT}/main-tooltip.png")
        tip = measure(shown, offset_rect(origin, TIP_AREA), "background")
        ring = measure(shown, offset_rect(origin, RING_AREA), "background")
        run("xdotool", "mousemove", "10", "790")
        time.sleep(1)
        left = screen(f"{OUT}/main-pointer-left.png")
        tip_after = measure(left, offset_rect(origin, TIP_AREA), "background")
        ring_after = measure(left, offset_rect(origin, RING_AREA), "background")
        record(s, "tooltip and hover go when the pointer leaves",
               tip < 0.5 and ring < 0.5 and tip_after > 0.95 and ring_after > 0.95,
               f"tooltip area background {tip:.2f} then {tip_after:.2f}, "
               f"button ring {ring:.2f} then {ring_after:.2f}")
        note(s, "cpu and memory at scale 1", usage)

        bar.close_stdin()
        code = bar.exit_code(5)
        record(s, "ends when stdin ends", code == 0, f"exit code {code}")
    finally:
        bar.stop()
        desktop.close()


def scenario_captions():
    s = "captions"
    desktop = Desktop(s, "mutter")
    bar = Bar(s)
    try:
        start_playing(bar, hello={**HELLO, "place": {"x": 700, "y": 560}}, captions=False)
        ready, window = opened(s, bar)
        if not window:
            return
        size = wait_for_size(window, (WIDTH, SHORT))
        record(s, "captions off: the short bar", size == (WIDTH, SHORT) and position(window) == (700, 560),
               f"{size} at {position(window)}")
        bar.drain()
        bar.send({"type": "captions", "on": True})
        size = wait_for_size(window, (WIDTH, TALL))
        time.sleep(1)
        moved = bar.wait_for("moved", timeout=0.5)
        at = position(window)
        extent = visible(at, TALL)
        record(s, "captions on in the lower half: the window grows over the bar, whose deck opens upward "
               "from its bottom edge to the line's height, no move reported",
               size == (WIDTH, TALL) and at == (700, 560 + SHORT - TALL)
               and extent == (560 + SHORT - ONE_EACH, 560 + SHORT - 1) and moved is None,
               f"window {size} at {at}, bar from {extent[0]} to {extent[1]}, {moved}")
        shot = screen(f"{OUT}/captions-on.png")
        ink = measure(shot, offset_rect((700, extent[0]), (DECK[0], DECK_TEXT_TOP, DECK[2], ONE_EACH - DECK_TEXT_TOP)),
                      "ink")
        record(s, "the deck shows the line", ink > 0.01, f"{ink:.3f} bright")
        bar.drain()
        bar.send({"type": "captions", "on": False})
        size = wait_for_size(window, (WIDTH, SHORT))
        moved = bar.wait_for("moved", timeout=1.5)
        record(s, "captions off again: the deck closes, the short bar is back at its place, no move reported",
               size == (WIDTH, SHORT) and position(window) == (700, 560) and moved is None,
               f"{size} at {position(window)}, {moved}")
        bar.send({"type": "place", "x": 700, "y": 100})
        time.sleep(1)
        bar.drain()
        bar.send({"type": "captions", "on": True})
        size = wait_for_size(window, (WIDTH, TALL))
        time.sleep(1)
        extra = [m for m in bar.drain() if m.get("type") == "moved"]
        extent = visible(position(window), TALL)
        record(s, "captions on in the upper half: the top edge stays, the deck opens downward, no move",
               size == (WIDTH, TALL) and position(window) == (700, 100) and extent == (100, 100 + ONE_EACH - 1)
               and not extra, f"{size} at {position(window)}, bar from {extent[0]} to {extent[1]}, moved {extra}")
        bar.send({"type": "place", "x": 700, "y": 750})
        time.sleep(1)
        record(s, "a place while tall is the short bar's, clamped, and the tall bar grows from it",
               position(window) == (700, 800 - SHORT + SHORT - TALL), position(window))
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def show_once(s, place, scale, drag_by=None, captions_off_after=False):
    """One show as the launcher does it: hello at the kept place, captions on, then quit. Returns
    the tall bar's place, the short bar's place after captions off (if asked), and every
    `moved`."""
    environment = {"DLA_MINIPLAYER_LOG": "info"}
    if scale != 1:
        environment["GPUI_X11_SCALE_FACTOR"] = str(scale)
    bar = Bar(s, environment)
    try:
        bar.send({**HELLO, "place": {"x": place[0], "y": place[1]}})
        bar.send(TRACK)
        bar.send({"type": "captions", "on": True})
        ready, window = opened(s, bar)
        if not window:
            return None, None, []
        wait_for_size(window, (WIDTH * scale, TALL * scale))
        time.sleep(1)
        if drag_by:
            at = position(window)
            top, _ = visible(at, TALL, scale)
            drag((at[0] + BODY[0] * scale, top + BODY[1] * scale), drag_by)
            time.sleep(1)
        tall_at = position(window)
        short_at = None
        if captions_off_after:
            bar.send({"type": "captions", "on": False})
            wait_for_size(window, (WIDTH * scale, SHORT * scale))
            time.sleep(1)
            short_at = position(window)
        bar.close_stdin()
        bar.exit_code(5)
        return tall_at, short_at, [(m["x"], m["y"]) for m in bar.seen if m.get("type") == "moved"]
    finally:
        bar.stop()


def scenario_reopen():
    s = "reopen"
    desktop = Desktop(s, "mutter")
    try:
        for scale, first in ((1, (700, 560)), (2, (300, 560))):
            kept = first
            seen = []
            for _ in range(5):
                tall_at, _, moves = show_once(f"{s}-{scale}", kept, scale)
                if moves:
                    kept = moves[-1]
                seen.append((tall_at, moves))
            tall = [at for at, _ in seen]
            grown_to = (first[0], first[1] + (SHORT - TALL) * scale)
            record(s, f"five shows with captions on in the lower half at scale {scale} open at the same place",
                   kept == first and all(at == grown_to for at in tall) and not any(moves for _, moves in seen),
                   f"kept place {kept}, tall bar at {tall}")
        tall_at, short_at, moves = show_once(f"{s}-drag", (700, 560), 1, drag_by=(-200, -60),
                                             captions_off_after=True)
        expected = short_place(tall_at) if tall_at else None
        record(s, "a drag of the tall bar, then captions off: the short bar is where the rule says",
               tall_at == (500, 383) and moves == [expected] and short_at == expected,
               f"tall bar dragged to {tall_at}, moved {moves}, short bar at {short_at}")
        again, _, moves_again = show_once(f"{s}-again", expected or (0, 0), 1)
        record(s, "the next show opens there and grows back to where the tall bar was left",
               again == tall_at and not moves_again, f"tall bar at {again}, moved {moves_again}")
    finally:
        desktop.close()


def scenario_deck():
    """The deck closed with captions on and no line, opening to the height of a line's rows,
    growing only, closing 2 s after the speaking stopped, clicks through its empty part. With a
    compositor, in the lower half: the bar keeps its bottom edge."""
    s = "deck"
    desktop = Desktop(s, "mutter")
    bar = Bar(s, {"DLA_MINIPLAYER_LOG": "info"})
    bottom = 560 + SHORT - 1
    try:
        start_playing(bar, hello={**HELLO, "place": {"x": 700, "y": 560}}, line=None)
        ready, window = opened(s, bar)
        if not window:
            return
        size = wait_for_size(window, (WIDTH, TALL))
        time.sleep(1)
        origin = position(window)
        extent = visible(origin, TALL)
        record(s, "captions on and no line: the deck is closed, the bar short at its place",
               size == (WIDTH, TALL) and origin == (700, 443) and extent == (560, bottom),
               f"window {size} at {origin}, bar from {extent[0]} to {extent[1]}")

        def follow(seconds):
            samples = []
            start = time.monotonic()
            while time.monotonic() - start < seconds:
                top, low = visible(origin, TALL)
                text = bright((origin[0] + DECK[0], top + DECK_TEXT_TOP, DECK[2], low - top - DECK_TEXT_TOP)) \
                    if top is not None else 0
                samples.append((round(time.monotonic() - start, 3), top, low, text))
                time.sleep(0.008)
            return samples

        bar.send(line_message(1))
        opening = follow(0.7)
        heights = [low - top + 1 for _, top, low, _ in opening if top is not None]
        steps = sorted({height for height in heights if SHORT < height < ONE_EACH})
        cut_text = [text for _, top, low, text in opening if top is not None and low - top + 1 < (SHORT + ONE_EACH) / 2]
        record(s, "a line opens the deck in eased steps to its rows' height, the bottom edge kept",
               {low for _, _, low, _ in opening} == {bottom} and heights == sorted(heights)
               and heights[-1] == ONE_EACH and len(steps) >= 2,
               f"heights {heights[0]}, steps {steps}, last {heights[-1]}; bottoms {sorted({low for _, _, low, _ in opening})}")
        record(s, "no text shows while the deck is less than half open, all of it once open",
               cut_text and max(cut_text) == 0 and opening[-1][3] > 200,
               f"bright pixels while under half open {cut_text}, open {opening[-1][3]}")
        bar.send(line_message(2))
        growing = follow(0.7)
        grown = [low - top + 1 for _, top, low, _ in growing]
        record(s, "a longer line grows it, the bottom edge kept",
               {low for _, _, low, _ in growing} == {bottom} and grown == sorted(grown) and grown[-1] == TWO_EACH
               and any(ONE_EACH < height < TWO_EACH for height in grown),
               f"heights {grown[0]} to {grown[-1]}")
        bar.send(line_message(1))
        time.sleep(0.7)
        record(s, "a shorter line leaves it as tall as it is", bar_height(visible(origin, TALL)) == TWO_EACH,
               visible(origin, TALL))

        lowest = TALL
        start = time.monotonic()
        for second in range(6):
            bar.send(line_message(second % 2))
            time.sleep(max(0.0, start + second + 0.5 - time.monotonic()))
            bar.send({"type": "line"})
            while time.monotonic() < start + second + 1:
                lowest = min(lowest, bar_height(visible(origin, TALL)) or 0)
                time.sleep(0.05)
        record(s, "lines 1 s apart with pauses between never close it", lowest == TWO_EACH,
               f"lowest height {lowest} over 6 s")
        bar.send(line_message(0))
        time.sleep(0.5)
        bar.send({"type": "line"})
        stopped = time.monotonic()
        time.sleep(1.7)
        held = visible(origin, TALL)
        time.sleep(max(0.0, stopped + 2.7 - time.monotonic()))
        closed = visible(origin, TALL)
        record(s, "2 s after a bare line it is closed, the bottom edge kept",
               bar_height(held) == TWO_EACH and closed == (560, bottom),
               f"at 1.7 s {held}, at 2.7 s {closed}")

        playing = {"type": "playback", "playing": True, "position": 60, "duration": 180}
        paused = {**playing, "playing": False}
        bar.send(line_message(1))
        time.sleep(0.7)
        bar.send(paused)
        stopped = time.monotonic()
        time.sleep(1.7)
        held = visible(origin, TALL)
        time.sleep(max(0.0, stopped + 2.7 - time.monotonic()))
        closed = visible(origin, TALL)
        record(s, "2 s after a pause with a line on it it is closed, the bottom edge kept",
               bar_height(held) == ONE_EACH and closed == (560, bottom), f"at 1.7 s {held}, at 2.7 s {closed}")
        bar.send({**paused, "position": 90})
        bar.send(line_message(0))
        time.sleep(0.7)
        sought = visible(origin, TALL)
        record(s, "a line sought to while paused does not open it", sought == (560, bottom), sought)
        bar.send({**playing, "position": 90})
        reopening = follow(0.7)
        heights = [low - top + 1 for _, top, low, _ in reopening]
        record(s, "playing again opens it for the current line in eased steps, the bottom edge kept",
               {low for _, _, low, _ in reopening} == {bottom} and heights == sorted(heights)
               and heights[-1] == ONE_EACH and any(SHORT < height < ONE_EACH for height in heights)
               and reopening[-1][3] > 200,
               f"heights {sorted(set(heights))}, {reopening[-1][3]} bright pixels once open")
        bar.send({"type": "line"})
        time.sleep(2.7)

        tester_log = f"{OUT}/deck-xev.log"
        desktop.start(["stdbuf", "-oL", "xev", "-geometry", "400x100+720+400", "-event", "button"], tester_log)
        tester = None
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not tester:
            found = run("xdotool", "search", "--name", "Event Tester").stdout.split()
            tester = found[0] if found else None
            time.sleep(0.2)
        time.sleep(1)
        if tester:
            area = position(tester)
            spot = (area[0] + 150, max(area[1] + 20, 443 + 20))
            bar.drain()
            click(spot)
            time.sleep(0.8)
            pressed = open(tester_log).read().count("ButtonPress")
            commands = [m for m in bar.drain() if m.get("type") in ("command", "moved", "seek")]
            record(s, "a click on the empty part reaches the window under the bar",
                   443 <= spot[1] < 560 and pressed == 1 and not commands and position(window) == origin,
                   f"tester at {area}, click at {spot}, presses seen {pressed}, bar sent {commands}")
            click((700 + PLAY[0], 560 + PLAY[1]))
            played = bar.wait_for("command", name="playPause", timeout=3)
            record(s, "the bar itself still takes clicks", played is not None
                   and open(tester_log).read().count("ButtonPress") == 1, played)
        else:
            record(s, "a click on the empty part reaches the window under the bar", False, "no event tester")
        moved = [m for m in bar.seen if m.get("type") == "moved"]
        record(s, "no move reported by opening, growing or closing", not moved and position(window) == origin, moved)
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def column_light(data, width):
    """The light in each column of a grabbed rectangle."""
    return [sum(data[column * 4 + 1::width * 4]) for column in range(width)]


def shift_left(before, after, most):
    """By how many pixels the text of `before` stands further left in `after`; negative when it
    went right."""
    def misfit(shift):
        pairs = list(zip(before[max(shift, 0):], after[max(-shift, 0):]))
        return sum(abs(one - other) for one, other in pairs) / len(pairs)
    return min(range(-most, most + 1), key=lambda shift: (misfit(shift), abs(shift)))


def check_back_and_forth(s):
    """A title a little too long at scale 2, where a step on the CPU is 15 whole pixels."""
    bar = Bar(f"{s}-back", {"GPUI_X11_SCALE_FACTOR": "2"})
    try:
        start_playing(bar, captions=False, line=None)
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(1.5)
        x, y, width, height = (value * 2 for value in TITLE)
        title = offset_rect(position(window), (x, y, width, height))
        bar.send({**TRACK, "trackTitle": "Sample track 05 · made-up, a bit too long"})
        time.sleep(0.3)
        start = time.monotonic()
        shown = [(0.0, grab(title))]
        while time.monotonic() - start < 17:
            data = grab(title)
            if data != shown[-1][1]:
                shown.append((time.monotonic() - start, data))
            time.sleep(0.02)
        lights = [column_light(data, width) for _, data in shown]
        shifts = [shift_left(one, other, 60) for one, other in zip(lights, lights[1:])]
        places = [sum(shifts[:index]) for index in range(len(shifts) + 1)]
        turns = [index for index in range(1, len(shifts)) if (shifts[index] > 0) != (shifts[index - 1] > 0)]
        rests = [shown[index + 1][0] - shown[index][0] for index in turns]
        end = max(places)
        back = places.index(0, turns[0]) if turns and 0 in places[turns[0]:] else None
        record(s, "a long title goes to its end, then back to its start step by step, and there again",
               shifts and shifts[0] > 0 and len(turns) >= 2 and places[turns[0]] == end and places[turns[1]] == 0
               and back is not None and changed_pixels(shown[0][1], shown[back][1]) == 0
               and max(abs(shift) for shift in shifts) <= 16 and all(1.8 < rest < 2.8 for rest in rests),
               f"places {places} px of 2 a pixel, rests {[round(rest, 2) for rest in rests]} s")
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()


def scenario_marquee():
    s = "marquee"
    desktop = Desktop(s, "mutter")
    bar = Bar(s, {"DLA_MINIPLAYER_LOG": "info"})
    try:
        start_playing(bar, captions=False, line=None)
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(1.5)
        origin = position(window)
        title = offset_rect(origin, TITLE)
        bar.send({**TRACK, "trackTitle": LONG_TITLE})
        sent = time.monotonic()

        def grab_at(after):
            time.sleep(max(0.0, sent + after - time.monotonic()))
            return grab(title), time.monotonic() - sent

        resting = [grab_at(after) for after in (0.3, 1.0, 1.7)]
        moving = [grab_at(after) for after in (2.6, 3.2, 3.8)]
        screen(f"{OUT}/marquee-moving.png")
        rest_change = [changed_pixels(resting[0][0], later) for later, _ in resting[1:]]
        move_change = [changed_pixels(earlier, later) for (earlier, _), (later, _) in zip(moving, moving[1:])]
        times = ", ".join(f"{at:.2f}" for _, at in resting + moving)
        record(s, "a long title rests 2 s, then moves", resting[-1][1] < 1.95 and moving[0][1] > 2.05
               and all(change == 0 for change in rest_change) and all(change > 50 for change in move_change),
               f"pixels changed while resting {rest_change}, while moving {move_change}, at {times} s")
        bar.send({**TRACK, "trackTitle": "Rain"})
        time.sleep(0.5)
        sent = time.monotonic()
        fitting = [grab_at(after) for after in (0.0, 2.5, 3.5)]
        screen(f"{OUT}/marquee-short.png")
        change = [changed_pixels(fitting[0][0], later) for later, _ in fitting[1:]]
        ink = measure(f"{OUT}/marquee-short.png", title, "ink")
        record(s, "a title that fits never moves", change == [0, 0] and ink > 0.01,
               f"pixels changed {change}, {ink:.3f} bright")
        bar.close_stdin()
        bar.exit_code(5)
        check_back_and_forth(s)
    finally:
        bar.stop()
        desktop.close()


def scenario_look():
    s = "look"
    desktop = Desktop(s, "mutter")
    write_broken_cover("/tmp/broken.png")
    bar = Bar(s)
    try:
        start_playing(bar, hello={**HELLO, "accent": "#30c060"}, track={**TRACK, "cover": None})
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(1.5)
        origin = position(window)
        shot = screen(f"{OUT}/look-no-picture.png")
        accent = measure(shot, offset_rect(origin, (*PLAY_FILL, 1, 1)), "colour", "#30c060", "3%")
        record(s, "the accent from hello fills the play button", accent == 1.0,
               pixel(shot, origin[0] + PLAY_FILL[0], origin[1] + PLAY_FILL[1]))
        played = measure(shot, offset_rect(origin, BARS), "colour", "#30c060", "3%")
        record(s, "and the played part of the waveform", played > 0.02, f"{played:.3f}")
        tile = measure(shot, offset_rect(origin, COVER), "colour", RAISED, "3%")
        mark = measure(shot, offset_rect(origin, COVER), "colour", MUTED, "8%")
        record(s, "no cover: the raised tile with the headphones mark", 0.6 < tile < 0.97 and mark > 0.03,
               f"tile {tile:.2f}, mark {mark:.3f}")
        save_crop(shot, bar_rect(origin, ONE_EACH), f"{OUT}/look-no-picture-bar.png")
        bar.send({**TRACK, "cover": "/tmp/broken.png"})
        time.sleep(1.5)
        shot = screen(f"{OUT}/look-broken-cover.png")
        tile = measure(shot, offset_rect(origin, COVER), "colour", RAISED, "3%")
        mark = measure(shot, offset_rect(origin, COVER), "colour", MUTED, "8%")
        record(s, "a cover that cannot be drawn: the same mark", 0.6 < tile < 0.97 and mark > 0.03,
               f"tile {tile:.2f}, mark {mark:.3f}")
        bar.send({**TRACK})
        time.sleep(1.5)
        shot = screen(f"{OUT}/look-cover.png")
        tile = measure(shot, offset_rect(origin, COVER), "colour", RAISED, "3%")
        record(s, "a good cover replaces the mark", tile < 0.2, f"tile {tile:.2f}")
        orange = "#c87828"
        for name, size in (("wide", (240, 96)), ("tall", (80, 200))):
            write_plain_picture(f"/tmp/{name}.png", *size, (0xc8, 0x78, 0x28))
            bar.send({**TRACK, "cover": f"/tmp/{name}.png"})
            time.sleep(1.5)
            shot = screen(f"{OUT}/look-{name}-cover.png")
            inside = measure(shot, offset_rect(origin, COVER), "colour", orange, "4%")
            corners = [measure(shot, offset_rect(origin, (COVER[0] + dx, COVER[1] + dy, 2, 2)), "colour", orange, "4%")
                       for dx, dy in ((0, 0), (46, 0), (0, 46), (46, 46))]
            outside = [measure(shot, offset_rect(origin, rect), "colour", orange, "4%")
                       for rect in ((COVER[0] - 8, COVER[1], 8, 48), (COVER[0] + 48, COVER[1], 8, 48),
                                    (COVER[0], COVER[1] - 6, 48, 6), (COVER[0], COVER[1] + 48, 48, 6))]
            record(s, f"a {name} picture fills the square, cut to it under the rounded corners",
                   inside > 0.95 and max(corners) == 0 and max(outside) == 0,
                   f"{size[0]} by {size[1]}: inside {inside:.3f}, corners {corners}, around {outside}")
            save_crop(shot, offset_rect(origin, (0, 0, 80, 64)), f"{OUT}/look-{name}-cover-crop.png")
        counts = []
        for number in (3, 8):
            bar.send({**TRACK, "workTitle": LONG_WORK, "trackNumber": number})
            time.sleep(1.5)
            counts.append(screen(f"{OUT}/look-long-work-{number}.png"))
        x, y, width, height = SOURCE
        name_change = differing(*counts, offset_rect(origin, (x, y, width - 45, height)))
        count_change = differing(*counts, offset_rect(origin, (x + width - 45, y, 45, height)))
        beyond = measure(counts[0], offset_rect(origin, (x + width, y, 10, height)), "background")
        record(s, "a long work name is cut and the track count stays at the end of its line",
               name_change == 0 and count_change > 5 and beyond == 1.0,
               f"another track number changes {count_change} pixels at the end and {name_change} before it, "
               f"background past the line {beyond:.2f}")
        save_crop(counts[0], offset_rect(origin, (0, 0, WIDTH, SHORT)), f"{OUT}/look-long-work-bar.png")
        bar.send({**HELLO, "accent": "oklch(72% 0.2 350)"})
        time.sleep(1)
        shot = screen(f"{OUT}/look-bad-accent.png")
        accent = measure(shot, offset_rect(origin, (*PLAY_FILL, 1, 1)), "colour", DEFAULT_ACCENT, "3%")
        record(s, "an accent that is not #rrggbb gives the default", accent == 1.0,
               pixel(shot, origin[0] + PLAY_FILL[0], origin[1] + PLAY_FILL[1]))
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def scenario_cost():
    s = "cost"
    desktop = Desktop(s, "mutter")
    bar = Bar(s, {"GPUI_X11_SCALE_FACTOR": "2", "DLA_MINIPLAYER_LOG": "info"})

    def new_title(name, captions):
        bar.send({"type": "captions", "on": captions})
        bar.send({**TRACK, "trackTitle": name})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        bar.send(line_message(1))

    try:
        start_playing(bar)
        ready, window = opened(s, bar)
        if not window:
            return
        size = wait_for_size(window, (WIDTH * 2, TALL * 2))
        record(s, "scale 2", size == (WIDTH * 2, TALL * 2), size)
        chosen = [line.split("] ")[-1] for line in bar.stderr_text().splitlines() if "Selected GPU adapter" in line]
        time.sleep(2)
        idle = cpu_over(bar, 20)
        new_title(LONG_TITLE, True)
        time.sleep(2.3)
        moving = cpu_over(bar, 8)
        new_title(LONG_TITLE + " (2)", True)
        time.sleep(0.2)
        cycle = cpu_over(bar, 30)
        new_title(LONG_TITLE + " (3)", False)
        time.sleep(2.3)
        moving_short = cpu_over(bar, 8)

        def playback(tick):
            bar.send({"type": "playback", "playing": True, "position": 42 + tick / 4, "duration": 180})
            if tick % 8 == 0:
                bar.send(line_message(tick // 8 % 2))

        new_title("Sample track 03", True)
        wait_for_size(window, (WIDTH * 2, TALL * 2))
        time.sleep(1)
        updates = cpu_over(bar, 20, playback)

        bar.send({"type": "line"})
        time.sleep(3)
        closed = cpu_over(bar, 15)
        bar.send(line_message(1))
        time.sleep(1)
        held = cpu_over(bar, 15)

        def every_two_seconds(tick):
            if tick % 8 == 0:
                bar.send(line_message(tick // 8 % 3))

        lines = cpu_over(bar, 20, every_two_seconds)

        def open_and_close(tick):
            if tick % 11 == 0:
                bar.send(line_message(tick // 11 % 2))
            elif tick % 11 == 1:
                bar.send({"type": "line"})

        bar.send({"type": "line"})
        time.sleep(3)
        cycling = cpu_over(bar, 27.5, open_and_close)
        note(s, "cpu at scale 2, software Vulkan, waveform shown",
             f"{' '.join(chosen)}; idle with a fitting title {idle:.1f} %; scrolling title with captions on: "
             f"{moving:.1f} % while it moves, {cycle:.1f} % over 30 s with its rests; while it moves with "
             f"captions off {moving_short:.1f} %; 4 playback messages a second and a new line every 2 s "
             f"{updates:.1f} %; RSS {rss(bar.process.pid)}")
        note(s, "cpu of the deck at scale 2",
             f"captions on, deck closed, idle {closed:.1f} %; deck open, idle {held:.1f} %; a new line every 2 s "
             f"{lines:.1f} %; worst case, the deck opening and closing every 2.75 s {cycling:.1f} %")
        record(s, "a scrolling title stays at 3 % of a core or less", moving <= 3.0 and cycle <= 3.0,
               f"{moving:.1f} % moving, {cycle:.1f} % with rests")
        record(s, "a deck at rest draws nothing: idle closed and open stays at 1 % of a core or less",
               closed <= 1.0 and held <= 1.0, f"closed {closed:.1f} %, open {held:.1f} %")
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def scenario_pictures():
    """The pictures for the owner's look, at scale 2, all text made up."""
    s = "pictures"
    os.makedirs(f"{OUT}/pictures", exist_ok=True)
    desktop = Desktop(s, "mutter")
    bar = Bar(s, {"GPUI_X11_SCALE_FACTOR": "2"})
    both = {"type": "line", "japanese": LINES[1][0], "english": LINES[1][2]}

    def take(name, wait=1.2):
        time.sleep(wait)
        origin = position(window)
        top, bottom = visible(origin, TALL, 2)
        shot = screen(f"{OUT}/pictures-{name}-screen.png")
        save_crop(shot, (origin[0] - 16, top - 16, WIDTH * 2 + 32, bottom - top + 1 + 32),
                  f"{OUT}/pictures/{name}.png")
        return bottom - top + 1

    try:
        start_playing(bar, track={**TRACK, "trackTitle": LONG_TITLE}, line=None)
        bar.send(both)
        ready, window = opened(s, bar)
        if not window:
            return
        bar.send({"type": "place", "x": 100, "y": 100})
        wait_for_size(window, (WIDTH * 2, TALL * 2))
        heights = {}
        heights["1"] = take("1-captions-on-long-title", 2.2)
        bar.send({**TRACK})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        bar.send({"type": "captions", "on": False})
        wait_for_size(window, (WIDTH * 2, SHORT * 2))
        heights["2"] = take("2-captions-off")
        bar.send({**TRACK, "cover": None})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": False, "position": 42, "duration": 180})
        heights["3"] = take("3-no-picture")
        bar.send({**TRACK})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        bar.send({"type": "captions", "on": True})
        wait_for_size(window, (WIDTH * 2, TALL * 2))
        heights["7"] = take("7-captions-on-deck-closed")
        bar.send(line_message(1))
        heights["8"] = take("8-open-one-row-each")
        bar.send(line_message(2))
        heights["9"] = take("9-open-two-rows-each")
        bar.send({**TRACK})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        bar.send(line_message(1))
        heights["4"] = take("4-romaji-on")
        bar.send(line_message(2))
        heights["5"] = take("5-long-lines-cut")
        bar.send({"type": "waveform"})
        bar.send(line_message(0))
        heights["6"] = take("6-no-waveform")
        bar.send({**TRACK, "workTitle": LONG_WORK})
        bar.send({"type": "waveform", "peaks": PEAKS})
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        bar.send(line_message(1))
        heights["10"] = take("10-long-work-name-count-kept")
        bar.send({"type": "playback", "playing": False, "position": 42, "duration": 180})
        heights["11"] = take("11-paused-with-a-line", 2.8)
        expected = {"1": 144, "2": SHORT, "3": SHORT, "7": SHORT, "8": ONE_EACH, "9": TWO_EACH,
                    "4": ONE_EACH, "5": TWO_EACH, "6": TWO_EACH, "10": ONE_EACH, "11": SHORT}
        record(s, "pictures taken, each bar as tall as its deck needs",
               len(os.listdir(f"{OUT}/pictures")) == 11 and heights == {key: value * 2 for key, value in expected.items()},
               f"{sorted(os.listdir(f'{OUT}/pictures'))}, heights {heights}")
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def offset_rect(origin, rect):
    return origin[0] + rect[0], origin[1] + rect[1], rect[2], rect[3]


def scenario_close():
    s = "close"
    desktop = Desktop(s, "mutter")
    bar = Bar(s)
    try:
        start_playing(bar)
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(1)
        click(offset(position(window), CLOSE))
        closed = bar.wait_for("command", name="close")
        code = bar.exit_code(5)
        record(s, "close press reported and the program ends", closed is not None and code == 0,
               f"{closed}, exit code {code}")
    finally:
        bar.stop()
        desktop.close()


def scenario_openbox():
    """Without a compositor the window is the bar: the deck opens and closes in one step."""
    s = "openbox"
    desktop = Desktop(s, "openbox")
    terminal = desktop.open_terminal()
    bar = Bar(s)
    try:
        start_playing(bar, line=None)
        ready, window = opened(s, bar)
        if not window:
            return
        record(s, "no compositor seen", "no compositor" in bar.stderr_text())
        ok, state = wait_for_state(window, ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_SKIP_TASKBAR"])
        record(s, "above and off the taskbar", ok, state)
        origin = position(window)
        size = wait_for_size(window, (WIDTH, SHORT))
        record(s, "opens at the given place, captions on and no line: the short bar",
               origin == (200, 300) and size == (WIDTH, SHORT), f"{size} at {origin}")
        extents = run("xprop", "-id", window, "_NET_FRAME_EXTENTS").stdout.strip()
        record(s, "no frame", "not found" in extents or "= 0, 0, 0, 0" in extents, extents)
        bar.send(line_message(1))
        size = wait_for_size(window, (WIDTH, ONE_EACH))
        record(s, "a line opens the deck in one step to its rows' height, the top edge kept",
               size == (WIDTH, ONE_EACH) and position(window) == (200, 300), f"{size} at {position(window)}")
        time.sleep(1.5)
        shot = screen(f"{OUT}/openbox-start.png")
        drawn = measure(shot, bar_rect(origin, ONE_EACH), "background")
        ink = measure(shot, offset_rect(origin, (DECK[0], DECK_TEXT_TOP, DECK[2], ONE_EACH - DECK_TEXT_TOP)), "ink")
        record(s, "bar drawn with its line", drawn > 0.5 and ink > 0.01, f"{drawn:.2f}, text {ink:.3f}")
        corner = pixel(shot, origin[0], origin[1])
        record(s, "square corners without a compositor", corner == "srgb(21,23,29)", corner)
        save_crop(shot, bar_rect(origin, ONE_EACH), f"{OUT}/openbox-bar.png")
        if terminal:
            desktop.focus_terminal()
            before = run("xdotool", "getwindowfocus").stdout.strip()
            click(offset(origin, PLAY))
            pressed = bar.wait_for("command", name="playPause")
            time.sleep(0.5)
            after = run("xdotool", "getwindowfocus").stdout.strip()
            record(s, "click leaves the keyboard where it was", pressed is not None and before == after,
                   f"before {before}, after {after}")
        bar.drain()
        drag(offset(origin, BODY), (200, 120))
        moved = bar.wait_for("moved", timeout=4)
        after = position(window)
        expected = short_place(after, height=ONE_EACH)
        record(s, "drag reports the short bar's place", moved is not None
               and (moved["x"], moved["y"]) == expected, f"{moved} for the bar at {after}")
        bar.drain()
        bar.send({"type": "line"})
        time.sleep(2.7)
        size = window_size(window)
        moved = [m for m in bar.drain() if m.get("type") == "moved"]
        record(s, "2 s after a bare line the deck is closed, in the lower half the bottom edge kept",
               size == (WIDTH, SHORT) and position(window) == expected and not moved,
               f"{size} at {position(window)}, moved {moved}")
        bar.send(line_message(1))
        opened_to = wait_for_size(window, (WIDTH, ONE_EACH))
        bar.send({"type": "playback", "playing": False, "position": 42, "duration": 180})
        time.sleep(2.7)
        size, at = window_size(window), position(window)
        bar.send({"type": "playback", "playing": True, "position": 42, "duration": 180})
        again = wait_for_size(window, (WIDTH, ONE_EACH))
        moved = [m for m in bar.drain() if m.get("type") == "moved"]
        record(s, "a pause closes the deck with its line, playing again opens it",
               opened_to == again == (WIDTH, ONE_EACH) and size == (WIDTH, SHORT) and at == expected and not moved,
               f"{opened_to}, paused {size} at {at}, playing {again}, moved {moved}")
        bar.close_stdin()
        record(s, "ends when stdin ends", bar.exit_code(5) == 0)
    finally:
        bar.stop()
        desktop.close()


def scenario_nowm():
    s = "nowm"
    bar = Bar(s)
    try:
        start_playing(bar)
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(1.5)
        origin = position(window)
        size = window_size(window)
        record(s, "opens at the given place, the window as tall as the bar with its line",
               origin == (200, 300) and size == (WIDTH, ONE_EACH), f"{size} at {origin}")
        shot = screen(f"{OUT}/nowm-start.png")
        drawn = measure(shot, bar_rect(origin, ONE_EACH), "background")
        record(s, "bar drawn", drawn > 0.5, f"{drawn:.2f}")
        bar.close_stdin()
        record(s, "ends when stdin ends", bar.exit_code(5) == 0)
    finally:
        bar.stop()


def scenario_opengl():
    s = "opengl"
    desktop = Desktop(s, "mutter")
    bar = Bar(s, {**NO_VULKAN, "DLA_MINIPLAYER_LOG": "info"})
    try:
        start_playing(bar)
        ready, window = opened(s, bar)
        if not window:
            return
        time.sleep(2)
        origin = position(window)
        shot = screen(f"{OUT}/opengl-start.png")
        drawn = measure(shot, bar_rect(origin, ONE_EACH), "background")
        chosen = [line for line in bar.stderr_text().splitlines() if "Selected GPU" in line]
        record(s, "software GL draws", drawn > 0.5,
               f"bar background on {drawn:.2f} of the bar; {' | '.join(chosen)}")
        save_crop(shot, bar_rect(origin, ONE_EACH), f"{OUT}/opengl-bar.png")
        note(s, "cpu and memory", cpu_use(bar, True))
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


def scenario_nographics():
    s = "nographics"
    bar = Bar(s, {**NO_VULKAN, "__EGL_VENDOR_LIBRARY_FILENAMES": "/nonexistent/egl.json"})
    try:
        start_playing(bar)
        code = bar.exit_code(30)
        ready = [m for m in bar.seen if m.get("type") == "ready"]
        record(s, "exits with code 3 when nothing can draw", code == 3 and not ready,
               f"exit code {code}; {bar.stderr_text().strip().splitlines()[-1:]}")
    finally:
        bar.stop()


def scenario_protocol():
    s = "protocol"
    for asked in (1, 99):
        bar = Bar(f"{s}-{asked}")
        try:
            bar.send({**HELLO, "protocol": asked})
            answer = bar.wait_for("unsupported", timeout=10)
            code = bar.exit_code(10)
            record(s, f"protocol {asked} is refused", answer == {"type": "unsupported", "protocol": 2}
                   and code == 2 and not [m for m in bar.seen if m.get("type") == "ready"],
                   f"{answer}, exit code {code}")
        finally:
            bar.stop()
    version = run(PROGRAM, "--version").stdout.strip()
    record(s, "version", version.startswith("dla-miniplayer "), version)


def scenario_rootx():
    s = "rootx"
    display = os.environ["DISPLAY"]
    os.environ["DISPLAY"] = ":98"
    try:
        note(s, "a root X server takes this user's shared memory", shared_memory_works())
        for setting, environment in (("vulkan", {}), ("opengl", NO_VULKAN)):
            bar = Bar(f"{s}-{setting}", {**environment, "DLA_MINIPLAYER_LOG": "info"})
            try:
                start_playing(bar)
                ready, window = opened(s, bar)
                if not window:
                    continue
                time.sleep(2)
                origin = position(window)
                drawn = measure(screen(f"{OUT}/rootx-{setting}.png"), bar_rect(origin, ONE_EACH), "background")
                chosen = [line.split("] ")[-1] for line in bar.stderr_text().splitlines()
                          if "Selected GPU adapter" in line]
                shm_errors = bar.stderr_text().count("Failed to attach to x11 shm")
                note(s, f"{setting} on a root X server",
                     f"bar background on {drawn:.2f}; {' '.join(chosen)}; {shm_errors} shm errors")
                bar.close_stdin()
                bar.exit_code(5)
            finally:
                bar.stop()
    finally:
        os.environ["DISPLAY"] = display


def scenario_nofont():
    s = "nofont"
    desktop = Desktop(s, "mutter")
    bar = Bar(s)
    try:
        start_playing(bar)
        ready, window = opened(s, bar)
        if not window:
            return
        record(s, "no Japanese font reported", ready.get("japaneseFont") is False
               and "no Japanese font" in bar.stderr_text(), ready)
        time.sleep(1.5)
        origin = position(window)
        shot = screen(f"{OUT}/nofont-start.png")
        ink = measure(shot, offset_rect(origin, DECK), "ink")
        rows = ink_height(shot, offset_rect(origin, DECK))
        title = measure(shot, offset_rect(origin, TITLE), "ink")
        record(s, "romaji and English rows drawn, the title kept", ink > 0.01 and 20 < rows < 45
               and title > 0.01, f"{ink:.3f} bright, {rows} px high, title {title:.3f}")
        extent = visible(origin, TALL)
        record(s, "the deck opens to the two rows it shows", bar_height(extent) == SHORT + 13 + 15 + 2 + 16,
               f"bar from {extent[0]} to {extent[1]}")
        save_crop(shot, bar_rect(origin, SHORT + 46), f"{OUT}/nofont-bar.png")
        bar.close_stdin()
        bar.exit_code(5)
    finally:
        bar.stop()
        desktop.close()


SCENARIOS = {
    "main": scenario_main,
    "captions": scenario_captions,
    "reopen": scenario_reopen,
    "deck": scenario_deck,
    "marquee": scenario_marquee,
    "look": scenario_look,
    "cost": scenario_cost,
    "pictures": scenario_pictures,
    "close": scenario_close,
    "openbox": scenario_openbox,
    "nowm": scenario_nowm,
    "opengl": scenario_opengl,
    "nographics": scenario_nographics,
    "protocol": scenario_protocol,
    "rootx": scenario_rootx,
    "nofont": scenario_nofont,
}


def summary():
    stored = json.load(open(RESULTS)) if os.path.exists(RESULTS) else []
    passed = sum(1 for result in stored if result["ok"] is True)
    failed = [result for result in stored if result["ok"] is False]
    print(f"{passed} passed, {len(failed)} failed")
    for result in failed:
        print(f"  FAIL {result['scenario']}: {result['check']} {result['detail']}")
    return 1 if failed else 0


def main(arguments):
    if arguments == ["--summary"]:
        return summary()
    write_cover("/tmp/cover.png")
    for name in arguments:
        print(f"--- {name}", flush=True)
        try:
            SCENARIOS[name]()
        except Exception as error:  # a broken scenario is a failed check, the others still run
            record(name, "scenario ran", False, repr(error))
    stored = json.load(open(RESULTS)) if os.path.exists(RESULTS) else []
    with open(RESULTS, "w") as file:
        json.dump(stored + results, file, ensure_ascii=False, indent=1)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
