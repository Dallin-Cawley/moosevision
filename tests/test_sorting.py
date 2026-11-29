"""Sorting must match moose-identifier's SORTING_RULES.md (events, names, folder tree)."""

import csv
import json
from datetime import datetime, timedelta
from pathlib import Path

import pytest

from moosevision.config import Config, SortCfg
from moosevision.sorting import run as sort_run
from moosevision.sorting import camtz
from moosevision.sorting.labeler import labels_from_raw
from moosevision.sorting.rules import (
    MOOSE, NO_ANIMAL, UNIDENTIFIED, WINDOW, PhotoLabels, carry_moose, event_name, fill_from_events, group_events, smooth,
)

T0 = datetime(2024, 10, 30, 16, 28, 4)


def at(minutes: float) -> datetime:
    return T0 + timedelta(minutes=minutes)


# --- events (SORTING_RULES.md 2.1-2.3) ---------------------------------------------------

def test_window_is_ten_minutes():
    assert WINDOW == timedelta(minutes=10)


def test_no_gap_reaching_ten_minutes_is_one_event():
    ev = group_events([(Path("a"), at(0), ["moose"]), (Path("b"), at(9 + 59 / 60), ["moose"]),
                       (Path("c"), at(19 + 58 / 60), ["moose"])])
    assert len(ev) == 1


def test_exactly_ten_minutes_is_a_gap():
    assert len(group_events([(Path("a"), at(0), ["moose"]), (Path("b"), at(10), ["moose"])])) == 2


def test_empty_frames_dont_keep_an_event_open():
    ev = group_events([(Path("a"), at(0), ["moose"]), (Path("e1"), at(5), []),
                       (Path("e2"), at(12), []), (Path("b"), at(14), ["moose"])])
    assert [e.photos for e in ev] == [(Path("a"),), (Path("b"),)]


def test_no_maximum_length():
    ev = group_events([(Path(str(i)), at(5 * i), ["moose"]) for i in range(36)])
    assert len(ev) == 1 and ev[0].end - ev[0].start == timedelta(hours=2, minutes=55)


def test_input_order_does_not_matter():
    photos = [(Path("b"), at(3), ["deer"]), (Path("a"), at(0), ["moose"])]
    assert group_events(photos) == group_events(photos[::-1])


@pytest.mark.parametrize("animals,name", [
    (["moose"], "moose"),
    (["deer", "moose"], "moose-deer"),
    (["elk", "moose", "dog", "human"], "moose-human-dog-elk"),
    (["dog", "human"], "human-dog"),
    (["unidentified"], "unidentified"),
    (["moose", "unidentified"], "moose"),
])
def test_event_name(animals, name):
    assert event_name(animals) == name


def test_worked_example():
    ev = group_events([
        (Path("moose1"), at(0), ["moose"]), (Path("deer"), at(3), ["deer"]),
        (Path("empty"), at(9), []), (Path("moose2"), at(14), ["moose"]),
        (Path("blurry"), at(16), []), (Path("walker"), at(40), ["human", "dog"]),
    ])
    assert [(e.folder, e.type, len(e.photos)) for e in ev] == [
        ("2024-10-30_162804_moose-deer", "mixed", 2),
        ("2024-10-30_164204_moose", "moose", 1),
        ("2024-10-30_170804_human-dog", "other", 1),
    ]


# --- labels and smoothing (1.2, 1.3) -------------------------------------------------------

CFG = SortCfg(animal_threshold=0.4, other_min_confidence=0.5, unsettled_min=0.2, smooth_min_moose=0.1)


def animal(conf, **species):
    return {"label": "animal", "confidence": conf, "box": [0, 0, 1, 1], "species": species}


def test_moose_needs_only_be_the_top_species():
    lab = labels_from_raw(Path("p"), {"detections": [animal(0.9, moose=0.45, deer=0.40, elk=0.15)]}, CFG)
    assert lab.keywords == ("moose",)


