"""End-to-end inference: image + candidate animal list → structured answer.

Output shape (also the contract a future Rust service should return)::

    {
      "moose_present": true,
      "moose": [{"box": [x0,y0,x1,y1], "detection_conf": 0.91, "species_conf": 0.88,
                 "behavior": "browsing", "behavior_conf": 0.73}],
      "other_animals": [{"species": "mule deer", "box": [...], "detection_conf": 0.6, "species_conf": 0.7}],
      "candidates": ["moose", "mule deer", "elk"]
    }
"""

from __future__ import annotations

from pathlib import Path

from .config import Config
from .imaging import crop, load_image
from .species import build_species, normalize_candidates


class MooseAnalyzer:
    def __init__(self, cfg: Config, behavior_model: Path | None = None):
        from .behavior import BehaviorModel, FeatureExtractor
        from .detect import build_detector

        self.cfg = cfg
        self.detector = build_detector(cfg.detector, cfg.onnx_dir, cfg.onnx)
        self.species = build_species(cfg)
        path = behavior_model or cfg.models_dir / "behavior_probe.joblib"
        self.behavior = BehaviorModel.load(path) if path.exists() else None
        self.features = FeatureExtractor(self.behavior.backbone, cfg.detector.device) if self.behavior else None

    def analyze(self, image_path: str, candidates: list[str] | None = None) -> dict:
        cands = normalize_candidates(candidates or self.cfg.species.default_candidates)
        img = load_image(image_path, self.cfg.image.info_bar_fraction)
        dets = self.detector.detect(img, cands)
        # MegaDetector labels animals generically; OWLv2 labels by prompt. Keep animal-ish boxes.
        dets = [d for d in dets if d.label not in ("person", "vehicle")]
        result = {"moose_present": False, "moose": [], "other_animals": [], "candidates": cands}
        if not dets:
            return result

        crops = [crop(img, d.box, self.cfg.crops.pad_fraction, self.cfg.crops.max_side) for d in dets]
        species = self.species.classify(crops, cands)
        moose_idx = [i for i, s in enumerate(species) if s.species == "moose"]

        behaviors: dict[int, tuple[str, float]] = {}
        if self.behavior and moose_idx:
            probs = self.behavior.predict_proba(self.features([crops[i] for i in moose_idx]))
            for i, p in zip(moose_idx, probs):
                k = int(p.argmax())
                behaviors[i] = (self.behavior.classes[k], float(p[k]))

        for i, (d, s) in enumerate(zip(dets, species)):
            entry = {"box": list(d.box), "detection_conf": d.confidence, "species_conf": s.confidence}
            if s.species == "moose":
                beh, conf = behaviors.get(i, (None, None))
                result["moose"].append({**entry, "behavior": beh, "behavior_conf": conf})
            else:
                result["other_animals"].append({"species": s.species, **entry})
        result["moose_present"] = bool(result["moose"])
        return result
