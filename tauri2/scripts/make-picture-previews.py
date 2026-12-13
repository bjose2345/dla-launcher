#!/usr/bin/env python3
"""Makes the preview pictures of the Display tab's Picture cards (ADR 0086).

Each preview is what the bundled gamescope really draws: a small source
picture is shown in a bare window inside a gamescope without a window of its
own (the headless backend), once for each card with the filter, effect file
and variables the launcher passes for it, and the enlarged picture gamescope
composes is read back and cut to the card's size.

Run by hand, not at package time. It needs the sidecars that
scripts/build-gamescope.sh builds, a graphics driver with Vulkan, Xwayland,
xprop (x11-utils), Python 3 with Tk and Pillow, and no other gamescope running:
gamescope writes the capture to /tmp/gamescope.png.

    make-picture-previews.py [CARD ...]           writes shared/ui/src/assets/picture/*.webp,
                                                  all of them or only the cards named
    make-picture-previews.py --sources BANNER     cuts the two source pictures again

The source pictures were cut from the launcher's Patreon banner, which is not
in the repository. Keep CARDS in step with crates/dla-launch/src/lib.rs and
looks.rs.
"""
import os
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image

TAURI2 = Path(__file__).resolve().parent.parent
BINARIES = TAURI2 / "src-tauri" / "binaries"
TARGET = "x86_64-unknown-linux-gnu"
EFFECTS = TAURI2 / "crates" / "dla-launch" / "effects"
PICTURES = TAURI2.parent / "shared" / "ui" / "src" / "assets" / "picture"
CAPTURE = Path("/tmp/gamescope.png")

# The part of the banner a preview shows, and the source pixels kept around
# it: gamescope's own filters leave the last row and column of its picture
# black, and an edge-aware filter needs real neighbours at the edge.
BANNER_BOX = (548, 150, 812, 348)
MARGIN = 5

# A preview is 288x216 pixels and is shown at half that size, so a screen of
# twice the density shows it pixel for pixel and an ordinary one halves it
# evenly. WHOLE is enlarged four times, which keeps one dark line for every
# game row. UNEVEN is enlarged 3.6 times: only where the enlargement is not a
# whole number do "Sharp" and "Sharp, even pixels" differ.
SIZE = (288, 216)
WHOLE = ("source-whole.png", (72, 54), 4.0)
UNEVEN = ("source-uneven.png", (80, 60), 3.6)

# Hard pixels stay small without loss. A smooth picture does not, and is
# saved at a quality where the loss does not show at the size of a card.
LOSSLESS_LIMIT = 24_000

LOOK = {"GAMESCOPE_RESHADE_OUTPUT_SIZE": "1", "GAMESCOPE_RESHADE_DEFINES": "DLA_STRENGTH=1.0"}

# name, source, shown with its margin, gamescope arguments, variables
CARDS = [
    ("sharp", UNEVEN, True, ["-F", "nearest"], {}),
    ("even", UNEVEN, True, ["-F", "pixel"], {}),
    ("smooth", WHOLE, True, ["-F", "linear"], {}),
    ("fsr", WHOLE, False, ["-F", "fsr", "--sharpness", "5"], {}),
    ("nis", WHOLE, False, ["-F", "nis", "--sharpness", "5"], {}),
    ("tv", WHOLE, False, ["-F", "nearest", "--reshade-effect", "dla-crt-light.fx"], LOOK),
    ("scanlines", WHOLE, False, ["-F", "nearest", "--reshade-effect", "dla-scanlines.fx"], LOOK),
    ("rounded", WHOLE, False, ["-F", "nearest", "--reshade-effect", "dla-xbr.fx"],
     {"GAMESCOPE_RESHADE_OUTPUT_SIZE": "1"}),
    ("lines", WHOLE, True, ["-F", "linear", "--reshade-effect", "dla-lines.fx"],
     {"GAMESCOPE_RESHADE_DEFINES": "DLA_STRENGTH=1.0"}),
]


def cut_sources(banner):
    picture = Image.open(banner).convert("RGB")
    left, top, right, bottom = BANNER_BOX
    for name, (width, height), _ in (WHOLE, UNEVEN):
        step = (right - left) / width
        box = (left - MARGIN * step, top - MARGIN * step, right + MARGIN * step, bottom + MARGIN * step)
        size = (width + 2 * MARGIN, height + 2 * MARGIN)
        picture.resize(size, Image.LANCZOS, box=box).save(PICTURES / "source" / name)
        print(f"wrote source/{name} {size[0]}x{size[1]}")


