"""ONNX Runtime backends: MegaDetector and BioCLIP without PyTorch.

Imports only numpy, Pillow and onnxruntime, so this runs in a plain Windows
Python with ``onnxruntime-directml`` (GPU via DirectX 12) as well as in WSL
(``onnxruntime``, CPU). Pre/post-processing reproduces the PyTorch path exactly:
MegaDetector's "classic" letterbox + NMS, and open_clip's resize/crop/normalize.
"""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np

from ..detect.base import Detection


def current_plan(onnx_cfg):
    import onnxruntime as ort

    from .gpus import list_adapters, plan_providers

    available = ort.get_available_providers()
    adapters = list_adapters() if "DmlExecutionProvider" in available else []
    return plan_providers(onnx_cfg.providers, available, onnx_cfg.gpu, adapters)


_announced: set = set()


def make_session(path: Path, onnx_cfg):
    """Session on the first usable provider in ``onnx_cfg.providers`` (CPU as last resort)."""
    import sys

    import onnxruntime as ort

    ort.set_default_logger_severity(3)  # hide "some nodes not assigned" (shape ops run on CPU by design)
    plan = current_plan(onnx_cfg)
    opts = ort.SessionOptions()
    opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    first = plan.providers[0][0] if isinstance(plan.providers[0], tuple) else plan.providers[0]
    if first == "DmlExecutionProvider":  # DirectML requirements
        opts.enable_mem_pattern = False
        opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    session = ort.InferenceSession(str(path), sess_options=opts, providers=plan.providers)
    actual = session.get_providers()[0]
    message = plan.description if actual == first else \
        f"CPU ({first} is installed but failed to load; run `moosevision doctor`)"
    if message not in _announced:
        _announced.add(message)
        print(f"Running on {message}", file=sys.stderr)
    return session


def benchmark_plan(onnx_dir: Path, plan, runs: int = 5) -> float | None:
    """Milliseconds per MegaDetector inference with this provider plan (None if it fails or falls back)."""
    import time

    import onnxruntime as ort

    ort.set_default_logger_severity(3)
    meta = load_manifest(onnx_dir)["megadetector"]
    first = plan.providers[0][0] if isinstance(plan.providers[0], tuple) else plan.providers[0]
    opts = ort.SessionOptions()
    if first == "DmlExecutionProvider":
        opts.enable_mem_pattern = False
        opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    try:
        s = ort.InferenceSession(str(onnx_dir / meta["file"]), opts, providers=plan.providers)
        if s.get_providers()[0] != first:
            return None
        x = np.full((1, 3, 704, 1280), 0.5, np.float32)
        s.run(None, {"images": x})
        t = time.time()
        for _ in range(runs):
            s.run(None, {"images": x})
        return (time.time() - t) / runs * 1000
    except Exception:
        return None


def load_manifest(onnx_dir: Path) -> dict:
    path = onnx_dir / "manifest.json"
    if not path.exists():
        raise FileNotFoundError(f"{path} not found; run `moosevision onnx-export` in WSL first")
    return json.loads(path.read_text())


# --- MegaDetector -------------------------------------------------------------------------

def resize_bilinear(img: np.ndarray, new_w: int, new_h: int) -> np.ndarray:
    """Same sampling as OpenCV's INTER_LINEAR (half-pixel centres, no antialiasing), in numpy,
    so no OpenCV install is needed. Matches cv2 to within ±1 grey level per pixel."""
    h, w = img.shape[:2]

    def axis(n_out: int, n_in: int):
        pos = (np.arange(n_out, dtype=np.float64) + 0.5) * (n_in / n_out) - 0.5
        i0 = np.floor(pos).astype(np.int64)
        f = pos - i0
        f[i0 < 0] = 0.0
        i0 = np.clip(i0, 0, n_in - 1)
        return i0, np.minimum(i0 + 1, n_in - 1), f.astype(np.float32)

    x0, x1, fx = axis(new_w, w)
    y0, y1, fy = axis(new_h, h)
    src = img.astype(np.float32)
    top = src[y0][:, x0] * (1 - fx)[None, :, None] + src[y0][:, x1] * fx[None, :, None]
    bot = src[y1][:, x0] * (1 - fx)[None, :, None] + src[y1][:, x1] * fx[None, :, None]
    out = top * (1 - fy)[:, None, None] + bot * fy[:, None, None]
    return np.clip(np.rint(out), 0, 255).astype(np.uint8)


