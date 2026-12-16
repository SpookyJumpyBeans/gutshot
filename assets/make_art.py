"""Generates the Gutshot pixel-art banner and logo.

Everything is drawn on a small pixel grid and scaled up with nearest-neighbour
sampling, so edges stay crisp. Run from the repository root:

    python assets/make_art.py
"""

from pathlib import Path

import numpy as np
from PIL import Image

OUT = Path(__file__).parent


def hexc(h):
    h = h.lstrip("#")
    return np.array([int(h[i : i + 2], 16) for i in (0, 2, 4)], dtype=np.float64)


NAVY_TOP = hexc("#050f1c")
NAVY = hexc("#0b1a2b")
DEEP_TEAL = hexc("#0d2a33")
MINT = hexc("#9ce8cb")
GLOW = hexc("#2ee6b0")
CYAN = hexc("#4de3ff")
GOLD = hexc("#ffd166")
RED = hexc("#e04848")
INK = hexc("#1b2433")
CREAM = hexc("#f6f1dc")
CARD_EDGE = hexc("#bdb592")
SHADOW = hexc("#03101a")
DEPTH = hexc("#0a3b3a")
FELT = hexc("#0e4d43")
FELT_DARK = hexc("#0a3832")
WOOD = hexc("#4a2e1b")
WOOD_HI = hexc("#7d5130")

BAYER = np.array([[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]]) / 16.0

# 5x7 bitmap font (only the glyphs we need).
FONT = {
    "A": ["01110", "10001", "10001", "11111", "10001", "10001", "10001"],
    "G": ["01111", "10000", "10000", "10011", "10001", "10001", "01111"],
    "H": ["10001", "10001", "10001", "11111", "10001", "10001", "10001"],
    "I": ["11111", "00100", "00100", "00100", "00100", "00100", "11111"],
    "L": ["10000", "10000", "10000", "10000", "10000", "10000", "11111"],
    "N": ["10001", "11001", "10101", "10011", "10001", "10001", "10001"],
    "O": ["01110", "10001", "10001", "10001", "10001", "10001", "01110"],
    "S": ["01111", "10000", "10000", "01110", "00001", "00001", "11110"],
    "T": ["11111", "00100", "00100", "00100", "00100", "00100", "00100"],
    "U": ["10001", "10001", "10001", "10001", "10001", "10001", "01110"],
    "7": ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
    ".": ["00000", "00000", "00000", "00000", "00000", "01100", "01100"],
    " ": ["00000"] * 7,
}

# Chunky display font for the wordmark: 6 wide, 7 tall, thick strokes.
BIG = {
    "G": ["011110", "110011", "110000", "110111", "110011", "110011", "011111"],
    "U": ["110011", "110011", "110011", "110011", "110011", "110011", "011110"],
    "T": ["111111", "111111", "001100", "001100", "001100", "001100", "001100"],
    "S": ["011111", "110000", "110000", "011110", "000011", "000011", "111110"],
    "H": ["110011", "110011", "110011", "111111", "110011", "110011", "110011"],
    "O": ["011110", "110011", "110011", "110011", "110011", "110011", "011110"],
}

SMALL = {  # 3x5 card-corner ranks
    "5": ["111", "100", "111", "001", "110"],
    "6": ["011", "100", "111", "101", "111"],
    "7": ["111", "001", "010", "010", "010"],
    "8": ["111", "101", "111", "101", "111"],
    "9": ["111", "101", "111", "001", "110"],
}

SUITS = {
    "s": ["00100", "01110", "11111", "11111", "00100"],
    "h": ["01010", "11111", "11111", "01110", "00100"],
    "c": ["01110", "01110", "11111", "11111", "00100"],
    "d": ["00100", "01110", "11111", "01110", "00100"],
}


class Canvas:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.px = np.zeros((h, w, 3))

    def set(self, x, y, c, alpha=1.0):
        if 0 <= x < self.w and 0 <= y < self.h:
            self.px[y, x] = self.px[y, x] * (1 - alpha) + c * alpha

    def rect(self, x, y, w, h, c, alpha=1.0):
        for yy in range(y, y + h):
            for xx in range(x, x + w):
                self.set(xx, yy, c, alpha)

    def bitmap(self, rows, x, y, c, scale=1, alpha=1.0):
        for ry, row in enumerate(rows):
            for rx, bit in enumerate(row):
                if bit == "1":
                    self.rect(x + rx * scale, y + ry * scale, scale, scale, c, alpha)

    def gradient(self, stops):
        """Vertical gradient through `stops`, ordered-dithered between bands."""
        n = len(stops) - 1
        for y in range(self.h):
            t = y / (self.h - 1) * n
            i = min(int(t), n - 1)
            f = t - i
            for x in range(self.w):
                pick = stops[i + 1] if f > BAYER[y % 4, x % 4] else stops[i]
                self.px[y, x] = pick

    def save(self, path, scale):
        img = Image.fromarray(self.px.clip(0, 255).astype(np.uint8), "RGB")
        img = img.resize((self.w * scale, self.h * scale), Image.NEAREST)
        img.save(path, optimize=True)


