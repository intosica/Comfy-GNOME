#!/usr/bin/env python3
"""Simulated backend for README screenshots: real ComfyUI routes the app uses, fake data.

    python3 tools/demo/mock_backend.py [--port 8199] [--step 0.25] [--settings '{"Comfy.ColorPalette": "nord"}']

Nothing here touches a real ComfyUI install or a model. The graph is a hand-made SDXL text-to-image workflow
(tools/demo/workflow.json); "generations" are procedural landscapes (tools/demo/scenes.py). Run queues a job:
the KSampler streams progress and noisy-to-clean preview frames, then the result lands in the history.
"""
import argparse
import functools
import sys
import threading
import uuid
import base64
import hashlib
import itertools
import json
import os
import struct
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlparse

NODES = {
    "CheckpointLoaderSimple": dict(cat="loaders", out=["MODEL", "CLIP", "VAE"],
                                   req={"ckpt_name": [["dreamshaperXL_v21TurboDPMSDE.safetensors",
                                                       "sd_xl_base_1.0.safetensors"]]}),
    "CLIPTextEncode": dict(cat="conditioning", out=["CONDITIONING"], req={"text": ["STRING", {"multiline": True}]},
                           opt={"clip": ["CLIP"]}),
    "EmptyLatentImage": dict(cat="latent", out=["LATENT"],
                             req={"width": ["INT", {"default": 1024, "min": 16, "max": 8192}],
                                  "height": ["INT", {"default": 1024, "min": 16, "max": 8192}],
                                  "batch_size": ["INT", {"default": 1, "min": 1, "max": 64}]}),
    "KSampler": dict(cat="sampling", out=["LATENT"],
                     req={"model": ["MODEL"], "seed": ["INT", {"default": 0, "min": 0, "max": 2**32}],
                          "steps": ["INT", {"default": 20, "min": 1, "max": 150}],
                          "cfg": ["FLOAT", {"default": 8.0, "min": 0.0, "max": 30.0, "step": 0.1}],
                          "sampler_name": [["euler", "euler_ancestral", "dpmpp_2m", "dpmpp_sde", "exp_heun_2_x0"]],
                          "scheduler": [["normal", "karras", "exponential", "beta"]],
                          "positive": ["CONDITIONING"], "negative": ["CONDITIONING"],
                          "latent_image": ["LATENT"], "denoise": ["FLOAT", {"default": 1.0, "min": 0.0, "max": 1.0, "step": 0.01}]}),
    "VAEDecode": dict(cat="latent", out=["IMAGE"], req={"samples": ["LATENT"], "vae": ["VAE"]}),
    "SaveImage": dict(cat="image", out=[], req={"images": ["IMAGE"], "filename_prefix": ["STRING", {"default": "ComfyUI"}]}),
    # Target of "Open in New Workflow" and of a dropped picture (`image_upload` adds the picker).
    "LoadImage": dict(cat="image", out=["IMAGE", "MASK"],
                      req={"image": [["example.png", "landscape_00001_.png"], {"image_upload": True}]}),
    "LoraLoader": dict(cat="loaders", out=["MODEL", "CLIP"],
                       req={"model": ["MODEL"], "clip": ["CLIP"],
                            "lora_name": [["anime_linework_xl.safetensors", "film_grain_xl.safetensors", "detail_slider_xl.safetensors"]],
                            "strength_model": ["FLOAT", {"default": 1.0, "min": -10.0, "max": 10.0, "step": 0.01}],
                            "strength_clip": ["FLOAT", {"default": 1.0, "min": -10.0, "max": 10.0, "step": 0.01}]}),
    "easy wildcards": dict(cat="utils", out=["STRING"],
                           req={"text": ["STRING", {"multiline": True}],
                                "Select the LoRA to add to the text": [["Select the LoRA to add to the text", "anime_linework_xl.safetensors"]],
                                "Select the Wildcard to add to the text": [["Select the Wildcard to add to the text", "__lighting__", "__style__"]],
                                "seed": ["INT", {"default": 0, "min": 0, "max": 2**32}]}),
    "UNETLoader": dict(cat="advanced/loaders", out=["MODEL"],
                       req={"unet_name": [["flux1-dev.safetensors", "sd3.5_medium.safetensors"]],
                            "weight_dtype": [["default", "fp8_e4m3fn", "fp8_e5m2"]]}),
    "VAELoader": dict(cat="loaders", out=["VAE"], req={"vae_name": [["sdxl_vae.safetensors", "ae.safetensors"]]}),
    "CLIPLoader": dict(cat="advanced/loaders", out=["CLIP"],
                       req={"clip_name": [["clip_l.safetensors", "t5xxl_fp16.safetensors"]],
                            "type": [["stable_diffusion", "stable_cascade", "sd3", "flux"]],
                            "device": [["default", "cpu"]]}, opt={}),
    "SaveImageAdvanced": dict(cat="image", out=[],
                              req={"images": ["IMAGE"], "filename_prefix": ["STRING", {"default": "ComfyUI"}],
                                   "format": [["png", "jpg", "webp"]], "bit_depth": [["8-bit", "16-bit"]],
                                   "color_space": [["sRGB", "Display P3"]]}),
    "FaceDetailerSubgraph": dict(cat="subgraph", out=["IMAGE"], req={"image": ["IMAGE"], "model": ["MODEL"]}),
    "Power Lora Loader (rgthree)": dict(cat="loaders", out=["MODEL", "CLIP"], req={},
                                       opt={"model": ["MODEL"], "clip": ["CLIP"]}),
}


sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scenes  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
WORKFLOW = open(os.path.join(HERE, "workflow.json"), "rb").read()
WORKFLOWS = ["Text to image", "Lighthouse at dusk", "Alpine lake", "Upscale 2x", "Landscapes/Aurora pines"]
SETTINGS = {"Comfy.Queue.History.Expanded": True, "Comfy.Workflow.AutoSave": "off", "Comfy.Locale": "en",
            "LiteGraph.Canvas.MaximumFps": 60, "Comfy.SnapToGrid.GridSize": 20, "pysssss.SnapToGrid": False,
            "Comfy.LinkRenderMode": 2}
STEPS, STEP = 20, 0.25


@functools.lru_cache(maxsize=None)
def node_info():
    out = {}
    for name, d in NODES.items():
        req = d["req"]
        out[name] = dict(name=name, display_name=name, category=d["cat"], description="",
                         input=dict(required=req, optional=d.get("opt", {})),
                         input_order=dict(required=list(req)), output=d["out"],
                         output_is_list=[False] * len(d["out"]), output_name=d["out"],
                         python_module="", output_node=not d["out"])
    return out


@functools.lru_cache(maxsize=None)
def rows(k):
    return scenes.render(k % len(scenes.SCENES))


@functools.lru_cache(maxsize=None)
def image(k):
    """Output PNG `k`, carrying the workflow in a `workflow` tEXt chunk like a real ComfyUI save."""
    return scenes.png(rows(k), ("workflow", WORKFLOW))


def frame(k, step):
    return scenes.png(scenes.noisy(rows(k), (step / STEPS) ** 1.5, k * 100 + step))


def name_index(filename):
    digits = "".join(ch for ch in filename if ch.isdigit())
    return int(digits or 0)


LOCK = threading.Lock()
# Files saved through /api/userdata (`subgraphs/…`), and tags for the prompt suggestions.
FILES = {}
TAGS = ["1girl", "1boy", "blue_hair", "blue_eyes", "blue_dress", "blue_sky", "blonde_hair", "best_quality", "masterpiece"]


def blueprint(name, category=None):
    """A saved subgraph: one instance node + its definition (a VAE Decode in a box)."""
    sid = str(uuid.uuid5(uuid.NAMESPACE_URL, name))
    inner = dict(id=2, type="VAEDecode", pos=[0, 0], size=[210, 46], flags={}, order=0, mode=0, properties={},
                 inputs=[dict(name="samples", type="LATENT", link=1), dict(name="vae", type="VAE", link=None)],
                 outputs=[dict(name="IMAGE", type="IMAGE", links=[2])])
    sg = dict(id=sid, version=1, name=name, category=category, nodes=[inner], groups=[], extra={},
              inputNode=dict(id=-10, bounding=[-200, 0, 120, 60]), outputNode=dict(id=-20, bounding=[300, 0, 120, 60]),
              inputs=[dict(id="a", name="samples", type="LATENT", linkIds=[1])],
              outputs=[dict(id="b", name="IMAGE", type="IMAGE", linkIds=[2])],
              links=[dict(id=1, origin_id=-10, origin_slot=0, target_id=2, target_slot=0, type="LATENT"),
                     dict(id=2, origin_id=2, origin_slot=0, target_id=-20, target_slot=0, type="IMAGE")])
    node = dict(id=1, type=sid, pos=[0, 0], size=[300, 80], flags={}, order=0, mode=0, title=name, properties={},
                inputs=[dict(name="samples", type="LATENT", link=None)], outputs=[dict(name="IMAGE", type="IMAGE", links=[])])
    return json.dumps(dict(revision=0, last_node_id=1, last_link_id=0, nodes=[node], links=[], version=0.4,
                           definitions=dict(subgraphs=[sg])))


