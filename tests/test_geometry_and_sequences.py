from datetime import datetime, timedelta

from moosevision.config import SplitCfg
from moosevision.imaging import padded_square_box
from moosevision.labeling import parse_export
from moosevision.sequences import assign_sequence_ids
from moosevision.species import normalize_candidates
from moosevision.splits import site_split


def test_sequences_split_on_gap_and_deployment():
    t0 = datetime(2024, 10, 5, 16, 9)
    deps = ["a", "a", "a", "b", "b"]
    ts = [t0, t0 + timedelta(seconds=5), t0 + timedelta(minutes=10), t0, None]
    assert assign_sequence_ids(deps, ts, 30) == ["a#00000", "a#00000", "a#00001", "b#00000", "b#00001"]


def test_padded_square_box_stays_in_bounds():
    w, h = 2688, 1420
    # Box touching the right edge: square is shifted left, not shrunk.
    x0, y0, x1, y1 = padded_square_box((0.9, 0.4, 1.0, 0.6), w, h, 0.15)
    assert 0 <= x0 < x1 <= w and 0 <= y0 < y1 <= h
    assert x1 - x0 == y1 - y0
    assert x1 == w
    # Huge box is capped at image height.
    x0, y0, x1, y1 = padded_square_box((0.0, 0.0, 1.0, 1.0), w, h, 0.15)
    assert (y0, y1) == (0, h) and x1 - x0 == h


def test_site_split_explicit_and_hashed():
    cfg = SplitCfg(val_sites=[3], test_sites=[12])
    assert [site_split(s, cfg) for s in (3, 12, 1)] == ["val", "test", "train"]
    hashed = SplitCfg()
    assert site_split(7, hashed) == site_split(7, hashed)  # deterministic
    assert {site_split(s, hashed) for s in range(200)} == {"train", "val", "test"}


def test_normalize_candidates_always_has_moose_first():
    assert normalize_candidates(["Elk", "moose", " mule deer ", ""]) == ["moose", "elk", "mule deer"]


def test_parse_label_studio_export():
    export = [
        {"data": {"crop_id": "abc"}, "annotations": [{
            "updated_at": "2026-01-02",
            "result": [
                {"from_name": "species_check", "value": {"choices": ["moose"]}},
                {"from_name": "behavior", "value": {"choices": ["browsing"]}},
            ],
        }]},
        {"data": {"crop_id": "skipped"}, "annotations": [{"was_cancelled": True, "result": []}]},
    ]
    assert parse_export(export) == [
        {"crop_id": "abc", "species_check": "moose", "behavior": "browsing", "notes": None}
    ]
