"""MegaDetector v6 via the PytorchWildlife package (backend: pytorchwildlife).

Note: PytorchWildlife pins old pandas/huggingface-hub that break transformers 5;
install it only in a separate venv. The default backend uses the `megadetector` package.

MegaDetector is class-agnostic for animals (animal / person / vehicle) and is
trained on millions of camera-trap frames, so it copes with brush, IR night
frames and partial occlusion far better than general-purpose detectors.
Species is decided downstream by the zero-shot classifier.

PytorchWildlife's API has shifted between releases; if construction or the
result format differs in your installed version, this file is the only place to fix.
"""

from __future__ import annotations

import numpy as np

from .base import Detection

DEFAULT_CLASS_NAMES = {0: "animal", 1: "person", 2: "vehicle"}


class PytorchWildlifeDetector:
    def __init__(self, version: str, device: str, conf_threshold: float):
        from PytorchWildlife.models import detection as pw_detection

        self.model = pw_detection.MegaDetectorV6(device=device, pretrained=True, version=version)
        self.conf_threshold = conf_threshold
        self.class_names = getattr(self.model, "CLASS_NAMES", None) or DEFAULT_CLASS_NAMES

    def detect(self, image, prompts=None) -> list[Detection]:
        w, h = image.size
        result = self.model.single_image_detection(np.asarray(image), det_conf_thres=self.conf_threshold)
        dets = result["detections"]  # supervision.Detections
        out = []
        for (x0, y0, x1, y1), conf, cls in zip(dets.xyxy, dets.confidence, dets.class_id):
            out.append(
                Detection(
                    label=self.class_names.get(int(cls), str(cls)),
                    confidence=float(conf),
                    box=(float(x0) / w, float(y0) / h, float(x1) / w, float(y1) / h),
                )
            )
        return out
