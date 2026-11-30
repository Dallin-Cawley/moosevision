"""Batch detection over the manifest, written as resumable parquet shards."""

from __future__ import annotations

from pathlib import Path

from ..config import Config
from ..imaging import load_image
from .base import build_detector


def processed_paths(shard_dir: Path) -> set[str]:
    import pandas as pd

    done: set[str] = set()
    for shard in sorted(shard_dir.glob("shard_*.parquet")):
        done.update(pd.read_parquet(shard, columns=["path"])["path"])
    return done


def load_detections(shard_dir: Path):
    import pandas as pd

    shards = sorted(shard_dir.glob("shard_*.parquet"))
    if not shards:
        raise FileNotFoundError(f"no detection shards in {shard_dir}; run `moosevision detect` first")
    return pd.concat([pd.read_parquet(s) for s in shards], ignore_index=True)


def run_detection(cfg: Config, paths: list[str], prompts: list[str] | None = None, shard_size: int = 500) -> None:
    """Every processed image gets ≥1 row; ``det_idx == -1`` marks "no detections"."""
    import pandas as pd
    from tqdm import tqdm

    shard_dir = cfg.detections_dir
    shard_dir.mkdir(parents=True, exist_ok=True)
    done = processed_paths(shard_dir)
    todo = [p for p in paths if p not in done]
    if not todo:
        print("nothing to do")
        return
    next_shard = len(list(shard_dir.glob("shard_*.parquet")))
    detector = build_detector(cfg.detector, cfg.onnx_dir, cfg.onnx)

    buf: list[dict] = []

    def flush() -> None:
        nonlocal next_shard
        if buf:
            pd.DataFrame(buf).to_parquet(shard_dir / f"shard_{next_shard:06d}.parquet", index=False)
            next_shard += 1
            buf.clear()

    for i, path in enumerate(tqdm(todo, desc="detect"), 1):
        try:
            img = load_image(path, cfg.image.info_bar_fraction)
            dets = detector.detect(img, prompts)
        except Exception as exc:  # keep going; record the failure
            buf.append({"path": path, "det_idx": -1, "label": None, "confidence": None,
                        "x0": None, "y0": None, "x1": None, "y1": None, "error": repr(exc)})
            continue
        if not dets:
            buf.append({"path": path, "det_idx": -1, "label": None, "confidence": None,
                        "x0": None, "y0": None, "x1": None, "y1": None, "error": None})
        for j, d in enumerate(dets):
            x0, y0, x1, y1 = d.box
            buf.append({"path": path, "det_idx": j, "label": d.label, "confidence": d.confidence,
                        "x0": x0, "y0": y0, "x1": x1, "y1": y1, "error": None})
        if i % shard_size == 0:
            flush()
    flush()
