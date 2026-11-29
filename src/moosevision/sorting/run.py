"""``moosevision sort``: label photos, group them into events, symlink them into the sorted tree."""

from __future__ import annotations

import json
import os
import sys
from collections import defaultdict
from datetime import datetime
from pathlib import Path

from ..config import Config
from ..index import parse_site
from .labeler import RawLabeler, fingerprint, labels_from_raw, model_name
from . import camtz
from .output import Placer, write_events_csv
from .rules import UNIDENTIFIED, UNSURE_DIR, carry_moose, fill_from_events, group_events, smooth
from .store import LabelStore

IMAGE_SUFFIXES = {".jpg", ".jpeg", ".png"}


def find_images(inputs: list[Path], exclude: Path | None) -> list[Path]:
    """Image files under inputs; skips symlinks, AppleDouble ``._*`` files and the output folder."""
    exclude = exclude.resolve() if exclude else None
    found: dict[Path, None] = {}
    for item in inputs:
        if item.is_file():
            if item.suffix.lower() in IMAGE_SUFFIXES and not item.name.startswith("._"):
                found[item] = None
            continue
        for root, dirs, files in os.walk(item):
            rootp = Path(root)
            if exclude and (rootp.resolve() == exclude or exclude in rootp.resolve().parents):
                dirs.clear()
                continue
            dirs.sort()
            for f in sorted(files):
                p = rootp / f
                if p.suffix.lower() in IMAGE_SUFFIXES and not f.startswith("._") and not p.is_symlink():
                    found[p] = None
    return list(found)


def site_of(path: Path) -> int | None:
    for part in path.parts:
        if (site := parse_site(part)) is not None:
            return site
    return None


def split_by_site(images: list[Path]) -> dict[int | None, list[Path]]:
    by_site: dict[int | None, list[Path]] = defaultdict(list)
    for p in images:
        by_site[site_of(p)].append(p)
    return dict(by_site)


def read_timestamps(images: list[Path]) -> tuple[list[tuple[Path, datetime]], list[Path]]:
    from ..exif import read_exif

    stamped, missing = [], []
    for path in images:
        ts = read_exif(str(path))["timestamp"]
        if ts is None:
            print(f"ERROR  {path}: cannot read capture time", file=sys.stderr)
            missing.append(path)
        else:
            stamped.append((path, ts))
    stamped.sort(key=lambda pt: (pt[1], str(pt[0])))
    return stamped, missing


def sort_photos(
    cfg: Config, images: list[Path], out_dir: Path, labels_path: Path | None = None,
    smoothing: bool = True, dry_run: bool = False, labels_only: bool = False, link_mode: str = "auto",
) -> int:
    """Sort one camera's photos into ``out_dir``. Returns the exit code (1 if any photo failed)."""
    from tqdm import tqdm

    photos, missing = read_timestamps(images)
    tz = camtz.parse(cfg.sort.camera_tz)
    store = LabelStore(labels_path or out_dir / "labels.jsonl", model_name(cfg), fingerprint(cfg), tz)

    raws: dict[Path, tuple[dict, bool]] = {}
    todo = []
    for path, _ in photos:
        raw = store.raw(path)
        if raw is not None:
            raws[path] = (raw, True)
        else:
            todo.append(path)

    failed: list[Path] = []
    if todo:
        labeler = RawLabeler(cfg)
        for path in tqdm(todo, desc="label", file=sys.stderr):
            try:
                raw = labeler(path)
            except Exception as exc:
                print(f"ERROR  {path}: {exc!r}", file=sys.stderr)
                failed.append(path)
                continue
            raws[path] = (raw, False)
            if not dry_run:
                store.append(path, raw)

    if labels_only:
        # e.g. the Windows/GPU run: fill the label store; `moosevision sort` in WSL makes the links.
        print(f"labelled {len(todo) - len(failed)} photo(s), {len(raws) - (len(todo) - len(failed))} already in "
              f"{store.path}; errors={len(failed) + len(missing)}", file=sys.stderr)
        return 1 if failed or missing else 0

    labels = {p: labels_from_raw(p, raw, cfg.sort, cached) for p, (raw, cached) in raws.items()}
    if smoothing:
        labels = smooth(labels, photos)
    labels = carry_moose(labels, photos, cfg.sort.carry_moose_secs)
    carried = sum(bool(r.carried) for r in labels.values())
    def grouped():
        return group_events([(p, t, labels[p].keywords if labels[p].has_animal else ())
                             for p, t in photos if p in labels])

    events = grouped()
    labels = fill_from_events(labels, events, cfg.sort.event_moose_min)
    from_event = sum(bool(r.from_event) for r in labels.values())
    if from_event:
        events = grouped()
    event_of = {p: e for e in events for p in e.photos}
    unsure = [p for p, _ in photos if p in labels and labels[p].keywords == (UNIDENTIFIED,)]

    for path, _ in photos:
        if (r := labels.get(path)) is None:
            continue
        e = event_of.get(path)
        note = "  (smoothed: " + ",".join(r.smoothed) + " in neighbouring frame)" if r.smoothed else ""
        if r.carried:
            note += "  (carried: " + ",".join(r.carried) + " from previous photo)"
        if r.from_event:
            note += "  (from event: " + ",".join(r.from_event) + ")"
        print(f"{e.folder if e else '(no event)':<40} {','.join(r.keywords):<18} "
              f"{'cached' if r.cached else 'model':<6} {path}{note}")

    if not dry_run:
        out_dir.mkdir(parents=True, exist_ok=True)
        store.save(labels)
        placer = Placer(out_dir, link_mode)
        for e in events:
            for p in e.photos:
                placer.place(out_dir / e.folder, p)
        for p in unsure:
            placer.place(out_dir / UNSURE_DIR, p)
        if pruned := placer.finish({p.resolve() for p in labels}):
            print(f"removed {pruned} photo link(s) left from an earlier run in folders that no longer apply",
                  file=sys.stderr)
        if placer.used:
            print("placed photos as: " + ", ".join(f"{n} {how}s" for how, n in placer.used.items()), file=sys.stderr)
        unsure_set = set(unsure)
        with open(out_dir / "results.jsonl", "w") as log:
            for path, taken in photos:
                if (r := labels.get(path)) is None:
                    continue
                e = event_of.get(path)
                log.write(json.dumps({
                    "path": str(path), "taken": camtz.stamp(taken, tz),
                    "event_folder": e.folder if e else None, "event": e.name if e else None,
                    "labels": list(r.keywords), "unsure": path in unsure_set, "probabilities": r.probabilities,
                    "smoothed": list(r.smoothed), "carried": list(r.carried), "from_event": list(r.from_event), "cached": r.cached, "identify": "moosevision",
                    "model": store.model, "input_tokens": None,
                }) + "\n")
        write_events_csv(out_dir, events, labels, tz)

    by_type = {t: sum(e.type == t for e in events) for t in ("moose", "mixed", "other")}
    dropped = sum(not r.has_animal for r in labels.values())
    print(f"\n{len(events)} event(s) (moose={by_type['moose']} mixed={by_type['mixed']} "
          f"other={by_type['other']})  photos in events={len(event_of)}  unsure={len(unsure)}  "
          f"no animal (dropped)={dropped}  smoothed={sum(bool(r.smoothed) for r in labels.values())}  "
          f"carried={carried}  from event={from_event}  errors={len(failed) + len(missing)}", file=sys.stderr)
    if failed:
        print(f"{len(failed)} photo(s) weren't labelled, so events around them may be split. "
              "Run again to retry them; labelled photos come from the label store.", file=sys.stderr)
    return 1 if failed or missing else 0