FILES["subgraphs/Model - <(1)> Normal | <(2)> INT8.json"] = blueprint("Model - <(1)> Normal | <(2)> INT8")
STATE = dict(pending=[], running=None, history={}, number=0, image=0, events=[])
NOW = time.time()


def emit(kind, data=None, binary=None):
    with LOCK:
        STATE["events"].append((kind, data, binary))


def history_entry(pid, number, images, start, end):
    return dict(prompt=[number, pid, {}, {"client_id": "comfy-gnome-demo"}, ["469"]],
                outputs={"469": dict(images=[dict(filename=f"landscape_{i:05d}_.png", subfolder="", type="output")
                                             for i in images])},
                status=dict(status_str="success", completed=True,
                            messages=[["execution_start", {"prompt_id": pid, "timestamp": int(start * 1000)}],
                                      ["execution_success", {"prompt_id": pid, "timestamp": int(end * 1000)}]]),
                meta={})


# Earlier "runs": two from yesterday, three from today, one to four pictures each.
for n, (ago, count, dur) in enumerate([(30 * 3600, 2, 41.0), (26 * 3600, 1, 38.5), (3 * 3600, 4, 96.0),
                                       (2 * 3600, 1, 22.0), (40 * 60, 2, 47.5)], start=1):
    imgs = list(range(STATE["image"] + 1, STATE["image"] + count + 1))
    STATE["image"] += count
    pid = str(uuid.UUID(int=n * 7919))
    STATE["history"][pid] = history_entry(pid, n, imgs, NOW - ago - dur, NOW - ago)
    STATE["number"] = n


