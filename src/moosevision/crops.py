"""Turn animal detections into saved crops for labeling and behavior training."""

from __future__ import annotations

import hashlib

from .config import Config
from .detect.run import load_detections
from .imaging import crop, load_image


def crop_id(path: str, det_idx: int) -> str:
    return hashlib.sha1(f"{path}|{det_idx}".encode()).hexdigest()[:16]


def build_crops(cfg: Config, seed: int = 0):
    import pandas as pd
    from tqdm import tqdm

    dets = load_detections(cfg.detections_dir)
    dets = dets[(dets["label"] == "animal") & (dets["confidence"] >= cfg.crops.min_conf)]

    manifest = pd.read_parquet(cfg.manifest_path, columns=["path", "site", "deployment", "filter_label"])
    dets = dets.merge(manifest, on="path", how="left")
    if cfg.sequences_path.exists():
        seqs = pd.read_parquet(cfg.sequences_path, columns=["path", "timestamp", "sequence_id"])
        dets = dets.merge(seqs, on="path", how="left")
    else:
        dets["timestamp"] = pd.NaT
        dets["sequence_id"] = dets["path"]  # no grouping available: each frame its own event

    # Diversity: keep at most N detections per event, preferring confident ones.
    dets = dets.sample(frac=1.0, random_state=seed).sort_values("confidence", ascending=False)
    dets = dets.groupby("sequence_id", sort=False).head(cfg.crops.max_per_sequence)

    cfg.crops_dir.mkdir(parents=True, exist_ok=True)
    existing = pd.read_parquet(cfg.crops_index_path) if cfg.crops_index_path.exists() else None
    have = set(existing["crop_id"]) if existing is not None else set()

    rows = []
    for path, group in tqdm(dets.groupby("path"), desc="crops"):
        img = None
        for d in group.itertuples():
            cid = crop_id(path, int(d.det_idx))
            if cid in have:
                continue
            if img is None:
                img = load_image(path, cfg.image.info_bar_fraction)
            out = crop(img, (d.x0, d.y0, d.x1, d.y1), cfg.crops.pad_fraction, cfg.crops.max_side)
            out.save(cfg.crops_dir / f"{cid}.jpg", quality=92)
            rows.append({
                "crop_id": cid, "path": path, "det_idx": int(d.det_idx), "confidence": d.confidence,
                "x0": d.x0, "y0": d.y0, "x1": d.x1, "y1": d.y1, "site": d.site,
                "deployment": d.deployment, "sequence_id": d.sequence_id, "timestamp": d.timestamp,
                "filter_label": d.filter_label,
            })
    new = pd.DataFrame(rows)
    out_df = pd.concat([existing, new], ignore_index=True) if existing is not None else new
    out_df.to_parquet(cfg.crops_index_path, index=False)
    return out_df


def tag_species(cfg: Config, candidates: list[str], batch_size: int = 32):
    """Add zero-shot ``species``/``species_conf`` columns so moose crops can be labeled first."""
    import pandas as pd
    from PIL import Image
    from tqdm import tqdm

    from .species import build_species, normalize_candidates

    df = pd.read_parquet(cfg.crops_index_path)
    candidates = normalize_candidates(candidates)
    clf = build_species(cfg)
    species, confs = [], []
    ids = df["crop_id"].tolist()
    for i in tqdm(range(0, len(ids), batch_size), desc="species"):
        ims = [Image.open(cfg.crops_dir / f"{c}.jpg").convert("RGB") for c in ids[i : i + batch_size]]
        for p in clf.classify(ims, candidates):
            species.append(p.species)
            confs.append(p.confidence)
    df["species"], df["species_conf"] = species, confs
    df.to_parquet(cfg.crops_index_path, index=False)
    return df
