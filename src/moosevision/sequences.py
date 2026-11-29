"""Group frames into motion-trigger events ("sequences").

Sequences matter for two reasons: splits must never put frames from the same
event on both sides, and labeling/training should sample a few frames per event
rather than 30 near-duplicates.
"""

from __future__ import annotations

from datetime import datetime


def assign_sequence_ids(
    deployments: list[str],
    timestamps: list[datetime | None],
    max_gap_seconds: float,
) -> list[str]:
    """Return a sequence id per frame. Inputs must be pre-sorted by (deployment, time).

    Frames without a timestamp each become their own sequence.
    """
    ids: list[str] = []
    counter: dict[str, int] = {}
    prev_dep: str | None = None
    prev_ts: datetime | None = None
    for dep, ts in zip(deployments, timestamps, strict=True):
        new = (
            dep != prev_dep
            or ts is None
            or prev_ts is None
            or (ts - prev_ts).total_seconds() > max_gap_seconds
        )
        if new:
            counter[dep] = counter.get(dep, -1) + 1
        ids.append(f"{dep}#{counter[dep]:05d}")
        prev_dep, prev_ts = dep, ts
    return ids


def build_sequences(manifest_path, exif_path, out_path, max_gap_seconds: float):
    import pandas as pd

    df = pd.read_parquet(manifest_path, columns=["path", "deployment", "rel_path"])
    ex = pd.read_parquet(exif_path, columns=["path", "timestamp"])
    df = df.merge(ex, on="path", how="inner")  # only frames whose EXIF was read
    df = df.sort_values(["deployment", "timestamp", "rel_path"], na_position="last", ignore_index=True)
    ts = [None if pd.isna(t) else t.to_pydatetime() for t in df["timestamp"]]
    df["sequence_id"] = assign_sequence_ids(df["deployment"].tolist(), ts, max_gap_seconds)
    df[["path", "timestamp", "sequence_id"]].to_parquet(out_path, index=False)
    return df
