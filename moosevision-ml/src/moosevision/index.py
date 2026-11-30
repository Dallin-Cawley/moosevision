"""Build a manifest of every frame in the camera-trap archive.

Layout observed under ``data_root``::

    Site 17/17.10.29.2024/STC_0001.JPG                   raw deployment
    Site 17/17.10.29.2024_Filtered/STC_0001.JPG          reviewer-kept copy (byte-identical)
    Site 19/19.11.18.2024/100STLTH/STC_0001.JPG          raw, nested card folders
    Site 17/2025-2026/17.10.2.2025_filteredSP/...        season grouping + annotator initials

Filtered folders are named inconsistently (``_Filtered``, ``(Filtered_EB)``,
``100STLTH_filteredEJ``, ...), so instead of parsing their names we match a
filtered copy to its raw frame by ``(deployment, filename, file size)``, which is
effectively unique within a deployment.

Each raw frame gets a ``filter_label``:

* ``kept``       – a reviewer copied it into a filtered folder
* ``dropped``    – its raw folder was reviewed (has ≥1 kept frame from a reliable
                   filtered folder) but this frame wasn't kept
* ``unreviewed`` – no reliable evidence either way
"""

from __future__ import annotations

import os
import re
from collections.abc import Iterator
from dataclasses import asdict, dataclass
from pathlib import Path

SITE_RE = re.compile(r"^site\s*(\d+)$", re.IGNORECASE)
DEPLOYMENT_RE = re.compile(r"^(\d+)\.(\d{1,2})\.(\d{1,2})\.(\d{4}|\d{2})(?!\d)")
FILTER_RE = re.compile(r"filter", re.IGNORECASE)
IMAGE_EXTS = {".jpg", ".jpeg"}


def is_image_name(name: str) -> bool:
    """JPEGs only; skips macOS AppleDouble metadata files (``._STC_0001.JPG``)."""
    return not name.startswith("._") and os.path.splitext(name)[1].lower() in IMAGE_EXTS


@dataclass
class FileRecord:
    path: str          # absolute path
    rel_path: str      # relative to data_root
    site: int | None
    deployment: str    # e.g. "17.10.29.2024"; falls back to the parent dir
    raw_dir: str       # directory relative to data_root
    filename: str
    size: int
    is_filtered_copy: bool
    filter_reliable: bool


def parse_site(part: str) -> int | None:
    m = SITE_RE.match(part.strip())
    return int(m.group(1)) if m else None


def parse_deployment(dir_parts: list[str]) -> str | None:
    """First directory component that looks like ``<site>.<m>.<d>.<yyyy>`` (or ``.<yy>``).

    Two-digit years are normalized (``6.3.7.26`` → ``6.3.7.2026``) so ids are consistent.
    """
    for part in dir_parts:
        m = DEPLOYMENT_RE.match(part.strip())
        if m:
            site, month, day, year = m.groups()
            return f"{site}.{month}.{day}.{'20' + year if len(year) == 2 else year}"
    return None


def classify_dir(dir_parts: list[str], unreliable_patterns: list[str]) -> tuple[bool, bool]:
    """Return ``(is_filtered_copy, filter_reliable)`` for a directory path."""
    filtered_parts = [p for p in dir_parts if FILTER_RE.search(p)]
    if not filtered_parts:
        return False, True
    unreliable = any(
        re.search(re.escape(pat), part, re.IGNORECASE)
        for part in filtered_parts
        for pat in unreliable_patterns
    )
    return True, not unreliable


def iter_files(data_root: Path, unreliable_patterns: list[str]) -> Iterator[FileRecord]:
    """Walk ``data_root`` with scandir (one stat per file) and yield image records."""
    stack = [data_root]
    while stack:
        current = stack.pop()
        try:
            entries = list(os.scandir(current))
        except PermissionError:
            continue
        rel_dir = Path(current).relative_to(data_root)
        dir_parts = list(rel_dir.parts)
        site = parse_site(dir_parts[0]) if dir_parts else None
        deployment = parse_deployment(dir_parts) or rel_dir.as_posix()
        is_copy, reliable = classify_dir(dir_parts, unreliable_patterns)
        for entry in entries:
            if entry.is_dir(follow_symlinks=False):
                stack.append(Path(entry.path))
            elif is_image_name(entry.name):
                yield FileRecord(
                    path=entry.path,
                    rel_path=(rel_dir / entry.name).as_posix(),
                    site=site,
                    deployment=deployment,
                    raw_dir=rel_dir.as_posix(),
                    filename=entry.name,
                    size=entry.stat(follow_symlinks=False).st_size,
                    is_filtered_copy=is_copy,
                    filter_reliable=reliable,
                )


def match_key(rec: FileRecord) -> tuple[str, str, int]:
    return (rec.deployment, rec.filename.upper(), rec.size)


def assign_labels(records: list[FileRecord]) -> list[dict]:
    """Collapse raw frames + filtered copies into one row per unique frame."""
    raw = [r for r in records if not r.is_filtered_copy]
    copies = [r for r in records if r.is_filtered_copy]

    kept_any: dict[tuple, FileRecord] = {match_key(c): c for c in copies}
    kept_reliable = {match_key(c) for c in copies if c.filter_reliable}

    raw_keys = set()
    reviewed_dirs = set()
    for r in raw:
        k = match_key(r)
        raw_keys.add(k)
        if k in kept_reliable:
            reviewed_dirs.add(r.raw_dir)

    rows = []
    for r in raw:
        k = match_key(r)
        if k in kept_any:
            label = "kept"
        elif r.raw_dir in reviewed_dirs:
            label = "dropped"
        else:
            label = "unreviewed"
        row = asdict(r)
        row["filter_label"] = label
        row["filtered_dir"] = str(Path(kept_any[k].rel_path).parent) if k in kept_any else None
        row["raw_missing"] = False
        rows.append(row)

    # Filtered copies whose raw original is gone (e.g. "photos deleted by mistake").
    for k, c in kept_any.items():
        if k not in raw_keys:
            row = asdict(c)
            row["filter_label"] = "kept"
            row["filtered_dir"] = str(Path(c.rel_path).parent)
            row["raw_missing"] = True
            rows.append(row)
    return rows


def build_manifest(data_root: Path, out_path: Path, unreliable_patterns: list[str]) -> "pd.DataFrame":  # noqa: F821
    import pandas as pd
    from tqdm import tqdm

    records = list(tqdm(iter_files(data_root, unreliable_patterns), desc="scanning", unit="img"))
    rows = assign_labels(records)
    df = pd.DataFrame(rows).sort_values(["site", "deployment", "rel_path"], ignore_index=True)
    df["site"] = df["site"].astype("Int64")
    out_path.parent.mkdir(parents=True, exist_ok=True)
    df.to_parquet(out_path, index=False)
    return df
