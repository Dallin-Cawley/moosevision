"""MegaDetector via the official ``megadetector`` package (backend: megadetector).

MegaDetector finds animals, people and vehicles but doesn't name species; it was
trained on millions of camera-trap frames, so it copes with brush, IR night frames
and partial occlusion. Species is decided downstream (BioCLIP).

``model`` is any name the package knows ("MDV5A", "MDV5B", or a v1000 name) or a
path to a .pt file. Named weights are downloaded once into ``~/.cache/megadetector``
(the package's own default is the temp dir, which WSL clears on restart).
"""

from __future__ import annotations

import os
import shutil
from pathlib import Path

from .base import Detection

CATEGORIES = {"1": "animal", "2": "person", "3": "vehicle"}
CACHE_DIR = Path(os.environ.get("MOOSEVISION_MD_CACHE", Path.home() / ".cache" / "megadetector"))


def resolve_weights(model: str) -> str:
    """Known model name → a weights file in CACHE_DIR (downloading it once); paths pass through."""
    from megadetector.detection import run_detector as rd

    version = rd.model_string_to_model_version.get(model.lower(), model.lower())
    if version not in rd.known_models:
        return model  # a path to a .pt file
    cached = CACHE_DIR / Path(rd.known_models[version]["url"]).name
    if not cached.exists():
        downloaded = Path(rd.try_download_known_detector(model))
        CACHE_DIR.mkdir(parents=True, exist_ok=True)
        shutil.copy2(downloaded, cached.with_suffix(".part"))
        cached.with_suffix(".part").replace(cached)
    return str(cached)


class MegaDetector:
    def __init__(self, model: str, device: str, conf_threshold: float):
        from megadetector.detection.run_detector import load_detector

        self.model = load_detector(resolve_weights(model), force_cpu=(device == "cpu"))
        self.conf_threshold = conf_threshold

    def detect(self, image, prompts=None) -> list[Detection]:
        result = self.model.generate_detections_one_image(image, detection_threshold=self.conf_threshold)
        if result.get("failure"):
            raise RuntimeError(f"MegaDetector failed: {result['failure']}")
        out = []
        for d in result.get("detections", []):
            x, y, w, h = d["bbox"]  # normalized [x_min, y_min, width, height]
            out.append(Detection(
                label=CATEGORIES.get(str(d["category"]), str(d["category"])),
                confidence=float(d["conf"]),
                box=(x, y, min(x + w, 1.0), min(y + h, 1.0)),
            ))
        return out
