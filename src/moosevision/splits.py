"""Site-level train/val/test assignment (never split frames of one site/event across sets)."""

from __future__ import annotations

import hashlib

from .config import SplitCfg


def site_split(site: int | None, cfg: SplitCfg) -> str:
    if site is None:
        return "train"
    if cfg.val_sites or cfg.test_sites:
        if site in cfg.test_sites:
            return "test"
        if site in cfg.val_sites:
            return "val"
        return "train"
    # Deterministic hash → [0, 1); stable across runs and machines.
    u = int(hashlib.md5(str(site).encode()).hexdigest()[:8], 16) / 0xFFFFFFFF
    if u < cfg.test_fraction:
        return "test"
    if u < cfg.test_fraction + cfg.val_fraction:
        return "val"
    return "train"