def letterbox(img: np.ndarray, size: int, stride: int) -> tuple[np.ndarray, float, tuple[float, float]]:
    """yolov5 letterbox with auto=True, scaleup=True (MegaDetector 'classic' mode)."""
    h, w = img.shape[:2]
    r = min(size / h, size / w)
    new_w, new_h = int(round(w * r)), int(round(h * r))
    dw, dh = np.mod(size - new_w, stride) / 2, np.mod(size - new_h, stride) / 2
    if (w, h) != (new_w, new_h):
        img = resize_bilinear(img, new_w, new_h)
    top, bottom = int(round(dh - 0.1)), int(round(dh + 0.1))
    left, right = int(round(dw - 0.1)), int(round(dw + 0.1))
    img = np.pad(img, ((top, bottom), (left, right), (0, 0)), constant_values=114)
    return img, r, (dw, dh)


def nms(boxes: np.ndarray, scores: np.ndarray, iou: float) -> list[int]:
    """Greedy NMS (same as torchvision.ops.nms); boxes xyxy."""
    order = scores.argsort()[::-1]
    areas = (boxes[:, 2] - boxes[:, 0]) * (boxes[:, 3] - boxes[:, 1])
    keep = []
    while order.size:
        i = order[0]
        keep.append(int(i))
        xx1 = np.maximum(boxes[i, 0], boxes[order[1:], 0])
        yy1 = np.maximum(boxes[i, 1], boxes[order[1:], 1])
        xx2 = np.minimum(boxes[i, 2], boxes[order[1:], 2])
        yy2 = np.minimum(boxes[i, 3], boxes[order[1:], 3])
        inter = np.clip(xx2 - xx1, 0, None) * np.clip(yy2 - yy1, 0, None)
        overlap = inter / (areas[i] + areas[order[1:]] - inter + 1e-9)
        order = order[1:][overlap <= iou]
    return keep


def postprocess(pred: np.ndarray, conf_thres: float, iou: float, ratio: float, pad: tuple[float, float],
                orig_w: int, orig_h: int, categories: dict[str, str]) -> list[Detection]:
    """(N,8) [cx,cy,w,h,obj,c0,c1,c2] in letterbox pixels → detections normalized to the original."""
    x = pred[pred[:, 4] > conf_thres]
    if not len(x):
        return []
    cls_conf = x[:, 5:] * x[:, 4:5]
    cls = cls_conf.argmax(1)
    conf = cls_conf[np.arange(len(x)), cls]
    m = conf > conf_thres
    x, cls, conf = x[m], cls[m], conf[m]
    boxes = np.stack([x[:, 0] - x[:, 2] / 2, x[:, 1] - x[:, 3] / 2, x[:, 0] + x[:, 2] / 2, x[:, 1] + x[:, 3] / 2], 1)
    dets = []
    for c in np.unique(cls):
        idx = np.where(cls == c)[0]
        for k in nms(boxes[idx], conf[idx], iou):
            dets.append((conf[idx[k]], int(c), boxes[idx[k]]))
    dets.sort(key=lambda d: -d[0])
    out = []
    for score, c, (x0, y0, x1, y1) in dets:
        # undo letterbox, clip, round to pixels (as MegaDetector classic mode does)
        x0, x1 = [float(np.clip(round((v - pad[0]) / ratio), 0, orig_w)) for v in (x0, x1)]
        y0, y1 = [float(np.clip(round((v - pad[1]) / ratio), 0, orig_h)) for v in (y0, y1)]
        out.append(Detection(categories[str(c)], float(score), (x0 / orig_w, y0 / orig_h, x1 / orig_w, y1 / orig_h)))
    return out


