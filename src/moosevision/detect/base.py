from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Protocol

if TYPE_CHECKING:
    from PIL import Image

    from ..config import DetectorCfg


@dataclass
class Detection:
    label: str                                # "animal"/"person"/"vehicle" (MegaDetector) or a prompt (OWLv2)
    confidence: float
    box: tuple[float, float, float, float]    # normalized xyxy on the bar-stripped image


class Detector(Protocol):
    def detect(self, image: "Image.Image", prompts: list[str] | None = None) -> list[Detection]: ...


def build_detector(cfg: "DetectorCfg", onnx_dir=None, onnx_cfg=None) -> Detector:
    if cfg.backend == "onnx":
        from ..onnx.runtime import OnnxMegaDetector

        return OnnxMegaDetector(onnx_dir, cfg.conf_threshold, onnx_cfg)
    if cfg.backend == "megadetector":
        from .megadetector import MegaDetector

        return MegaDetector(cfg.megadetector_version, cfg.device, cfg.conf_threshold)
    if cfg.backend == "pytorchwildlife":
        from .pytorchwildlife import PytorchWildlifeDetector

        return PytorchWildlifeDetector(cfg.pytorchwildlife_version, cfg.device, cfg.conf_threshold)
    if cfg.backend == "owlv2":
        from .owlv2 import Owlv2Detector

        return Owlv2Detector(cfg.owlv2_model, cfg.device, cfg.conf_threshold)
    raise ValueError(f"unknown detector backend {cfg.backend!r}")
