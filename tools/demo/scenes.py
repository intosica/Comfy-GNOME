"""Procedural landscapes for the demo backend: the "generations" in screenshots, made from sines, no model.

    python3 tools/demo/scenes.py   # writes /tmp/scenes.png, a contact sheet of every scene

Stdlib only. Each scene is a sky gradient, an optional sun/moon with glow, stars or aurora, layered hill
silhouettes fading into haze, and an optional mirror-water foreground.
"""
import math
import random
import struct
import zlib


def _hex(c):
    return tuple(int(c[i:i + 2], 16) for i in (1, 3, 5))


def _mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


# sky stops top → horizon, sun (x, y, radius, colour) in 0..1 units, hills back → front, water line, extras
SCENES = [
    dict(name="dusk harbour", sky=["#1d2b53", "#7e2553", "#ff7a59", "#ffc36b"], sun=(0.62, 0.56, 0.07, "#fff1c4"),
         hills=["#6b3a5e", "#432a4f", "#241a33"], water=0.68, seed=3),
    dict(name="alpine lake", sky=["#4a7fc1", "#9cc6e8", "#e8f3f8"], sun=(0.25, 0.22, 0.05, "#ffffff"),
         hills=["#8fa8c8", "#5d7a9e", "#2f4a5f", "#1d3a2f"], water=0.72, seed=11, sharp=True),
    dict(name="aurora pines", sky=["#020814", "#06203a", "#0b3a4a"], stars=True, aurora=True,
         hills=["#0a2230", "#061622", "#02080e"], water=None, seed=5, pines=True),
    dict(name="desert dunes", sky=["#f2a65a", "#f7c98b", "#fde6c4"], sun=(0.74, 0.3, 0.09, "#fff8e0"),
         hills=["#e0a26a", "#c9824a", "#a5603a", "#7d4426"], water=None, seed=21, soft=True),
    dict(name="misty forest", sky=["#9fb3ad", "#c9d6cf", "#e6ece6"], hills=["#a9bcb2", "#7f998d", "#55705f", "#2e4536"],
         water=None, seed=8, pines=True),
    dict(name="moonlit sea", sky=["#0b1026", "#1b2a5a", "#3d4f8a"], sun=(0.5, 0.3, 0.06, "#f4f1de"), stars=True,
         hills=["#26305c", "#151b3a"], water=0.6, seed=14),
    dict(name="lavender fields", sky=["#5b4b8a", "#b48ead", "#f2c6c2"], sun=(0.3, 0.6, 0.08, "#ffe9d6"),
         hills=["#8b6fa8", "#6a4f8f", "#4b3470", "#2c1d4a"], water=None, seed=30, soft=True),
    dict(name="teal coast", sky=["#2a9d8f", "#8ecae6", "#f1faee"], sun=(0.82, 0.18, 0.05, "#ffffff"),
         hills=["#6c9a8b", "#3d6b5c", "#1f4037"], water=0.7, seed=2),
]