def test_other_animals_need_confidence_else_unidentified():
    lab = labels_from_raw(Path("p"), {"detections": [animal(0.9, deer=0.45, moose=0.05, elk=0.5)]}, CFG)
    assert lab.keywords == ("elk",)
    lab = labels_from_raw(Path("p"), {"detections": [animal(0.9, deer=0.45, moose=0.15, coyote=0.4)]}, CFG)
    assert lab.keywords == (UNIDENTIFIED,) and lab.unsettled == ("deer", "moose")
    lab = labels_from_raw(Path("p"), {"detections": [animal(0.9, raccoon=0.8, moose=0.05)]}, CFG)
    assert lab.keywords == (UNIDENTIFIED,) and lab.has_animal


def test_person_box_is_human_and_counts_as_animal_activity():
    lab = labels_from_raw(Path("p"), {"detections": [{"label": "person", "confidence": 0.8, "box": [0, 0, 1, 1]}]}, CFG)
    assert lab.keywords == ("human",) and lab.has_animal


def test_weak_or_vehicle_detections_are_no_animal():
    lab = labels_from_raw(Path("p"), {"detections": [
        animal(0.3, moose=0.9), {"label": "vehicle", "confidence": 0.9, "box": [0, 0, 1, 1]}]}, CFG)
    assert lab.keywords == (NO_ANIMAL,) and not lab.has_animal


def test_smoothing_confirms_from_direct_neighbour_and_never_chains():
    raw_moose = {"detections": [animal(0.9, moose=0.8, deer=0.2)]}
    raw_rear = {"detections": [animal(0.9, deer=0.6, moose=0.3)]}
    a, b, c = Path("a"), Path("b"), Path("c")
    labels = {a: labels_from_raw(a, raw_moose, CFG), b: labels_from_raw(b, raw_rear, CFG),
              c: labels_from_raw(c, raw_rear, CFG)}
    out = smooth(labels, [(a, at(0)), (b, at(1)), (c, at(2))])
    assert out[b].keywords == ("deer", "moose") and out[b].smoothed == (MOOSE,)
    assert out[c].keywords == ("deer",)  # b was only unsettled: additions never chain


def test_smoothing_needs_neighbour_within_window():
    a, b = Path("a"), Path("b")
    labels = {a: PhotoLabels(a, True, confirmed=("moose",)), b: PhotoLabels(b, True, unsettled=("moose",))}
    assert smooth(labels, [(a, at(0)), (b, at(10))])[b].smoothed == ()


# --- end to end: the folder tree (section 3) ---------------------------------------------

def make_photo(path: Path, taken: datetime | None):
    from PIL import Image

    path.parent.mkdir(parents=True, exist_ok=True)
    exif = Image.Exif()
    if taken:
        exif[306] = taken.strftime("%Y:%m:%d %H:%M:%S")
    Image.new("RGB", (32, 24), (len(path.name) * 7 % 255, 90, 40)).save(path, exif=exif)
    return path


@pytest.fixture
def fake_models(monkeypatch):
    """Raw model output keyed by filename stem prefix; counts calls."""
    calls = []
    outputs = {
        "moose": {"detections": [animal(0.95, moose=0.9, deer=0.05)]},
        "deer": {"detections": [animal(0.9, deer=0.8, moose=0.05)]},
        "rear": {"detections": [animal(0.9, deer=0.45, moose=0.3, raccoon=0.25)]},  # SORTING_RULES 1.3 frame b
        "coon": {"detections": [animal(0.9, raccoon=0.9, moose=0.01)]},
        "walker": {"detections": [{"label": "person", "confidence": 0.9, "box": [0, 0, 1, 1]},
                                  animal(0.8, dog=0.96, moose=0.01)]},
        "empty": {"detections": []},
    }

    class FakeLabeler:
        def __init__(self, cfg):
            pass

        def __call__(self, path):
            calls.append(path)
            return outputs[path.stem.split("_")[0]]

    monkeypatch.setattr(sort_run, "RawLabeler", FakeLabeler)
    return calls


@pytest.fixture
def card(tmp_path):
    d = tmp_path / "Site 12" / "12.11.4.2024"
    for name, m in [("moose_1", 0), ("deer_2", 3), ("empty_3", 9), ("moose_4", 14), ("rear_5", 15),
                    ("empty_6", 16), ("walker_7", 40), ("coon_8", 80)]:
        make_photo(d / f"{name}.JPG", at(m))
    return d


