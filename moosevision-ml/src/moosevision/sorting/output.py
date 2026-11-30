"""The sorted folder tree, as in moose-identifier SORTING_RULES.md section 3.

    sorted/
    ├── labels.jsonl
    ├── results.jsonl
    ├── events.csv
    ├── links.json              # what this tool placed where (so re-runs can tidy up in any link mode)
    ├── 2024-10-30_162804_moose-deer/
    │   └── STC_3120.JPG -> /…/STC_3120.JPG
    └── unsure/                 # photos with an animal none of the six explains

Photos are placed without copying wherever the OS allows it, so the tree is the same
on Linux and Windows:

- ``symlink``: Linux/macOS always; Windows with Developer Mode or as administrator.
- ``hardlink``: Windows without symlink rights, when photos and output are on the same
  drive. Looks like a normal file, takes no extra space; deleting it never affects the original.
- ``copy``: the last resort (e.g. output on another drive). Takes space.

``auto`` (default) tries them in that order and remembers what worked.
"""

from __future__ import annotations

import csv
import hashlib
import json
import os
import shutil
import sys
from pathlib import Path

from . import camtz
from .rules import ANIMALS, UNIDENTIFIED, Event, PhotoLabels

LINK_MODES = ("auto", "symlink", "hardlink", "copy")
MANIFEST = "links.json"


class Placer:
    """Places photos into the output tree and keeps ``links.json`` (link → original)."""

    def __init__(self, out_dir: Path, mode: str = "auto"):
        if mode not in LINK_MODES:
            raise ValueError(f"link mode must be one of {LINK_MODES}, not {mode!r}")
        self.out_dir = out_dir
        self.mode = mode
        self._order = ["symlink", "hardlink", "copy"] if mode == "auto" else [mode]
        self.used: dict[str, int] = {}
        path = out_dir / MANIFEST
        self.previous: dict[str, str] = json.loads(path.read_text()) if path.exists() else {}
        self.placed: dict[str, str] = {}

    def _rel(self, link: Path) -> str:
        return link.relative_to(self.out_dir).as_posix()

    def _already(self, link: Path, target: Path) -> bool:
        if link.is_symlink():
            return link.resolve() == target
        if not link.exists():
            return False
        if self.previous.get(self._rel(link)) == str(target):
            return True
        try:
            return os.path.samefile(link, target)  # a hard link to the original
        except OSError:
            return False

    def _make(self, link: Path, target: Path) -> None:
        last_error: OSError | None = None
        for i, how in enumerate(self._order):
            try:
                if how == "symlink":
                    link.symlink_to(target)
                elif how == "hardlink":
                    os.link(target, link)
                else:
                    shutil.copy2(target, link)
            except OSError as exc:
                last_error = exc
                continue
            if i and self.mode == "auto":  # don't keep retrying a method that failed
                failed, self._order = self._order[:i], self._order[i:]
                print(f"note: can't create {'/'.join(failed)}s here ({last_error.strerror or last_error}); "
                      f"using {how}s instead", file=sys.stderr)
            self.used[how] = self.used.get(how, 0) + 1
            return
        raise last_error or OSError(f"could not place {target}")

    def place(self, folder: Path, photo: Path) -> Path:
        """Put the photo in folder; a different photo with the same name gets ``-<sha1[:8]>``."""
        target = photo.resolve()
        folder.mkdir(parents=True, exist_ok=True)
        link = folder / target.name
        if not self._already(link, target) and (link.exists() or link.is_symlink()):
            tag = hashlib.sha1(str(target).encode()).hexdigest()[:8]
            link = folder / f"{target.stem}-{tag}{target.suffix}"
        if not self._already(link, target):
            self._make(link, target)
        self.placed[self._rel(link)] = str(target)
        return link

    def finish(self, photos: set[Path]) -> int:
        """Remove what earlier runs placed for these photos but this run didn't, drop empty
        folders, and save links.json. Only photos sorted in this run are touched."""
        photo_strs = {str(p) for p in photos}
        removed = 0
        for rel, src in self.previous.items():
            if rel not in self.placed and src in photo_strs:
                p = self.out_dir / rel
                if p.is_symlink() or p.exists():
                    p.unlink()
                    removed += 1
        # symlinks from runs before links.json existed
        for link in sorted(self.out_dir.rglob("*")):
            if link.is_symlink() and self._rel(link) not in self.placed and link.resolve() in photos:
                link.unlink()
                removed += 1
        for folder in sorted((d for d in self.out_dir.rglob("*") if d.is_dir() and not d.is_symlink()),
                             key=lambda d: len(d.parts), reverse=True):
            if not any(folder.iterdir()):
                folder.rmdir()
        kept = {rel: src for rel, src in self.previous.items()
                if src not in photo_strs and (self.out_dir / rel).exists()}
        tmp = self.out_dir / (MANIFEST + ".part")
        tmp.write_text(json.dumps({**kept, **self.placed}, indent=0, sort_keys=True))
        tmp.replace(self.out_dir / MANIFEST)
        return removed


def write_events_csv(out_dir: Path, events: list[Event], labels: dict[Path, PhotoLabels], tz=None) -> None:
    columns = [*ANIMALS, UNIDENTIFIED]
    with open(out_dir / "events.csv", "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["folder", "name", "type", "start", "end", "photos", *columns])
        for e in events:
            counts = {a: sum(a in labels[p].keywords for p in e.photos) for a in columns}
            w.writerow([e.folder, e.name, e.type, camtz.stamp(e.start, tz), camtz.stamp(e.end, tz),
                        len(e.photos), *(counts[a] for a in columns)])