def render(k, w=512, h=512):
    """Scene `k` (any int, wraps) as `h` rows of `w*3` RGB bytes."""
    s = SCENES[k % len(SCENES)]
    rnd = random.Random(s["seed"])
    stops = [_hex(c) for c in s["sky"]]
    horizon = stops[-1]
    water = s.get("water")
    sky_h = int(h * (water or 1.0))

    def sky_at(t):
        t = min(max(t, 0.0), 1.0) * (len(stops) - 1)
        i = min(int(t), len(stops) - 2)
        return _mix(stops[i], stops[i + 1], t - i)

    sky_rows = [sky_at(y / max(sky_h - 1, 1)) for y in range(h)]
    # Hill ridges: a few sines per layer, nearer layers lower, larger, darker.
    n = len(s["hills"])
    ridges = []
    for li, col in enumerate(s["hills"]):
        base = (water or 0.82) - 0.05 * (n - 1 - li) - (0.02 if water else 0.0)
        amp = 0.05 + 0.03 * li if not s.get("sharp") else 0.12 - 0.02 * li
        waves = [((rnd.uniform(0.4, 1.2) if s.get("soft") else rnd.uniform(1, 3)) * (j + 1), rnd.uniform(0, 6.3), amp / (j + 1)) for j in range(4)]
        ys = []
        for x in range(w):
            u = x / w
            v = sum(a * math.sin(f * u * 6.283 + p) for f, p, a in waves)
            if s.get("sharp"):
                v = -abs(v) * 1.6 + amp
            if s.get("pines") and li >= n - 2:
                tooth = (x * (7 + li) // 5) % (11 + 4 * li)
                v += 0.035 * (1 - abs(tooth - (5 + 2 * li)) / (6 + 2 * li)) * (li + 1) / n
            ys.append(int((base - v * 0.6) * h) if water else int((base - v) * h))
        haze = 0.55 * (1 - (li + 1) / n)
        ridges.append((ys, _mix(_hex(col), horizon, haze)))
    stars = {(rnd.randrange(w), rnd.randrange(int(h * 0.6))): rnd.uniform(0.4, 1.0) for _ in range(160)} if s.get("stars") else {}
    sun = s.get("sun")
    if sun:
        sx, sy, sr, scol = sun[0] * w, sun[1] * h, sun[2] * w, _hex(sun[3])

    def land(x, y):
        c = sky_rows[y]
        if sun:
            d = math.hypot(x - sx, y - sy)
            c = scol if d < sr else _mix(c, scol, 0.55 * math.exp(-(d - sr) / (sr * 2.2)))
        if s.get("aurora"):
            band = math.sin(x / w * 7 + 1.3) * 0.06 + 0.25
            g = math.exp(-((y / h - band) ** 2) / 0.004) * (0.6 + 0.4 * math.sin(x / w * 23))
            c = _mix(c, (80, 255, 170), max(g, 0) * 0.7)
        if (x, y) in stars:
            c = _mix(c, (255, 255, 255), stars[(x, y)])
        for ys, col in ridges:
            if y >= ys[x]:
                depth = (y - ys[x]) / h
                c = _mix(col, (0, 0, 0), min(depth * (0.9 if not s.get("soft") else 0.5), 0.45))
        return c

    wl = int(h * water) if water else h
    rows = []
    for y in range(h):
        row = bytearray(w * 3)
        for x in range(w):
            if y < wl:
                c = land(x, y)
            else:
                # Mirror with ripples, darker toward the viewer.
                ry = max(2 * wl - y - 1 + int(2 * math.sin(y * 0.9 + x * 0.05)), 0)
                c = _mix(land(x, ry), (10, 20, 40), 0.25 + 0.35 * (y - wl) / (h - wl))
            row[3 * x:3 * x + 3] = bytes(int(v) for v in c)
        rows.append(bytes(row))
    return rows


def png(rows, text=None):
    """RGB rows → PNG bytes; `text` = (key, value) for a tEXt chunk (ComfyUI's `workflow`)."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    h, w = len(rows), len(rows[0]) // 3
    out = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    if text:
        out += chunk(b"tEXt", text[0].encode() + b"\x00" + text[1])
    return out + chunk(b"IDAT", zlib.compress(b"".join(b"\x00" + r for r in rows), 6)) + chunk(b"IEND", b"")


def noisy(rows, t, seed):
    """Half-size frame of `rows` buried in noise: t = 0 pure noise, 1 clean — a fake sampler preview."""
    rnd = random.Random(seed)
    out = []
    for y in range(0, len(rows), 2):
        src = rows[y]
        row = bytearray(len(src) // 2)
        for x in range(0, len(src) // 3, 2):
            n = rnd.randint(0, 255)
            for i in range(3):
                row[3 * (x // 2) + i] = int(src[3 * x + i] * t + n * (1 - t))
        out.append(bytes(row))
    return out


if __name__ == "__main__":
    import time
    t0 = time.time()
    tiles = [render(k, 256, 256) for k in range(len(SCENES))]
    print(f"{len(SCENES)} scenes in {time.time() - t0:.1f}s")
    cols = 4
    sheet = []
    for r in range(0, len(tiles), cols):
        for y in range(256):
            sheet.append(b"".join(t[y] for t in tiles[r:r + cols]))
    assert len(png(tiles[0])) > 1000 and len(noisy(tiles[0], 0.5, 1)) == 128
    open("/tmp/scenes.png", "wb").write(png(sheet))