def show(picture, capture):
    """Runs inside gamescope: the picture in a bare window, then the capture."""
    import tkinter

    window = tkinter.Tk()
    image = tkinter.PhotoImage(file=picture)
    window.geometry(f"{image.width()}x{image.height()}+0+0")
    tkinter.Label(window, image=image, borderwidth=0, highlightthickness=0).pack()

    def ask():
        # Kind 3 is the composed output at its own size; gamescope's control
        # program cannot name the kind.
        subprocess.run(["xprop", "-root", "-f", "GAMESCOPECTRL_DEBUG_REQUEST_SCREENSHOT", "32c",
                        "-set", "GAMESCOPECTRL_DEBUG_REQUEST_SCREENSHOT", "3"], check=True)
        window.after(200, wait, time.monotonic() + 10)

    def wait(deadline):
        if CAPTURE.is_file() and CAPTURE.stat().st_size > 0:
            time.sleep(0.5)
            shutil.move(CAPTURE, capture)
            window.destroy()
        elif time.monotonic() > deadline:
            window.destroy()
        else:
            window.after(200, wait, deadline)

    window.after(3000, ask)
    window.mainloop()


def quiet_crash():
    # gamescope can abort while it shuts down; a core limit of one byte keeps
    # the system's crash reporter out of it.
    resource.setrlimit(resource.RLIMIT_CORE, (1, 1))


def compose(work, shown, size, arguments, variables):
    capture = work / "capture.png"
    capture.unlink(missing_ok=True)
    CAPTURE.unlink(missing_ok=True)
    runtime = work / "runtime"
    runtime.mkdir(mode=0o700, exist_ok=True)
    environment = {name: value for name, value in os.environ.items() if name != "WAYLAND_DISPLAY"}
    environment.update(
        XDG_RUNTIME_DIR=str(runtime),
        DISABLE_GAMESCOPE_WSI="1",
        GAMESCOPE_REAPER=str(BINARIES / f"dla-gamescopereaper-{TARGET}"),
        GAMESCOPE_RESHADE_DIR=str(work / "effects"),
        **variables,
    )
    command = [str(BINARIES / f"dla-gamescope-{TARGET}"), "--backend", "headless",
               "-W", str(size[0]), "-H", str(size[1]), "-S", "fit", *arguments,
               "--", sys.executable, __file__, "--show", str(shown), str(capture)]
    with open(work / "gamescope.log", "w") as log:
        gamescope = subprocess.Popen(command, env=environment, stdout=log, stderr=log,
                                     start_new_session=True, preexec_fn=quiet_crash)
        try:
            gamescope.wait(timeout=40)
        except subprocess.TimeoutExpired:
            pass
        finally:
            try:
                os.killpg(gamescope.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            gamescope.wait()
    if not capture.is_file():
        sys.exit(f"gamescope composed nothing; see {work / 'gamescope.log'}")
    return Image.open(capture).convert("RGB")


def black(picture):
    return picture.getextrema() == ((0, 0), (0, 0), (0, 0))


def preview(work, card):
    name, (source, (width, height), times), with_margin, arguments, variables = card
    picture = Image.open(PICTURES / "source" / source).convert("RGB")
    assert picture.size == (width + 2 * MARGIN, height + 2 * MARGIN), source
    if not with_margin:
        picture = picture.crop((MARGIN, MARGIN, MARGIN + width, MARGIN + height))
    shown = work / "shown.png"
    picture.save(shown)
    size = (round(picture.width * times), round(picture.height * times))
    composed = compose(work, shown, size, arguments, variables)
    if composed.size != size:
        sys.exit(f"{name}: gamescope composed {composed.size}, not {size}")
    if not with_margin:
        return composed
    # gamescope's own filters draw the picture one pixel up and to the left
    # and leave the last row and column black.
    moved = 1 if black(composed.crop((size[0] - 1, 0, size[0], size[1]))) else 0
    edge = round(MARGIN * times) - moved
    return composed.crop((edge, edge, edge + SIZE[0], edge + SIZE[1]))


def main():
    if sys.argv[1:2] == ["--show"]:
        return show(sys.argv[2], Path(sys.argv[3]))
    if sys.argv[1:2] == ["--sources"]:
        return cut_sources(sys.argv[2])
    with tempfile.TemporaryDirectory(prefix="dla-picture-previews-") as folder:
        work = Path(folder)
        (work / "effects").mkdir()
        (work / "effects" / "Shaders").symlink_to(EFFECTS)
        total = 0
        wanted = [card for card in CARDS if not sys.argv[1:] or card[0] in sys.argv[1:]]
        for card in wanted:
            picture = preview(work, card)
            if picture.size != SIZE:
                sys.exit(f"{card[0]}: the preview is {picture.size}, not {SIZE}")
            if any(black(picture.crop(box)) for box in ((0, 0, SIZE[0], 1), (0, SIZE[1] - 1, SIZE[0], SIZE[1]),
                                                        (0, 0, 1, SIZE[1]), (SIZE[0] - 1, 0, SIZE[0], SIZE[1]))):
                sys.exit(f"{card[0]}: the preview has a black edge")
            file = PICTURES / f"{card[0]}.webp"
            picture.save(file, "WEBP", lossless=True, quality=100, method=6)
            if file.stat().st_size > LOSSLESS_LIMIT:
                picture.save(file, "WEBP", quality=92, method=6)
            total += file.stat().st_size
            print(f"wrote {file.name} {file.stat().st_size} bytes")
        print(f"{len(wanted)} previews, {total} bytes")


if __name__ == "__main__":
    main()
