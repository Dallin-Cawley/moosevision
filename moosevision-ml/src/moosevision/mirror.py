"""Mirror reviewer-kept (filtered) frames to local disk, downscaled, keeping EXIF.

The source drive isn't always mounted and full-size copies don't fit on the
local disk, so frames are resized to ``max_width`` (2688 → 1600 px, q85: ~0.57 MB vs 2.4 MB) and
re-encoded. That's still above MegaDetector's 1280 px input. Relative paths are
preserved, so the indexer works on the mirror unchanged, and the info bar scales
with the image, so ``image.info_bar_fraction`` stays valid.

Resumable: existing destination files are skipped, and writes go through a
temp file + rename, so an interrupted run never leaves a truncated JPEG.
"""

from __future__ import annotations

import os
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from .index import FILTER_RE, is_image_name


def find_filtered_images(src_root: Path, exclude_patterns: list[str]) -> list[Path]:
    """Relative paths of images inside any ``*filtered*`` directory not matching an exclude pattern."""
    out: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(src_root):
        rel = Path(dirpath).relative_to(src_root)
        parts = rel.parts
        if any(pat.lower() in p.lower() for p in parts for pat in exclude_patterns):
            dirnames.clear()
            continue
        if not any(FILTER_RE.search(p) for p in parts):
            continue
        out.extend(rel / f for f in filenames if is_image_name(f))
    return sorted(out)


def mirror_one(args: tuple[str, str, int, int]) -> tuple[str, str | None]:
    src, dst, max_width, quality = args
    from PIL import Image

    if os.path.exists(dst) and os.path.getsize(dst) > 0:
        return src, None
    try:
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        with Image.open(src) as im:
            exif = im.info.get("exif")
            im = im.convert("RGB")
            if im.width > max_width:
                im = im.resize((max_width, round(im.height * max_width / im.width)), Image.Resampling.LANCZOS)
            tmp = dst + ".part"
            im.save(tmp, "JPEG", quality=quality, exif=exif or b"", optimize=True)
        os.replace(tmp, dst)
        st = os.stat(src)
        os.utime(dst, (st.st_atime, st.st_mtime))
        return src, None
    except Exception as exc:  # corrupt/truncated frames: record and move on
        return src, repr(exc)


def mirror_filtered(
    src_root: Path,
    dst_root: Path,
    exclude_patterns: list[str],
    max_width: int = 1600,
    quality: int = 85,
    workers: int | None = None,
) -> list[tuple[str, str]]:
    from tqdm import tqdm

    rels = find_filtered_images(src_root, exclude_patterns)
    print(f"{len(rels)} filtered images under {src_root}")
    jobs = [(str(src_root / r), str(dst_root / r), max_width, quality) for r in rels]
    failures: list[tuple[str, str]] = []
    with ProcessPoolExecutor(workers or os.cpu_count()) as pool:
        for src, err in tqdm(pool.map(mirror_one, jobs, chunksize=16), total=len(jobs), desc="mirror", mininterval=30):
            if err:
                failures.append((src, err))
    if failures:
        log = dst_root / "mirror_failures.tsv"
        log.write_text("".join(f"{s}\t{e}\n" for s, e in failures))
        print(f"{len(failures)} failures logged to {log}")
    return failures