def test_layout_events_csv_results_and_unsure(card, tmp_path, fake_models):
    out = tmp_path / "sorted"
    assert sort_run.sort_photos(Config(), sort_run.find_images([card], out), out) == 0
    assert sorted(p.name for p in out.iterdir()) == [
        "2024-10-30_162804_moose-deer", "2024-10-30_164204_moose", "2024-10-30_170804_human-dog",
        "2024-10-30_174804_unidentified", "events.csv", "labels.jsonl", "links.json", "results.jsonl", "unsure"]
    moose2 = out / "2024-10-30_164204_moose"
    assert sorted(p.name for p in moose2.iterdir()) == ["moose_4.JPG", "rear_5.JPG"]
    assert all(p.is_symlink() and p.resolve() == (card / p.name).resolve() for p in moose2.iterdir())
    assert [p.name for p in (out / "unsure").iterdir()] == ["coon_8.JPG"]

    rows = list(csv.DictReader(open(out / "events.csv")))
    assert list(rows[0]) == ["folder", "name", "type", "start", "end", "photos",
                             "human", "dog", "wild_canid", "cougar", "deer", "elk", "turkey", "moose", "unidentified"]
    assert [(r["folder"], r["type"], r["photos"]) for r in rows] == [
        ("2024-10-30_162804_moose-deer", "mixed", "2"), ("2024-10-30_164204_moose", "moose", "2"),
        ("2024-10-30_170804_human-dog", "other", "1"), ("2024-10-30_174804_unidentified", "other", "1")]

    results = [json.loads(line) for line in open(out / "results.jsonl")]
    assert len(results) == 8
    empty = next(r for r in results if r["path"].endswith("empty_3.JPG"))
    assert empty["event_folder"] is None and empty["labels"] == ["no_animal"]
    rear = next(r for r in results if r["path"].endswith("rear_5.JPG"))
    assert rear["smoothed"] == ["moose"] and rear["labels"] == ["moose"] and rear["unsure"] is False


def test_rerun_uses_label_store_and_is_idempotent(card, tmp_path, fake_models):
    out = tmp_path / "sorted"
    images = sort_run.find_images([card], out)
    sort_run.sort_photos(Config(), images, out)
    before = sorted(str(p.relative_to(out)) for p in out.rglob("*"))
    n_calls = len(fake_models)
    sort_run.sort_photos(Config(), images, out)
    assert len(fake_models) == n_calls  # nothing re-labelled
    assert sorted(str(p.relative_to(out)) for p in out.rglob("*")) == before


def test_unsmoothed_frame_is_unsure_and_leaves_unsure_once_identified(card, tmp_path, fake_models):
    out = tmp_path / "sorted"
    images = sort_run.find_images([card], out)
    sort_run.sort_photos(Config(), images, out, smoothing=False)
    # still in its moose event (unidentified frames keep the event going), and listed in unsure/
    assert sorted(p.name for p in (out / "2024-10-30_164204_moose").iterdir()) == ["moose_4.JPG", "rear_5.JPG"]
    assert sorted(p.name for p in (out / "unsure").iterdir()) == ["coon_8.JPG", "rear_5.JPG"]
    sort_run.sort_photos(Config(), images, out)  # smoothing identifies it: unsure link pruned
    assert sorted(p.name for p in (out / "unsure").iterdir()) == ["coon_8.JPG"]


def test_changed_labels_move_photo_and_prune_empty_folder(card, tmp_path, fake_models, monkeypatch):
    out = tmp_path / "sorted"
    images = sort_run.find_images([card], out)
    sort_run.sort_photos(Config(), images, out)
    cfg = Config()
    cfg.sort.other_min_confidence = 0.95  # threshold change: no re-labelling, deer no longer confirmed
    n_calls = len(fake_models)
    sort_run.sort_photos(cfg, images, out)
    assert len(fake_models) == n_calls
    assert not (out / "2024-10-30_162804_moose-deer").exists()
    assert sorted(p.name for p in (out / "2024-10-30_162804_moose").iterdir()) == ["deer_2.JPG", "moose_1.JPG"]