class OnnxMegaDetector:
    def __init__(self, onnx_dir: Path, conf_threshold: float, onnx_cfg):
        meta = load_manifest(onnx_dir)["megadetector"]
        self.meta = meta
        self.session = make_session(onnx_dir / meta["file"], onnx_cfg)
        self.conf_threshold = conf_threshold

    def detect(self, image, prompts=None) -> list[Detection]:
        arr = np.asarray(image.convert("RGB"))
        h, w = arr.shape[:2]
        lb, _, _ = letterbox(arr, self.meta["image_size"], self.meta["stride"])
        x = (lb.transpose(2, 0, 1)[None].astype(np.float32)) / 255.0
        pred = self.session.run(None, {"images": x})[0][0]
        # like yolov5 scale_coords (classic mode): gain and padding recomputed from the shapes
        H, W = lb.shape[:2]
        ratio = min(H / h, W / w)
        pad = ((W - w * ratio) / 2, (H - h * ratio) / 2)
        return postprocess(pred, self.conf_threshold, self.meta["iou_threshold"], ratio, pad, w, h,
                           self.meta["categories"])


# --- BioCLIP ------------------------------------------------------------------------------

def clip_preprocess(img, size: int, mean, std) -> np.ndarray:
    """open_clip: resize shortest side (bicubic, PIL), center crop, normalize → (3,size,size)."""
    from PIL import Image

    img = img.convert("RGB")
    w, h = img.size
    if w <= h:
        new_w, new_h = size, int(size * h / w)
    else:
        new_w, new_h = int(size * w / h), size
    img = img.resize((new_w, new_h), Image.Resampling.BICUBIC)
    left, top = int(round((new_w - size) / 2.0)), int(round((new_h - size) / 2.0))
    img = img.crop((left, top, left + size, top + size))
    x = np.asarray(img, dtype=np.float32) / 255.0
    x = (x - np.array(mean, dtype=np.float32)) / np.array(std, dtype=np.float32)
    return x.transpose(2, 0, 1)


class OnnxSpecies:
    """Drop-in for species.ZeroShotSpecies; candidates must have precomputed text embeddings."""

    def __init__(self, cfg, onnx_dir: Path, onnx_cfg):
        meta = load_manifest(onnx_dir)["bioclip"]
        self.cfg, self.meta = cfg, meta
        self.session = make_session(onnx_dir / meta["file"], onnx_cfg)
        z = np.load(onnx_dir / "text-embeddings.npz")
        self.text = dict(zip(z["names"].tolist(), z["x"]))

    def classify(self, images: list, candidates: list[str]):
        from ..species import SpeciesPrediction

        missing = [c for c in candidates if c not in self.text]
        if missing:
            raise KeyError(f"no text embedding for {missing}; add them to the config and re-run "
                           "`moosevision onnx-export` in WSL")
        text = np.stack([self.text[c] for c in candidates])
        batch = np.stack([clip_preprocess(im, self.meta["image_size"], self.meta["mean"], self.meta["std"]) for im in images])
        emb = self.session.run(None, {"pixels": batch})[0]
        logits = self.meta["logit_scale"] * emb @ text.T
        logits -= logits.max(1, keepdims=True)
        probs = np.exp(logits) / np.exp(logits).sum(1, keepdims=True)
        out = []
        for row in probs:
            scores = {c: float(p) for c, p in zip(candidates, row)}
            best = max(scores, key=scores.get)
            conf = scores[best]
            out.append(SpeciesPrediction(best if conf >= self.cfg.min_confidence else "unknown", conf, scores))
        return out
