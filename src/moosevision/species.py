"""Zero-shot species ID restricted to a caller-supplied candidate list.

Because the answer must come from the request's list, no species training is
needed: we embed the crop and each candidate's text prompts with a CLIP-style
model (BioCLIP by default; it was trained on the tree of life) and pick the best.
"""

from __future__ import annotations

from dataclasses import dataclass

from .config import SpeciesCfg


@dataclass
class SpeciesPrediction:
    species: str              # a candidate, or "unknown" when below min_confidence
    confidence: float
    scores: dict[str, float]  # full softmax over candidates


def normalize_candidates(candidates: list[str], always_include: tuple[str, ...] = ("moose",)) -> list[str]:
    seen: dict[str, None] = {}
    for c in [*always_include, *candidates]:
        key = c.strip().lower()
        if key:
            seen.setdefault(key, None)
    return list(seen)


def build_species(cfg) -> "ZeroShotSpecies":
    """``cfg`` is the full Config. ONNX backend needs no PyTorch."""
    if cfg.species.backend == "onnx":
        from .onnx.runtime import OnnxSpecies

        return OnnxSpecies(cfg.species, cfg.onnx_dir, cfg.onnx)
    return ZeroShotSpecies(cfg.species, device=cfg.detector.device)


class ZeroShotSpecies:
    def __init__(self, cfg: SpeciesCfg, device: str = "cpu"):
        import open_clip

        self.cfg = cfg
        self.device = device
        self.model, _, self.preprocess = open_clip.create_model_and_transforms(cfg.model, device=device)
        self.model.eval()
        self.tokenizer = open_clip.get_tokenizer(cfg.model)
        self._text_cache: dict[tuple[str, ...], "torch.Tensor"] = {}  # noqa: F821

    def _text_features(self, candidates: list[str]):
        import torch

        key = tuple(candidates)
        if key not in self._text_cache:
            feats = []
            with torch.inference_mode():
                for name in candidates:
                    prompts = [t.format(self.cfg.taxonomy.get(name, name)) for t in self.cfg.prompt_templates]
                    f = self.model.encode_text(self.tokenizer(prompts).to(self.device))
                    f = f / f.norm(dim=-1, keepdim=True)
                    f = f.mean(0)
                    feats.append(f / f.norm())
            self._text_cache[key] = torch.stack(feats)
        return self._text_cache[key]

    def classify(self, images: list, candidates: list[str]) -> list[SpeciesPrediction]:
        import torch

        text = self._text_features(candidates)
        batch = torch.stack([self.preprocess(im) for im in images]).to(self.device)
        with torch.inference_mode():
            img = self.model.encode_image(batch)
            img = img / img.norm(dim=-1, keepdim=True)
            probs = (100.0 * img @ text.T).softmax(dim=-1).cpu()
        out = []
        for row in probs:
            scores = {c: float(p) for c, p in zip(candidates, row)}
            best = max(scores, key=scores.get)
            conf = scores[best]
            out.append(SpeciesPrediction(best if conf >= self.cfg.min_confidence else "unknown", conf, scores))
        return out
