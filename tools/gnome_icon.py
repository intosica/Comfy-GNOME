import re, sys
# Generates data/icons/hicolor/scalable/apps/io.github.comfygnome.ComfyGnome.svg:
#   python3 tools/gnome_icon.py 0.9 1.2 "#f6d32d" "#c88800" > <that file>
# Reads the ComfyUI glyph path from GLYPH below.
GLYPH = "M5.485 23.76c-.568 0-1.026-.207-1.325-.598-.307-.402-.387-.964-.22-1.54l.672-2.315a.605.605 0 00-.1-.536.622.622 0 00-.494-.243H2.085c-.568 0-1.026-.207-1.325-.598-.307-.403-.387-.964-.22-1.54l2.31-7.917.255-.87c.343-1.18 1.592-2.14 2.786-2.14h2.313c.276 0 .519-.18.595-.442l.764-2.633C9.906 1.208 11.155.249 12.35.249l4.945-.008h3.62c.568 0 1.027.206 1.325.597.307.402.387.964.22 1.54l-1.035 3.566c-.343 1.178-1.593 2.137-2.787 2.137l-4.956.01H11.37a.618.618 0 00-.594.441l-1.928 6.604a.605.605 0 00.1.537c.118.153.3.243.495.243l3.275-.006h3.61c.568 0 1.026.206 1.325.598.307.402.387.964.22 1.54l-1.036 3.565c-.342 1.179-1.592 2.138-2.786 2.138l-4.957.01h-3.61z"
D = GLYPH
NARROW = float(sys.argv[1]) if sys.argv[1:] else 0.86   # top width / bottom width
TOP, BOT, CX = 0.24, 23.76, 11.5
def warp(x, y):
    s = NARROW + (1 - NARROW) * (y - TOP) / (BOT - TOP)
    return CX + (x - CX) * s, y
NUM = re.compile(r'-?(?:\d+\.?\d*|\.\d+)')
def tokens(d):
    """yield cmds and numbers; arc flags are read as single chars."""
    i, cmd, argn = 0, None, 0
    while i < len(d):
        ch = d[i]
        if ch in ' ,\n\t': i += 1; continue
        if ch.isalpha(): cmd, argn = ch, 0; yield ch; i += 1; continue
        if cmd in 'Aa' and argn % 7 in (3, 4): yield ch; i += 1; argn += 1; continue
        m = NUM.match(d, i); yield m.group(0); i = m.end(); argn += 1
def absolute(d):
    """-> list of (cmd, [abs numbers]) using only M L C A Z."""
    t = list(tokens(d)); out = []; i = 0; cx = cy = sx = sy = 0; cmd = None
    def num():
        nonlocal i; v = float(t[i]); i += 1; return v
    while i < len(t):
        if t[i].isalpha(): cmd = t[i]; i += 1
        rel = cmd.islower(); C = cmd.upper(); ox, oy = (cx, cy) if rel else (0, 0)
        if C == 'Z': out.append(('Z', [])); cx, cy = sx, sy; continue
        if C == 'M':
            cx, cy = num() + ox, num() + oy; sx, sy = cx, cy; out.append(('M', [cx, cy])); cmd = 'l' if rel else 'L'
        elif C == 'L': cx, cy = num() + ox, num() + oy; out.append(('L', [cx, cy]))
        elif C == 'H': cx = num() + (cx if rel else 0); out.append(('L', [cx, cy]))
        elif C == 'V': cy = num() + (cy if rel else 0); out.append(('L', [cx, cy]))
        elif C == 'C':
            p = [num() + (ox if k % 2 == 0 else oy) for k in range(6)]; cx, cy = p[4], p[5]; out.append(('C', p))
        elif C == 'A':
            # flags can be glued ("00-.1"): split single-char flags off
            rx, ry, rot = num(), num(), num(); f = (int(t[i]), int(t[i+1])); i += 2
            x, y = num() + ox, num() + oy; cx, cy = x, y; out.append(('A', [rx, ry, rot, f[0], f[1], x, y]))
        else: raise ValueError(C)
    return out
def emit(path, dy=0):
    s = []
    for c, p in path:
        if c == 'Z': s.append('Z'); continue
        if c == 'A':
            x, y = warp(p[5], p[6]); s.append(f'A{p[0]:.3f} {p[1]:.3f} {p[2]} {p[3]} {p[4]} {x:.3f} {y + dy:.3f}'); continue
        pts = [warp(p[k], p[k + 1]) for k in range(0, len(p), 2)]
        s.append(c + ' '.join(f'{x:.3f} {y + dy:.3f}' for x, y in pts))
    return ''.join(s)

P = absolute(D)
SC = 4.6; W = 22.4 * SC
TX, TY = (128 - 0.5 * SC - 22.4 * SC) / 2 + 0.2, 10
DEPTH = float(sys.argv[2]) if sys.argv[2:] else 1.4
FACE, SIDE = (sys.argv[3] if sys.argv[3:] else "#f6d32d"), (sys.argv[4] if sys.argv[4:] else "#e5a50a")
print(f"""<?xml version="1.0" encoding="UTF-8"?>
<!-- Glyph: ComfyUI logo, GNOME-style (narrowed top, hard bottom shadow). -->
<svg width="128" height="128" viewBox="0 0 128 128" xmlns="http://www.w3.org/2000/svg">
 <g transform="translate({TX:.2f} {TY}) scale({SC})">
  <path d="{emit(P, DEPTH)}" fill="{SIDE}"/>
  <path d="{emit(P)}" fill="{FACE}"/>
 </g>
</svg>""")
