"""Moose behavior classifier: frozen DINOv2 features + logistic-regression probe.

A linear probe on a strong self-supervised backbone is the right first model:
it trains on CPU in seconds, works with a few hundred labels per class, and
sets the bar any full fine-tune has to beat.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

import numpy as np

from .config import BehaviorCfg, Config


class FeatureExtractor:
    """CLS token concatenated with mean patch token → 2×hidden dims."""

    def __init__(self, backbone: str, device: str = "cpu"):
        from transformers import AutoImageProcessor, AutoModel

        self.processor = AutoImageProcessor.from_pretrained(backbone)
        self.model = AutoModel.from_pretrained(backbone).to(device).eval()
        self.device = device

    def __call__(self, images: list) -> np.ndarray:
        import torch

        inputs = self.processor(images=images, return_tensors="pt").to(self.device)
        with torch.inference_mode():
            hidden = self.model(**inputs).last_hidden_state
        feats = torch.cat([hidden[:, 0], hidden[:, 1:].mean(1)], dim=-1)
        return feats.cpu().numpy().astype(np.float32)


def embed_crops(cfg: Config, crop_ids: list[str] | None = None) -> Path:
    """Embed crops (default: all labeled crops) into ``embeddings/<backbone>.npz``; incremental."""
    import pandas as pd
    from PIL import Image
    from tqdm import tqdm

    if crop_ids is None:
        crop_ids = pd.read_csv(cfg.labels_path)["crop_id"].tolist()
    out = cfg.embeddings_dir / f"{cfg.behavior.backbone.replace('/', '__')}.npz"
    have_ids: list[str] = []
    have_x = None
    if out.exists():
        z = np.load(out, allow_pickle=False)
        have_ids, have_x = z["ids"].tolist(), z["x"]
    have = set(have_ids)
    todo = [c for c in dict.fromkeys(crop_ids) if c not in have]

    fx = FeatureExtractor(cfg.behavior.backbone, cfg.detector.device)
    chunks = [have_x] if have_x is not None else []
    bs = cfg.behavior.batch_size
    for i in tqdm(range(0, len(todo), bs), desc="embed"):
        ims = [Image.open(cfg.crops_dir / f"{c}.jpg").convert("RGB") for c in todo[i : i + bs]]
        chunks.append(fx(ims))
    out.parent.mkdir(parents=True, exist_ok=True)
    if chunks:
        np.savez(out, ids=np.array(have_ids + todo), x=np.concatenate(chunks))
    return out


@dataclass
class BehaviorModel:
    backbone: str
    classes: list[str]
    pipeline: object  # sklearn Pipeline

    def save(self, path: Path) -> None:
        import joblib

        path.parent.mkdir(parents=True, exist_ok=True)
        joblib.dump({"backbone": self.backbone, "classes": self.classes, "pipeline": self.pipeline}, path)

    @classmethod
    def load(cls, path: Path) -> "BehaviorModel":
        import joblib

        return cls(**joblib.load(path))

    def predict_proba(self, feats: np.ndarray) -> np.ndarray:
        return self.pipeline.predict_proba(feats)


def train_probe(cfg: Config) -> Path:
    import pandas as pd
    from sklearn.linear_model import LogisticRegression
    from sklearn.metrics import classification_report, confusion_matrix
    from sklearn.pipeline import make_pipeline
    from sklearn.preprocessing import StandardScaler

    from .splits import site_split

    labels = pd.read_csv(cfg.labels_path)
    labels = labels[(labels["species_check"] == "moose") & labels["behavior"].notna()]
    crops = pd.read_parquet(cfg.crops_index_path, columns=["crop_id", "site"])
    labels = labels.merge(crops, on="crop_id", how="left")
    labels["split"] = [site_split(None if pd.isna(s) else int(s), cfg.splits) for s in labels["site"]]

    emb = np.load(cfg.embeddings_dir / f"{cfg.behavior.backbone.replace('/', '__')}.npz")
    pos = {c: i for i, c in enumerate(emb["ids"].tolist())}
    missing = [c for c in labels["crop_id"] if c not in pos]
    if missing:
        raise RuntimeError(f"{len(missing)} labeled crops have no embedding; run `moosevision embed`")
    X = emb["x"][[pos[c] for c in labels["crop_id"]]]
    y = labels["behavior"].to_numpy()

    print("label counts per split:\n", labels.groupby(["split", "behavior"]).size().unstack(0, fill_value=0))
    tr = (labels["split"] == "train").to_numpy()
    va = (labels["split"] == "val").to_numpy()

    clf = make_pipeline(
        StandardScaler(),
        LogisticRegression(C=cfg.behavior.probe_C, max_iter=5000, class_weight="balanced"),
    )
    clf.fit(X[tr], y[tr])
    if va.any():
        pred = clf.predict(X[va])
        classes = sorted(set(y[va]) | set(pred))
        print(classification_report(y[va], pred, labels=classes, zero_division=0))
        print("confusion (rows=true, cols=pred):", classes)
        print(confusion_matrix(y[va], pred, labels=classes))
    else:
        print("no validation sites have labels yet — metrics skipped")

    out = cfg.models_dir / "behavior_probe.joblib"
    BehaviorModel(cfg.behavior.backbone, list(clf.classes_), clf).save(out)
    return out


__all__ = ["BehaviorCfg", "BehaviorModel", "FeatureExtractor", "embed_crops", "train_probe"]
