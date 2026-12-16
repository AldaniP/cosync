#!/usr/bin/env python3
"""Generates the CoSync app icon for macOS and Android.

The icon is drawn here rather than kept as an opaque binary, so it can be
changed by editing a few numbers and regenerating it.

The design: a rounded square with a teal-to-indigo gradient and a white,
two-armed sync ring. The ring is a closed loop with two arrowheads, which
reads as "the same thing on both devices" and stays legible at 16 px.

Outputs (all committed, so a build does not need Python or Pillow):

  crates/cosync-macos/Resources/AppIcon.icns
  android/app/src/main/res/mipmap-*/ic_launcher.png
  android/app/src/main/res/mipmap-*/ic_launcher_round.png
  android/app/src/main/res/mipmap-*/ic_launcher_foreground.png

Usage: python3 scripts/make-icons.py
"""

from __future__ import annotations

import math
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent

# Colours: a cool gradient that stays readable on both light and dark shells.
TOP = (13, 181, 166)  # teal
BOTTOM = (59, 91, 219)  # indigo
WHITE = (255, 255, 255, 255)

# The design is laid out on a 1024 px grid and rendered supersampled.
GRID = 1024
SUPERSAMPLE = 4

# Rounded square.
CORNER_RADIUS = 230

# Sync ring.
RING_CENTER = GRID / 2
RING_RADIUS = 300
RING_WIDTH = 118

# The two arcs. Pillow measures angles clockwise from east, in degrees.
TOP_ARC = (188, 348)
BOTTOM_ARC = (8, 168)

# Arrowheads.
ARROW_LENGTH = 170
ARROW_HALF_WIDTH = 130


def gradient(size: int) -> Image.Image:
    """A vertical teal-to-indigo gradient."""
    image = Image.new("RGBA", (size, size))
    draw = ImageDraw.Draw(image)
    for y in range(size):
        t = y / (size - 1)
        color = tuple(
            round(TOP[i] + (BOTTOM[i] - TOP[i]) * t) for i in range(3)
        ) + (255,)
        draw.line([(0, y), (size, y)], fill=color)
    return image


def rounded_square_mask(size: int, radius_scale: float = 1.0) -> Image.Image:
    """The mask of the rounded square background."""
    mask = Image.new("L", (size, size), 0)
    draw = ImageDraw.Draw(mask)
    scale = size / GRID
    draw.rounded_rectangle(
        [0, 0, size - 1, size - 1],
        radius=CORNER_RADIUS * scale * radius_scale,
        fill=255,
    )
    return mask


def circle_mask(size: int) -> Image.Image:
    """The mask of a circular background, for the Android round icon."""
    mask = Image.new("L", (size, size), 0)
    draw = ImageDraw.Draw(mask)
    draw.ellipse([0, 0, size - 1, size - 1], fill=255)
    return mask


def arrowhead(
    draw: ImageDraw.ImageDraw,
    angle_deg: float,
    radius: float,
    center: float,
    scale: float,
) -> None:
    """Draws an arrowhead at the end of an arc.

    The arc runs clockwise, so the tangent at angle `a` is
    `(-sin a, cos a)` in screen coordinates, where y points down.
    """
    a = math.radians(angle_deg)
    tip_x = center + radius * math.cos(a)
    tip_y = center + radius * math.sin(a)

    tangent = (-math.sin(a), math.cos(a))
    normal = (math.cos(a), math.sin(a))

    length = ARROW_LENGTH * scale
    half = ARROW_HALF_WIDTH * scale

    points = [
        (tip_x + tangent[0] * length, tip_y + tangent[1] * length),
        (tip_x + normal[0] * half, tip_y + normal[1] * half),
        (tip_x - normal[0] * half, tip_y - normal[1] * half),
    ]
    draw.polygon(points, fill=WHITE)


def ring(size: int, center: float, radius: float, width: float, scale: float) -> Image.Image:
    """The white sync ring with its two arrowheads."""
    layer = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(layer)

    bbox = [
        center - radius,
        center - radius,
        center + radius,
        center + radius,
    ]
    stroke = max(width, scale * 10)

    for start, end in (TOP_ARC, BOTTOM_ARC):
        draw.arc(bbox, start=start, end=end, fill=WHITE, width=int(stroke))

        # Rounded caps at both ends.
        for angle in (start, end):
            a = math.radians(angle)
            x = center + radius * math.cos(a)
            y = center + radius * math.sin(a)
            draw.ellipse(
                [x - stroke / 2, y - stroke / 2, x + stroke / 2, y + stroke / 2],
                fill=WHITE,
            )

        arrowhead(draw, end, radius, center, scale)

    return layer