def test_name_collision_gets_hash_suffix(tmp_path, fake_models):
    a = make_photo(tmp_path / "Site 1" / "1.1.1.2025" / "100STLTH" / "moose_1.JPG", at(0))
    b = make_photo(tmp_path / "Site 1" / "1.1.1.2025" / "101STLTH" / "moose_1.JPG", at(1))
    out = tmp_path / "sorted"
    sort_run.sort_photos(Config(), [a, b], out)
    links = {p.resolve(): p.name for p in (out / "2024-10-30_162804_moose").iterdir()}
    assert links[a.resolve()] == "moose_1.JPG"
    assert links[b.resolve()].startswith("moose_1-") and len(links[b.resolve()]) == len("moose_1-12345678.JPG")


def test_missing_timestamp_is_error(tmp_path, fake_models):
    p = make_photo(tmp_path / "moose_1.JPG", None)
    assert sort_run.sort_photos(Config(), [p], tmp_path / "sorted") == 1


def test_dry_run_writes_nothing(card, tmp_path, fake_models):
    out = tmp_path / "sorted"
    sort_run.sort_photos(Config(), sort_run.find_images([card], out), out, dry_run=True)
    assert not out.exists()


def test_appledouble_and_output_dir_are_skipped(card, tmp_path):
    (card / "._moose_1.JPG").write_bytes(b"\x00" * 10)
    out = card / "sorted"
    make_photo(out / "x" / "moose_9.JPG", at(0))
    found = {p.name for p in sort_run.find_images([card], out)}
    assert "._moose_1.JPG" not in found and "moose_9.JPG" not in found


def test_split_by_site():
    by = sort_run.split_by_site([Path("/a/Site 3/x/1.JPG"), Path("/a/Site 4/x/1.JPG"), Path("/b/2.JPG")])
    assert set(by) == {3, 4, None}


def test_cli_refuses_mixed_sites_unless_per_site(tmp_path, fake_models):
    from typer.testing import CliRunner

    from moosevision.cli import app

    make_photo(tmp_path / "in" / "Site 3" / "3.1.1.2025" / "moose_1.JPG", at(0))
    make_photo(tmp_path / "in" / "Site 4" / "4.1.1.2025" / "moose_1.JPG", at(0))
    out = tmp_path / "sorted"
    res = CliRunner().invoke(app, ["sort", str(tmp_path / "in"), "-o", str(out)])
    assert res.exit_code == 2 and "2 camera sites" in res.output and not out.exists()
    res = CliRunner().invoke(app, ["sort", str(tmp_path / "in"), "-o", str(out), "--per-site"])
    assert res.exit_code == 0, res.output
    for site in ("Site 3", "Site 4"):
        assert sorted(p.name for p in (out / site).iterdir()) == [
            "2024-10-30_162804_moose", "events.csv", "labels.jsonl", "links.json", "results.jsonl"]


def test_sliver_box_counts_as_animal_but_names_nothing():
    sliver = {"label": "animal", "confidence": 0.9, "box": [0.16, 0.97, 0.25, 1.0], "species": {"dog": 0.75, "moose": 0.05}}
    lab = labels_from_raw(Path("p"), {"detections": [sliver]}, SortCfg(min_box_side=0.06))
    assert lab.has_animal and lab.keywords == (UNIDENTIFIED,) and lab.unsettled == ()


# --- link modes: the same tree on Linux and on Windows without symlink rights ---------------

@pytest.fixture
def no_symlinks(monkeypatch):
    def refuse(self, target, target_is_directory=False):
        raise OSError(1314, "A required privilege is not held by the client")  # Windows' message
    monkeypatch.setattr(Path, "symlink_to", refuse)


def test_auto_falls_back_to_hardlinks_with_the_same_tree(card, tmp_path, fake_models, no_symlinks):
    import os

    out = tmp_path / "sorted"
    images = sort_run.find_images([card], out)
    assert sort_run.sort_photos(Config(), images, out) == 0
    placed = out / "2024-10-30_164204_moose" / "moose_4.JPG"
    assert not placed.is_symlink() and os.path.samefile(placed, card / "moose_4.JPG")
    assert sorted(p.name for p in (out / "unsure").iterdir()) == ["coon_8.JPG"]
    before = sorted(str(p.relative_to(out)) for p in out.rglob("*"))
    sort_run.sort_photos(Config(), images, out)  # re-run: nothing duplicated
    assert sorted(str(p.relative_to(out)) for p in out.rglob("*")) == before


