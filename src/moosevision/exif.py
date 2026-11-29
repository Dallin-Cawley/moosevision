"""Read capture timestamps (and GPS) from EXIF. Resumable; I/O bound so threaded."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

EXIF_IFD = 0x8769
GPS_IFD = 0x8825
TAG_DATETIME = 306
TAG_DATETIME_ORIGINAL = 36867


def _dms_to_deg(dms, ref) -> float | None:
    try:
        d, m, s = (float(x) for x in dms)
    except (TypeError, ValueError):
        return None
    deg = d + m / 60 + s / 3600
    return -deg if ref in ("S", "W") else deg


def read_exif(path: str) -> dict:
    from PIL import Image

    out = {"path": path, "timestamp": None, "lat": None, "lon": None}
    try:
        with Image.open(path) as im:  # header only; pixels are never decoded
            exif = im.getexif()
            raw = exif.get_ifd(EXIF_IFD).get(TAG_DATETIME_ORIGINAL) or exif.get(TAG_DATETIME)
            if raw:
                out["timestamp"] = datetime.strptime(str(raw).strip("\x00 "), "%Y:%m:%d %H:%M:%S")
            gps = exif.get_ifd(GPS_IFD)
            if gps:
                out["lat"] = _dms_to_deg(gps.get(2), gps.get(1))
                out["lon"] = _dms_to_deg(gps.get(4), gps.get(3))
    except Exception:  # corrupt/truncated frames are common on trail cams
        pass
    return out


def extract_exif(paths: list[str], out_path: Path, workers: int = 16, flush_every: int = 20_000) -> None:
    import pandas as pd
    from tqdm import tqdm

    done: set[str] = set()
    existing = None
    if out_path.exists():
        existing = pd.read_parquet(out_path)
        done = set(existing["path"])
    todo = [p for p in paths if p not in done]

    frames = [existing] if existing is not None else []
    buf: list[dict] = []

    def flush() -> None:
        if buf:
            frames.append(pd.DataFrame(buf))
            buf.clear()
        pd.concat(frames, ignore_index=True).to_parquet(out_path, index=False)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(workers) as pool:
        for i, rec in enumerate(tqdm(pool.map(read_exif, todo), total=len(todo), desc="exif"), 1):
            buf.append(rec)
            if i % flush_every == 0:
                flush()
    flush()
