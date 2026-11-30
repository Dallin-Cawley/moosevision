"""``labels.jsonl``: the label store and cache, keyed by the SHA-256 of each photo's bytes.

Same role and record shape as moose-identifier's store. ``questions`` holds the
fingerprint of the models/prompts (see ``labeler.fingerprint``); ``raw`` holds the
model output, so changing a threshold or the smoothing rule needs no new model runs.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from . import camtz
from .rules import PhotoLabels


class LabelStore:
    def __init__(self, path: Path, model: str, fingerprint: str, tz=None):
        self.tz = tz  # camera time zone (camtz.parse), for the "time" field
        self.path = path
        self.model = model
        self.fingerprint = fingerprint
        self._by_sha: dict[str, dict] = {}
        self._sha_cache: dict[tuple[str, int, int], str] = {}
        if path.exists():
            for line in path.read_text().splitlines():
                if line.strip():
                    entry = json.loads(line)
                    self._by_sha[entry["sha256"]] = entry
                    self._sha_cache[(entry["path"], entry["size"], entry["mtime_ns"])] = entry["sha256"]

    def sha256(self, photo: Path) -> str:
        resolved = photo.resolve()
        st = resolved.stat()
        key = (str(resolved), st.st_size, st.st_mtime_ns)
        if key not in self._sha_cache:
            h = hashlib.sha256()
            with open(resolved, "rb") as f:
                for chunk in iter(lambda: f.read(1 << 20), b""):
                    h.update(chunk)
            self._sha_cache[key] = h.hexdigest()
        return self._sha_cache[key]

    def raw(self, photo: Path) -> dict | None:
        """Cached model output for this photo, if made by the current models/prompts."""
        entry = self._by_sha.get(self.sha256(photo))
        if entry and entry.get("model") == self.model and entry.get("questions") == self.fingerprint:
            return entry["raw"]
        return None

    def _entry(self, photo: Path, raw: dict, labels: PhotoLabels | None) -> dict:
        resolved = photo.resolve()
        st = resolved.stat()
        entry = {
            "sha256": self.sha256(photo), "path": str(resolved), "size": st.st_size, "mtime_ns": st.st_mtime_ns,
            "model": self.model, "questions": self.fingerprint, "raw": raw,
            "probabilities": labels.probabilities if labels else None,
            "labels": list(labels.keywords) if labels else None,
            "time": camtz.now(self.tz),
        }
        # Labels a person gave this photo (moose-review) outlive any re-run, and win.
        manual = (self._by_sha.get(entry["sha256"]) or {}).get("manual")
        if manual:
            entry["labels"], entry["manual"] = manual["labels"], manual
        return entry

    def append(self, photo: Path, raw: dict) -> None:
        """Write as soon as a photo is labelled, so an interrupted run keeps its work."""
        entry = self._entry(photo, raw, None)
        self._by_sha[entry["sha256"]] = entry
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with open(self.path, "a") as f:
            f.write(json.dumps(entry) + "\n")

    def save(self, labels: dict[Path, PhotoLabels]) -> None:
        """Rewrite with one line per photo, including final (smoothed) labels."""
        for photo, lab in labels.items():
            sha = self.sha256(photo)
            if sha in self._by_sha:
                self._by_sha[sha] = self._entry(photo, self._by_sha[sha].get("raw"), lab)
        tmp = self.path.with_suffix(".jsonl.part")
        tmp.write_text("".join(json.dumps(e) + "\n" for e in self._by_sha.values()))
        tmp.replace(self.path)