def test_copy_mode_prunes_moved_photos_via_manifest(card, tmp_path, fake_models):
    out = tmp_path / "sorted"
    images = sort_run.find_images([card], out)
    sort_run.sort_photos(Config(), images, out, link_mode="copy")
    assert not (out / "unsure" / "coon_8.JPG").is_symlink()
    cfg = Config()
    cfg.sort.other_min_confidence = 0.95  # deer_2 no longer named: moose-deer folder becomes moose
    sort_run.sort_photos(cfg, images, out, link_mode="copy")
    assert not (out / "2024-10-30_162804_moose-deer").exists()
    assert sorted(p.name for p in (out / "2024-10-30_162804_moose").iterdir()) == ["deer_2.JPG", "moose_1.JPG"]
    # the original photos are untouched
    assert (card / "deer_2.JPG").exists() and (card / "moose_1.JPG").exists()


def test_name_collision_with_hardlinks(tmp_path, fake_models, no_symlinks):
    a = make_photo(tmp_path / "Site 1" / "1.1.1.2025" / "100STLTH" / "moose_1.JPG", at(0))
    b = make_photo(tmp_path / "Site 1" / "1.1.1.2025" / "101STLTH" / "moose_1.JPG", at(1))
    out = tmp_path / "sorted"
    sort_run.sort_photos(Config(), [a, b], out)
    sort_run.sort_photos(Config(), [a, b], out)
    assert len(list((out / "2024-10-30_162804_moose").iterdir())) == 2


# --- labeling improvements (not in moose-identifier) ---------------------------------------

def _animal(conf, species):
    return {"label": "animal", "confidence": conf, "box": [0, 0, 1, 1], "species": species}


def test_weak_person_box_is_an_animal_and_only_an_unsettled_human():
    lab = labels_from_raw(Path("p"), {"detections": [{"label": "person", "confidence": 0.5, "box": [0, 0, 1, 1]}]}, CFG)
    assert lab.keywords == (UNIDENTIFIED,) and lab.unsettled == ("human",)


def test_ignored_species_cannot_be_top():
    cow_moose = {"detections": [_animal(0.9, {"moose": 0.2, "deer": 0.05, "cow": 0.75})]}
    assert labels_from_raw(Path("p"), cow_moose, CFG).keywords == (UNIDENTIFIED,)
    assert labels_from_raw(Path("p"), cow_moose, SortCfg(ignore_species=["cow"])).keywords == (MOOSE,)
    # deer becomes top without horse, but 0.3 is still below other_min_confidence: only unsettled
    horse_deer = {"detections": [_animal(0.9, {"deer": 0.3, "moose": 0.0, "elk": 0.2, "horse": 0.5})]}
    lab = labels_from_raw(Path("p"), horse_deer, SortCfg(ignore_species=["horse"]))
    assert lab.keywords == (UNIDENTIFIED,) and lab.unsettled == ("deer",)
    assert lab.probabilities["species"]["horse"] == 0.5  # stored raw


def test_confident_distractor_is_flagged():
    assert labels_from_raw(Path("p"), {"detections": [_animal(0.9, {"moose": 0.1, "raccoon": 0.9})]}, CFG).distractor
    assert not labels_from_raw(Path("p"), {"detections": [_animal(0.9, {"moose": 0.3, "raccoon": 0.4, "deer": 0.3})]},
                               CFG).distractor
    assert not labels_from_raw(Path("p"), {"detections": [_animal(0.9, {"moose": 0.1, "coyote": 0.9})]}, CFG).distractor