def worker():
    """Run queued jobs one at a time: progress + preview frames on KSampler 462, then a result on SaveImage 469."""
    while True:
        with LOCK:
            job = STATE["pending"].pop(0) if STATE["pending"] and not STATE["running"] else None
            if job:
                STATE["running"] = job
                left = len(STATE["pending"]) + 1
        if not job:
            time.sleep(0.1)
            continue
        number, pid = job
        k = STATE["image"] + 1
        start = time.time()
        emit("status", {"status": {"exec_info": {"queue_remaining": left}}})
        emit("execution_start", {"prompt_id": pid})
        emit("executing", {"node": "462", "prompt_id": pid})
        for step in range(1, STEPS + 1):
            emit("progress", {"value": step, "max": STEPS, "node": "462", "prompt_id": pid})
            meta = json.dumps({"node_id": "462", "display_node_id": "462", "parent_node_id": None,
                               "real_node_id": "462", "prompt_id": pid}).encode()
            emit(None, None, struct.pack(">II", 4, len(meta)) + meta + frame(k, step))
            time.sleep(STEP)
        with LOCK:
            STATE["image"] = k
            STATE["history"][pid] = history_entry(pid, number, [k], start, time.time())
            STATE["running"] = None
            left = len(STATE["pending"])
        out = STATE["history"][pid]["outputs"]["469"]
        emit("executing", {"node": "469", "prompt_id": pid})
        emit("executed", {"node": "469", "display_node": "469", "output": out, "prompt_id": pid})
        emit("executing", {"node": None, "prompt_id": pid})
        emit("execution_success", {"prompt_id": pid})
        emit("status", {"status": {"exec_info": {"queue_remaining": left}}})


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def send(self, code, body, ctype="application/json"):
        if isinstance(body, (dict, list)):
            body = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def ws_send(self, opcode, payload):
        """Server-to-client frame (unmasked, as RFC 6455 requires for servers)."""
        hdr = bytes([0x80 | opcode])
        n = len(payload)
        if n < 126:
            hdr += bytes([n])
        elif n < 65536:
            hdr += b"\x7e" + struct.pack(">H", n)
        else:
            hdr += b"\x7f" + struct.pack(">Q", n)
        self.wfile.write(hdr + payload)
        self.wfile.flush()

    def ws(self):
        key = self.headers.get("Sec-WebSocket-Key", "")
        accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
        self.send_response(101, "Switching Protocols")
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept.decode())
        self.end_headers()
        self.wfile.flush()
        with LOCK:
            seen = len(STATE["events"])
        try:
            self.ws_send(1, json.dumps({"type": "status", "data": {"status": {"exec_info": {"queue_remaining": 0}}, "sid": "demo"}}).encode())
            while True:
                with LOCK:
                    new = STATE["events"][seen:]
                seen += len(new)
                for kind, data, binary in new:
                    if binary is not None:
                        self.ws_send(2, binary)
                    else:
                        self.ws_send(1, json.dumps({"type": kind, "data": data}).encode())
                time.sleep(0.05)
        except Exception:
            return

    def do_GET(self):
        u = urlparse(self.path)
        p = unquote(u.path)
        if p in ("/", "/index.html"):
            return self.send(200, b"<!doctype html><title>mock</title><p>mock ComfyUI", "text/html")
        if p == "/ws":
            return self.ws()
        if p == "/system_stats":
            return self.send(200, dict(system=dict(os="posix", comfyui_version="0.3.40", python_version="3.12.4",
                                                    pytorch_version="2.5.1", ram_total=68719476736, ram_free=25769803776),
                                       devices=[dict(name="cuda:0 NVIDIA GeForce RTX 4090", type="cuda", index=0)]))
        if p == "/object_info":
            return self.send(200, node_info())
        if p == "/api/global_subgraphs":
            return self.send(200, {"g1": dict(source="templates", name="Sharpen", info=dict(node_pack="comfyui"))})
        if p == "/api/global_subgraphs/g1":
            return self.send(200, dict(name="Sharpen", data=blueprint("Sharpen", "Image Tools/Sharpen")))
        if p == "/api/lm/custom-words/search":
            q = (parse_qs(u.query).get("search") or [""])[0].lower()
            return self.send(200, dict(words=[dict(tag_name=t, category="general", post_count=1000) for t in TAGS if q in t]))
        if p == "/api/userdata" and (parse_qs(u.query).get("dir") or [""])[0] == "subgraphs":
            return self.send(200, [dict(path=k[10:], size=len(v), modified=1767225600) for k, v in FILES.items()])
        if p.startswith("/api/userdata/subgraphs/"):
            body = FILES.get(p[len("/api/userdata/"):])
            return self.send(200, body.encode()) if body else self.send(404, {})
        if p == "/api/userdata":
            return self.send(200, [dict(path=f"{n}.json", size=4200, modified=1767225600) for n in WORKFLOWS])
        if p.startswith("/api/userdata/"):
            return self.send(200, WORKFLOW, "application/json")
        if p == "/api/settings":
            return self.send(200, SETTINGS)
        if p == "/queue":
            # Real wire shape: entries are [number, prompt_id, prompt, extra_data, outputs].
            def entry(job):
                return [job[0], job[1], {"462": {"class_type": "KSampler"}, "469": {"class_type": "SaveImage"}}, {}, ["469"]]
            with LOCK:
                return self.send(200, dict(queue_running=[entry(STATE["running"])] if STATE["running"] else [],
                                           queue_pending=[entry(j) for j in STATE["pending"]]))
        if p == "/history":
            with LOCK:
                return self.send(200, dict(STATE["history"]))
        if p.startswith("/history/"):
            pid = p.split("/", 2)[2]
            with LOCK:
                e = STATE["history"].get(pid)
            return self.send(200, {pid: e} if e else {})
        if p == "/experiment/models":
            return self.send(200, [dict(name="checkpoints", folders=["models/checkpoints"], extensions=[".safetensors"]),
                                   dict(name="loras", folders=["models/loras"], extensions=[".safetensors"])])
        if p.startswith("/experiment/models/"):
            return self.send(200, [dict(name="dreamshaperXL_v21TurboDPMSDE.safetensors", pathIndex=0, size=1, modified=0),
                                   dict(name="sd_xl_base_1.0.safetensors", pathIndex=0, size=1, modified=0)]
                             if p.endswith("/checkpoints") else
                             [dict(name="anime_linework_xl.safetensors", pathIndex=0, size=1, modified=0)])
        if p.startswith("/api/lm/") and p.endswith("/preview-url"):
            return self.send(200, dict(success=True, preview_url="/view?filename=landscape_00001_.png"))
        if p.startswith("/view"):
            filename = (parse_qs(u.query).get("filename") or [""])[0]
            return self.send(200, image(name_index(filename) % len(scenes.SCENES)), "image/png")
        if p == "/extensions":
            return self.send(200, ["easy-use", "rgthree-comfy", "comfyui-lora-manager", "KJNodes"])
        return self.send(404, dict(error="not found", path=p))

    def do_DELETE(self):
        p = unquote(urlparse(self.path).path)
        found = FILES.pop(p[len("/api/userdata/"):], None)
        return self.send(204 if found else 404, b"")

    def do_POST(self):
        p = unquote(urlparse(self.path).path)
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n)
        if p == "/upload/image":
            name = "uploaded.png"
            marker = b'filename="'
            if marker in raw:
                start = raw.index(marker) + len(marker)
                name = raw[start:raw.index(b'"', start)].decode("utf-8", "replace")
            print(f"[mock] upload {name} {len(raw)}", flush=True)
            return self.send(200, dict(name=name, subfolder="", type="input"))
        if p.startswith("/api/userdata/subgraphs/"):
            FILES[p[len("/api/userdata/"):]] = raw.decode()
            print(f"[mock] saved {p}", flush=True)
            return self.send(200, {})
        body = json.loads(raw or b"{}")
        if p == "/prompt":
            with LOCK:
                STATE["number"] += 1
                job = (STATE["number"], str(uuid.uuid4()))
                if body.get("front"):
                    STATE["pending"].insert(0, job)
                else:
                    STATE["pending"].append(job)
                left = len(STATE["pending"]) + bool(STATE["running"])
            emit("status", {"status": {"exec_info": {"queue_remaining": left}}})
            print(f"[mock] prompt #{job[0]} {job[1]}", flush=True)
            return self.send(200, dict(prompt_id=job[1], number=job[0], node_errors={}))
        if p == "/queue":
            with LOCK:
                if body.get("clear"):
                    STATE["pending"].clear()
                drop = set(body.get("delete") or [])
                STATE["pending"] = [j for j in STATE["pending"] if j[1] not in drop]
            emit("status", {"status": {"exec_info": {"queue_remaining": len(STATE["pending"])}}})
            return self.send(200, {})
        if p == "/history":
            with LOCK:
                if body.get("clear"):
                    STATE["history"].clear()
                for pid in body.get("delete") or []:
                    STATE["history"].pop(pid, None)
            return self.send(200, {})
        if p.startswith("/api/settings"):
            if p == "/api/settings":
                SETTINGS.update(body)
            else:
                SETTINGS[p.rsplit("/", 1)[-1]] = body
            return self.send(200, {})
        if p == "/interrupt" or p.startswith("/api/userdata/"):
            return self.send(200, {})
        return self.send(404, dict(error="not found", path=p))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8199)
    ap.add_argument("--step", type=float, default=STEP, help="seconds per simulated sampler step")
    ap.add_argument("--settings", default="{}", help="JSON object merged into /api/settings (palette, Comfy-GNOME keys…)")
    ap.add_argument("--subgraphs", help="folder of real subgraph blueprints to serve as the user's library")
    ap.add_argument("--history", type=int, default=0, help="extra finished runs (list performance)")
    a = ap.parse_args()
    for n in range(a.history):
        pid = str(uuid.UUID(int=10**9 + n))
        end = NOW - 86400 * 3 - (a.history - n) * 60
        STATE["history"] = {pid: history_entry(pid, -n, [n + 1], end - 20, end), **STATE["history"]}
    if a.subgraphs:
        FILES.clear()
        FILES.update({f"subgraphs/{n}": open(os.path.join(a.subgraphs, n), encoding="utf-8").read()
                      for n in os.listdir(a.subgraphs) if n.endswith(".json")})
    STEP = a.step
    SETTINGS.update(json.loads(a.settings))
    threading.Thread(target=worker, daemon=True).start()
    # Render the scenes up front so the first Run and the history thumbnails don't wait.
    threading.Thread(target=lambda: [image(k) for k in range(len(scenes.SCENES))], daemon=True).start()
    print(f"mock ComfyUI on http://127.0.0.1:{a.port}", flush=True)
    ThreadingHTTPServer(("127.0.0.1", a.port), Handler).serve_forever()
