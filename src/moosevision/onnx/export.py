"""Export MegaDetector and BioCLIP to ONNX (run in WSL, where PyTorch is installed).

Writes into ``cfg.onnx.dir``:

    megadetector-<version>.onnx    YOLOv5 network: (1,3,H,W) float in [0,1] → (1,N,8) raw predictions
    bioclip-image.onnx             image tower: (N,3,224,224) normalized → (N,512) unit-norm embeddings
    text-embeddings.npz / .json    candidate name → unit-norm text embedding (.json is read by the Rust binary)
    manifest.json                  what was exported, from which weights, with which settings

The text tower isn't exported: candidate prompts are known ahead of time (config),
so their embeddings are precomputed here. Add candidates → re-run the export.
"""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np

from ..config import Config


def _all_prompts(cfg: Config) -> dict[str, str]:
    """Candidate name → prompt text, for every name the sorter or predictor may ask about."""
    from ..sorting.labeler import species_candidates

    names = dict.fromkeys([*species_candidates(cfg.sort), *cfg.species.default_candidates, *cfg.species.taxonomy])
    out = {}
    for name in names:
        key = name.strip().lower()
        out[key] = cfg.species.taxonomy.get(key, key)
    return out


def export_megadetector(cfg: Config, out_dir: Path) -> dict:
    import torch
    from megadetector.detection.run_detector import load_detector

    from ..detect.megadetector import resolve_weights

    weights = resolve_weights(cfg.detector.megadetector_version)
    det = load_detector(weights, force_cpu=True)
    model = det.model.float().eval()
    for m in model.modules():
        if type(m).__name__ == "Detect":
            m.inplace, m.dynamic, m.export = False, True, True  # grid recomputed per input shape

    path = out_dir / f"megadetector-{cfg.detector.megadetector_version.lower()}.onnx"
    dummy = torch.zeros(1, 3, 704, 1280)
    torch.onnx.export(
        model, dummy, str(path), opset_version=17, dynamo=False,
        input_names=["images"], output_names=["pred"],
        dynamic_axes={"images": {2: "height", 3: "width"}, "pred": {1: "anchors"}},
    )
    return {
        "file": path.name, "version": cfg.detector.megadetector_version,
        "weights": Path(weights).name, "image_size": int(det.default_image_size),
        "stride": int(det.letterbox_stride), "iou_threshold": 0.45,
        "categories": {"0": "animal", "1": "person", "2": "vehicle"},
    }


def export_bioclip(cfg: Config, out_dir: Path) -> dict:
    import open_clip
    import torch

    model, _, _ = open_clip.create_model_and_transforms(cfg.species.model)
    model.eval()
    tokenizer = open_clip.get_tokenizer(cfg.species.model)

    class ImageTower(torch.nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, x):
            f = self.m.encode_image(x)
            return f / f.norm(dim=-1, keepdim=True)

    path = out_dir / "bioclip-image.onnx"
    torch.onnx.export(
        ImageTower(model), torch.zeros(1, 3, 224, 224), str(path), opset_version=17, dynamo=False,
        input_names=["pixels"], output_names=["embedding"],
        dynamic_axes={"pixels": {0: "batch"}, "embedding": {0: "batch"}},
    )

    return {
        "file": path.name, "model": cfg.species.model, "image_size": 224,
        "mean": [0.48145466, 0.4578275, 0.40821073], "std": [0.26862954, 0.26130258, 0.27577711],
        **export_text(cfg, out_dir, model, tokenizer),
    }


def export_text(cfg: Config, out_dir: Path, model=None, tokenizer=None) -> dict:
    """Text embeddings for every candidate; returns the manifest's prompt fields."""
    import open_clip
    import torch

    if model is None:
        model, _, _ = open_clip.create_model_and_transforms(cfg.species.model)
        model.eval()
        tokenizer = open_clip.get_tokenizer(cfg.species.model)
    # Same prompt ensembling as species.ZeroShotSpecies, keyed by each candidate's prompt text.
    prompts = _all_prompts(cfg)
    texts: dict[str, np.ndarray] = {}
    with torch.inference_mode():
        for name, subject in prompts.items():
            f = model.encode_text(tokenizer([t.format(subject) for t in cfg.species.prompt_templates]))
            f = f / f.norm(dim=-1, keepdim=True)
            f = f.mean(0)
            texts[name] = (f / f.norm()).numpy().astype(np.float32)
    np.savez(out_dir / "text-embeddings.npz", names=np.array(list(texts)), x=np.stack(list(texts.values())))
    # same data as JSON, for the Rust binary
    (out_dir / "text-embeddings.json").write_text(json.dumps(
        {"names": list(texts), "x": [[round(float(v), 7) for v in vec] for vec in texts.values()]}))
    return {"prompt_templates": cfg.species.prompt_templates, "prompts": prompts, "logit_scale": 100.0}


def export_text_only(cfg: Config) -> Path:
    """After adding species: new text embeddings and manifest prompts; the .onnx models are kept."""
    out_dir = cfg.onnx_dir
    manifest = json.loads((out_dir / "manifest.json").read_text())
    if manifest["bioclip"]["model"] != cfg.species.model:
        raise ValueError(f"manifest has {manifest['bioclip']['model']}, config wants {cfg.species.model}: run a full export")
    manifest["bioclip"].update(export_text(cfg, out_dir))
    (out_dir / "manifest.json").write_text(json.dumps(manifest, indent=2))
    return out_dir


def export_all(cfg: Config) -> Path:
    out_dir = cfg.onnx_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    manifest = {"megadetector": export_megadetector(cfg, out_dir), "bioclip": export_bioclip(cfg, out_dir)}
    (out_dir / "manifest.json").write_text(json.dumps(manifest, indent=2))
    return out_dir