def render_full(size: int, shape: str) -> Image.Image:
    """The complete icon: background plus ring."""
    big = size * SUPERSAMPLE
    scale = big / GRID

    background = gradient(big)
    mask = rounded_square_mask(big) if shape == "square" else circle_mask(big)

    icon = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    icon.paste(background, (0, 0), mask)

    # A hairline inner highlight, so the icon does not look flat.
    if shape == "square":
        border = ImageDraw.Draw(icon)
        border.rounded_rectangle(
            [scale, scale, big - scale, big - scale],
            radius=(CORNER_RADIUS - 2) * scale,
            outline=(255, 255, 255, 46),
            width=max(1, int(3 * scale)),
        )

    icon.alpha_composite(
        ring(
            big,
            RING_CENTER * scale,
            RING_RADIUS * scale,
            RING_WIDTH * scale,
            scale,
        )
    )

    return icon.resize((size, size), Image.LANCZOS)


def render_notification(size: int) -> Image.Image:
    """The status bar icon: the ring alone, white on transparent.

    Android shows a small icon as a silhouette, so it has to be a mask:
    everything that is not transparent is painted in the system's colour.
    """
    big = size * SUPERSAMPLE
    scale = big / GRID

    icon = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    icon.alpha_composite(
        ring(
            big,
            RING_CENTER * scale,
            RING_RADIUS * 0.85 * scale,
            RING_WIDTH * 0.9 * scale,
            scale,
        )
    )

    return icon.resize((size, size), Image.LANCZOS)


def render_foreground(size: int) -> Image.Image:
    """The Android adaptive foreground: the ring alone, inside the safe zone.

    An adaptive icon may be masked to any shape, so only the middle 66 % of
    the canvas is guaranteed to be visible. The ring is scaled to fit.
    """
    big = size * SUPERSAMPLE
    scale = big / GRID

    icon = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    icon.alpha_composite(
        ring(
            big,
            RING_CENTER * scale,
            RING_RADIUS * 0.68 * scale,
            RING_WIDTH * 0.8 * scale,
            scale,
        )
    )

    return icon.resize((size, size), Image.LANCZOS)


def save(image: Image.Image, path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    image.save(path, "PNG", optimize=True)
    print(f"  {path.relative_to(ROOT)}  ({path.stat().st_size // 1024} KB)")


def main() -> int:
    print("== macOS ==")
    resources = ROOT / "crates/cosync-macos/Resources"
    master = render_full(1024, "square")

    iconset = Path(tempfile.mkdtemp()) / "AppIcon.iconset"
    iconset.mkdir(parents=True)
    for points in (16, 32, 128, 256, 512):
        for suffix, factor in (("", 1), ("@2x", 2)):
            size = points * factor
            image = master.resize((size, size), Image.LANCZOS)
            image.save(iconset / f"icon_{points}x{points}{suffix}.png", "PNG")

    resources.mkdir(parents=True, exist_ok=True)
    icns = resources / "AppIcon.icns"
    subprocess.run(
        ["iconutil", "-c", "icns", str(iconset), "-o", str(icns)], check=True
    )
    shutil.rmtree(iconset.parent, ignore_errors=True)
    print(f"  {icns.relative_to(ROOT)}  ({icns.stat().st_size // 1024} KB)")

    print("== Android ==")
    res = ROOT / "android/app/src/main/res"

    # Legacy launcher icons, one per density.
    densities = {
        "mdpi": 48,
        "hdpi": 72,
        "xhdpi": 96,
        "xxhdpi": 144,
        "xxxhdpi": 192,
    }
    for density, size in densities.items():
        save(render_full(size, "square"), res / f"mipmap-{density}/ic_launcher.png")
        save(render_full(size, "round"), res / f"mipmap-{density}/ic_launcher_round.png")

    # Adaptive foreground, which is 108 dp, so larger than the legacy icon.
    foreground = {
        "mdpi": 108,
        "hdpi": 162,
        "xhdpi": 216,
        "xxhdpi": 324,
        "xxxhdpi": 432,
    }
    for density, size in foreground.items():
        save(render_foreground(size), res / f"mipmap-{density}/ic_launcher_foreground.png")

    # The status bar icon, which Android paints as a silhouette.
    status_bar = {
        "mdpi": 24,
        "hdpi": 36,
        "xhdpi": 48,
        "xxhdpi": 72,
        "xxxhdpi": 96,
    }
    for density, size in status_bar.items():
        save(render_notification(size), res / f"drawable-{density}/ic_cosync.png")

    return 0


if __name__ == "__main__":
    sys.exit(main())