def text(cv, s, x, y, c, scale=1, tracking=1, shadow=None):
    for ch in s:
        if shadow is not None:
            cv.bitmap(FONT[ch], x + scale, y + scale, shadow, scale)
        cv.bitmap(FONT[ch], x, y, c, scale)
        x += (5 + tracking) * scale


def wordmark(cv, s, x, y, scale):
    """Chunky letters: dark extrusion, then a cream-to-mint banded fill."""
    bands = [hexc(c) for c in ("#fffbe6", "#eefbd8", "#c4f7d9", "#86f0c6", "#45e6b2", "#25d3a1", "#1bb98e")]
    rows_px = 7 * scale
    for depth, col in ((3, SHADOW), (2, DEPTH), (1, DEPTH)):
        cx = x
        for ch in s:
            cv.bitmap(BIG[ch], cx + depth, y + depth, col, scale)
            cx += 7 * scale
    cx = x
    for ch in s:
        for ry, row in enumerate(BIG[ch]):
            for rx, bit in enumerate(row):
                if bit != "1":
                    continue
                for dy in range(scale):
                    py = ry * scale + dy
                    band = bands[min(len(bands) - 1, py * len(bands) // rows_px)]
                    for dx in range(scale):
                        cv.set(cx + rx * scale + dx, y + py, band)
        cx += 7 * scale


def rays(cv, sx, sy, beams, color, strength):
    for y in range(cv.h):
        for x in range(cv.w):
            ang = np.degrees(np.arctan2(x - sx, y - sy))
            for a0, a1 in beams:
                if a0 <= ang <= a1:
                    fade = max(0.0, 1 - (y - sy) / (cv.h * 1.1))
                    cv.set(x, y, color, strength * fade)


def sparkles(cv, rng, n, avoid):
    placed = 0
    while placed < n:
        x, y = int(rng.integers(2, cv.w - 2)), int(rng.integers(2, cv.h // 2 + 10))
        if any(ax <= x <= ax + aw and ay <= y <= ay + ah for ax, ay, aw, ah in avoid):
            continue
        if rng.random() < 0.3:
            for dx, dy in ((0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)):
                cv.set(x + dx, y + dy, MINT, 0.55 if (dx or dy) else 0.9)
        else:
            cv.set(x, y, MINT, 0.6)
        placed += 1


def card(cv, x, y, rank, suit, w=22, h=31):
    color = RED if suit in "hd" else INK
    # Drop shadow, edge, face; corners left open for a rounded look.
    cv.rect(x + 2, y + 2, w, h, SHADOW, 0.6)
    cv.rect(x, y, w, h, CARD_EDGE)
    cv.rect(x + 1, y + 1, w - 2, h - 2, CREAM)
    cv.bitmap(SMALL[rank], x + 2, y + 2, color)
    cv.bitmap(SUITS[suit], x + 2, y + 8, color)
    cv.bitmap(SUITS[suit], x + w // 2 - 4, y + h // 2 - 3, color, scale=2)


def ghost_slot(cv, x, y, w=22, h=31, seven=True):
    """The missing card: a glowing dashed outline with a faint 7."""
    for r in range(6, 0, -1):
        cv.rect(x - r, y - r, w + 2 * r, h + 2 * r, GLOW, 0.035)
    for i in range(w):
        if (i // 2) % 2 == 0:
            cv.set(x + i, y, GLOW)
            cv.set(x + i, y + h - 1, GLOW)
    for j in range(h):
        if (j // 2) % 2 == 0:
            cv.set(x, y + j, GLOW)
            cv.set(x + w - 1, y + j, GLOW)
    if seven:
        cv.bitmap(FONT["7"], x + w // 2 - 5, y + h // 2 - 7, GLOW, scale=2, alpha=0.55)


def chip_stack(cv, x, base_y, n, color):
    for i in range(n):
        y = base_y - i * 2
        cv.rect(x + 1, y, 7, 1, color * 0.75)
        cv.rect(x, y - 1, 9, 1, color)
        cv.rect(x + 1, y - 2, 7, 1, color)
        for sx in (x + 2, x + 6):
            cv.set(sx, y - 1, CREAM, 0.85)


def table(cv, cx, cy, rx, ry):
    for y in range(cv.h):
        for x in range(cv.w):
            d = ((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2
            if d <= 1.0:
                inner = ((x - cx) / (rx - 5)) ** 2 + ((y - cy) / (ry - 4)) ** 2
                if inner <= 1.0:
                    t = (y - (cy - ry)) / ry
                    cv.px[y, x] = FELT_DARK if t > 0.55 + 0.3 * BAYER[y % 4, x % 4] else FELT
                elif d > 0.93:
                    cv.px[y, x] = WOOD_HI if y < cy - ry * 0.7 else WOOD
                else:
                    cv.px[y, x] = WOOD
    # A thin felt highlight just inside the rail.
    for x in range(cv.w):
        for y in range(cv.h):
            inner = ((x - cx) / (rx - 5)) ** 2 + ((y - cy) / (ry - 4)) ** 2
            if 0.96 < inner <= 1.0 and y < cy:
                cv.set(x, y, MINT, 0.25)


def banner():
    cv = Canvas(362, 120)
    cv.gradient([NAVY_TOP, NAVY, NAVY, DEEP_TEAL])
    rays(cv, 285, -14, [(-36, -30), (-23, -19), (-11, -6), (2, 6), (13, 18)], GLOW, 0.07)
    table(cv, 268, 150, 175, 58)
    sparkles(cv, np.random.default_rng(7), 46, [(14, 22, 206, 60), (216, 38, 146, 50)])

    wordmark(cv, "GUTSHOT", 18, 26, 4)
    text(cv, "A LONG SHOT THAT HITS.", 20, 70, MINT, tracking=2, shadow=SHADOW)

    hand = [("5", "s"), ("6", "h"), None, ("8", "c"), ("9", "d")]
    for i, c in enumerate(hand):
        x, y = 224 + i * 26, 46
        if c is None:
            ghost_slot(cv, x, y)
        else:
            card(cv, x, y, *c)

    for x, n, col in ((222, 4, GOLD), (233, 6, RED), (244, 3, CYAN), (320, 5, GOLD), (331, 3, RED)):
        chip_stack(cv, x, 106, n, col)
    cv.save(OUT / "gutshot-banner.png", 6)


def logo():
    n = 64
    cv = Canvas(n, n)
    cv.gradient([NAVY_TOP, NAVY, DEEP_TEAL])
    rays(cv, 40, -8, [(-30, -22), (-12, -5), (6, 12)], GLOW, 0.06)
    sparkles(cv, np.random.default_rng(3), 10, [(8, 6, 50, 54)])
    ghost_slot(cv, 10, 11, 26, 36, seven=False)
    # The card that hits: 7 of hearts.
    x, y, w, h = 25, 17, 26, 36
    cv.rect(x + 2, y + 2, w, h, SHADOW, 0.7)
    cv.rect(x, y, w, h, CARD_EDGE)
    cv.rect(x + 1, y + 1, w - 2, h - 2, CREAM)
    cv.bitmap(SMALL["7"], x + 2, y + 2, RED)
    cv.bitmap(FONT["7"], x + (w - 15) // 2, y + 9, RED, scale=3)
    cv.bitmap(SUITS["h"], x + w - 7, y + h - 7, RED)
    # Rounded outer corners.
    mask = np.ones((n, n), dtype=bool)
    r = 7
    for yy in range(r):
        for xx in range(r):
            if (r - xx - 0.5) ** 2 + (r - yy - 0.5) ** 2 > r * r:
                for X, Y in ((xx, yy), (n - 1 - xx, yy), (xx, n - 1 - yy), (n - 1 - xx, n - 1 - yy)):
                    mask[Y, X] = False
    img = Image.fromarray(cv.px.clip(0, 255).astype(np.uint8), "RGB").convert("RGBA")
    a = np.array(img)
    a[..., 3] = np.where(mask, 255, 0)
    img = Image.fromarray(a, "RGBA")
    img.resize((n * 8, n * 8), Image.NEAREST).save(OUT / "gutshot-logo.png", optimize=True)
    img.resize((n, n), Image.NEAREST).save(OUT / "gutshot-icon-64.png", optimize=True)


if __name__ == "__main__":
    banner()
    logo()
    print("wrote", ", ".join(p.name for p in sorted(OUT.glob("gutshot-*.png"))))
