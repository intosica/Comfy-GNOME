#!/usr/bin/env python3
"""Screenshot protocol: README images from the mock backend, no models, no personal data.

    cargo build --release && python3 tools/demo/shoot.py [shot ...]   # default: every shot

Every shot gets a fresh stack on a private X display (Xvfb :96 + openbox): the mock backend
(tools/demo/mock_backend.py) started with that shot's settings, and the app with a throwaway HOME,
XDG dirs and no session bus, so nothing from the real desktop, ComfyUI folder or config is visible.
The open tab comes from a session.json written here; the "generations" are procedural landscapes.
Output: docs/screenshots/<shot>.png.
"""
import json
import os
import shutil
import signal
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "docs", "screenshots")
DISPLAY, PORT, HOME = ":96", 8198, "/tmp/comfy-gnome-demo"
W, H = 1280, 800
HUNT = "222831393e4600adb5eeeeee"  # colorhunt.co/palette/222831393e4600adb5eeeeee

# name → (settings, steps). Steps: ("key", "ctrl+Return"), ("click", x, y), ("wait", s), ("run", n).
FIT = [("click", 700, 160), ("key", "period"), ("wait", 0.5), ("click", 470, 530)]  # fit, then deselect
SHOTS = {
    "graph": ({}, FIT + [("run", 1), ("wait", 9.0)]),
    "queue": ({}, FIT + [("click", 183, 27), ("run", 3), ("wait", 2.5)]),
    "theme-light": ({"Comfy.ColorPalette": "light"}, FIT),
    "theme-nord": ({"Comfy.ColorPalette": "nord", "ComfyGNOME.SidebarTheme": True}, FIT),
    "theme-solarized": ({"Comfy.ColorPalette": "solarized", "ComfyGNOME.SidebarTheme": True}, FIT),
    "theme-colorhunt": ({"ComfyGNOME.ColorHunt": HUNT, "ComfyGNOME.SidebarTheme": True}, FIT + [("run", 1), ("wait", 9.0)]),
}

procs = []


def sh(*args, **kw):
    return subprocess.run(args, env={**os.environ, "DISPLAY": DISPLAY}, **kw)


def spawn(args, env=None, log="/dev/null"):
    p = subprocess.Popen(args, env={**os.environ, **(env or {})}, stdout=open(log, "w"), stderr=subprocess.STDOUT,
                         start_new_session=True, cwd=ROOT)
    procs.append(p)
    return p


def stop(p):
    try:
        os.killpg(p.pid, signal.SIGTERM)
        p.wait(5)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def do(step):
    kind, *a = step
    if kind == "wait":
        time.sleep(a[0])
    elif kind == "key":
        sh("xdotool", "key", a[0])
    elif kind == "click":
        sh("xdotool", "mousemove", str(a[0]), str(a[1]), "click", "1")
        time.sleep(0.4)
    elif kind == "run":
        for _ in range(a[0]):
            sh("xdotool", "key", "ctrl+Return")
            time.sleep(0.3)


def shoot(name, settings, steps):
    shutil.rmtree(HOME, ignore_errors=True)
    cfg = os.path.join(HOME, ".config", "comfy-gnome")
    os.makedirs(cfg)
    with open(os.path.join(cfg, "launch.ini"), "w") as f:
        f.write(f"[launch]\nscript=\ncomfy_dir=\nargs=\nhost=127.0.0.1\nport={PORT}\nsuppress_browser=true\n")
    wf = json.load(open(os.path.join(ROOT, "tools", "demo", "workflow.json")))
    with open(os.path.join(cfg, "session.json"), "w") as f:
        json.dump({"version": 1, "active": 0, "tabs": [
            {"file": "Lighthouse at dusk.json", "temp": False, "dirty": False, "workflow": wf}]}, f)
    mock = spawn([sys.executable, "tools/demo/mock_backend.py", "--port", str(PORT), "--settings", json.dumps(settings)],
                 log="/tmp/comfy-gnome-demo-mock.log")
    time.sleep(1.5)
    env = {"DISPLAY": DISPLAY, "GDK_BACKEND": "x11", "HOME": HOME, "XDG_CONFIG_HOME": os.path.join(HOME, ".config"),
           "XDG_CACHE_HOME": os.path.join(HOME, ".cache"), "XDG_DATA_HOME": os.path.join(HOME, ".local", "share"),
           "DBUS_SESSION_BUS_ADDRESS": "disabled:", "ADW_DEBUG_COLOR_SCHEME": "prefer-dark"}
    app = spawn([os.path.join(ROOT, "target", "release", "comfy-gnome")], env, "/tmp/comfy-gnome-demo-app.log")
    win = sh("xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid), capture_output=True, text=True).stdout.split()
    if win:
        sh("xdotool", "windowsize", win[-1], str(W), str(H), "windowmove", win[-1], "0", "0")
    time.sleep(3)
    do(("click", *SKIP))  # splash: "Skip — Connect to Running Backend"
    time.sleep(6)
    for s in steps:
        do(s)
    time.sleep(1)
    sh("scrot", "-o", os.path.join(OUT, f"{name}.png"))
    print("shot", name, flush=True)
    stop(app)
    stop(mock)


SKIP = (546, 761)

if __name__ == "__main__":
    names = sys.argv[1:] or list(SHOTS)
    xvfb = spawn(["Xvfb", DISPLAY, "-screen", "0", f"{W}x{H}x24"])
    time.sleep(1)
    wm = spawn(["openbox"], {"DISPLAY": DISPLAY})
    time.sleep(1)
    try:
        for n in names:
            shoot(n, *SHOTS[n])
    finally:
        for p in reversed(procs):
            stop(p)
        shutil.rmtree(HOME, ignore_errors=True)