def test_canids_prefer_wild_canid_unless_surely_a_dog():
    def k(sp, cfg=CFG):
        lab = labels_from_raw(Path("p"), {"detections": [_animal(0.9, sp)]}, cfg)
        return lab.keywords, lab.unsettled
    assert k({"dog": 0.95, "coyote": 0.04, "moose": 0.01})[0] == ("dog",)
    assert k({"dog": 0.9, "coyote": 0.09, "moose": 0.01})[0] == ("wild_canid",)          # not > 0.9
    assert k({"dog": 0.3, "coyote": 0.25, "fox": 0.05, "moose": 0.4})[0] == (MOOSE,)      # moose on top
    assert k({"coyote": 0.3, "dog": 0.25, "deer": 0.25, "moose": 0.2})[0] == ("wild_canid",)  # canids 0.55
    assert k({"fox": 0.35, "deer": 0.33, "moose": 0.32}) == ((UNIDENTIFIED,), ("wild_canid", "moose"))
    assert k({"turkey": 0.8, "bird": 0.2})[0] == ("turkey",)
    assert k({"dog": 0.6, "coyote": 0.4}, SortCfg(dog_min_confidence=0.5))[0] == ("dog",)


def _consensus(photos, min_moose):
    labels = {lab.path: lab for lab in photos}
    names = sorted(labels)
    events = group_events([(p, at(i / 6), labels[p].keywords) for i, p in enumerate(names)])
    out = fill_from_events(labels, events, min_moose)
    return out, sum(bool(lab.from_event) for lab in out.values())


def test_event_consensus():
    def photos():
        return [PhotoLabels(Path("a"), True, confirmed=(MOOSE,)), PhotoLabels(Path("b"), True, confirmed=(MOOSE,)),
                PhotoLabels(Path("c"), True, confirmed=(MOOSE,)), PhotoLabels(Path("d"), True),
                PhotoLabels(Path("e"), True, distractor=True), PhotoLabels(Path("f"), True, unsettled=("deer",))]
    out, n = _consensus(photos(), 3)
    assert n == 1 and out[Path("d")].keywords == (MOOSE,)
    assert out[Path("e")].keywords == (UNIDENTIFIED,)  # confident coyote
    assert out[Path("f")].keywords == (UNIDENTIFIED,)  # maybe a deer
    assert _consensus(photos(), 4)[1] == 0  # too few moose
    assert _consensus(photos(), 0)[1] == 0  # off
    assert _consensus([*photos(), PhotoLabels(Path("g"), True, confirmed=("deer",))], 3)[1] == 0  # another species


def test_carry_over_from_recent_moose_never_chains():
    photos = [PhotoLabels(Path("a"), True, confirmed=(MOOSE,)), PhotoLabels(Path("b"), True), PhotoLabels(Path("c"), True),
              PhotoLabels(Path("e"), True, confirmed=(MOOSE,)), PhotoLabels(Path("d"), True, distractor=True),
              PhotoLabels(Path("f"), True, confirmed=(MOOSE,)), PhotoLabels(Path("g"), True)]
    labels = {lab.path: lab for lab in photos}
    secs = {"a": 0, "b": 5, "c": 8, "e": 100, "d": 102, "f": 200, "g": 230}
    timeline = [(Path(p), T0 + timedelta(seconds=s)) for p, s in secs.items()]
    assert carry_moose(labels, timeline, 0) == labels
    out = carry_moose(labels, timeline, 10)
    assert sum(bool(lab.carried) for lab in out.values()) == 1
    assert out[Path("b")].keywords == (MOOSE,)          # 5 s after a moose
    assert out[Path("c")].keywords == (UNIDENTIFIED,)   # no chaining
    assert out[Path("d")].keywords == (UNIDENTIFIED,)   # confident coyote
    assert out[Path("g")].keywords == (UNIDENTIFIED,)   # 30 s later: too long


def test_camera_time_zone():
    t = datetime(2024, 10, 8, 18, 14, 54)
    for s, want in [("MDT", "-06:00"), ("mdt", "-06:00"), ("MST", "-07:00"), ("UTC", "+00:00"), ("-06:00", "-06:00"),
                    ("-6", "-06:00"), ("+0530", "+05:30"), ("UTC-7", "-07:00"), (" +09:30 ", "+09:30")]:
        assert camtz.stamp(t, camtz.parse(s)) == "2024-10-08T18:14:54" + want, s
    assert camtz.stamp(t, camtz.parse("none")) == "2024-10-08T18:14:54"
    for bad in ["America/Denver", "Mountain", "+15", "-06:60", "+", "6", "+123456"]:
        with pytest.raises(ValueError):
            camtz.parse(bad)
    assert camtz.now(camtz.parse("MDT")).endswith("-06:00")
