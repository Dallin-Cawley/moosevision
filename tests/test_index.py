from pathlib import Path

from moosevision.index import assign_labels, classify_dir, iter_files, parse_deployment, parse_site

UNRELIABLE = ["not really", "missing data", "filtered through"]


def test_parse_site_and_deployment():
    assert parse_site("Site 17") == 17
    assert parse_site("2025-2026") is None
    assert parse_deployment(["Site 17", "17.10.29.2024_Filtered"]) == "17.10.29.2024"
    assert parse_deployment(["Site 17", "2025-2026", "17.10.2.2025_filteredSP"]) == "17.10.2.2025"
    assert parse_deployment(["Site 8", "8.8.22.2025 (Filtered_EB)", "100STLTH"]) == "8.8.22.2025"
    assert parse_deployment(["Site 43", "43.8.0.2025"]) == "43.8.0.2025"
    assert parse_deployment(["Site 6", "2025-2026", "6.3.7.26(Filtered_EB)"]) == "6.3.7.2026"
    assert parse_deployment(["Site 2", "2026-2027", "2.7.2.26", "100STLTH"]) == "2.7.2.2026"


def test_is_image_name_skips_appledouble():
    from moosevision.index import is_image_name

    assert is_image_name("STC_0001.JPG") and is_image_name("x.jpeg")
    assert not is_image_name("._STC_0001.JPG")
    assert not is_image_name("clip.AVI")
    assert parse_deployment(["Site 1"]) is None


def test_classify_dir():
    assert classify_dir(["Site 1", "1.9.19.2024"], UNRELIABLE) == (False, True)
    assert classify_dir(["Site 1", "1.9.19.2024_Filtered"], UNRELIABLE) == (True, True)
    assert classify_dir(["Site 13", "13.2.8.2025_filtered(not really)"], UNRELIABLE) == (True, False)
    assert classify_dir(["Site 3", "3.1.1.2025", "100STLTH_filteredEJ"], UNRELIABLE) == (True, True)


def _write(root: Path, rel: str, payload: bytes) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(payload)


def test_manifest_labels(tmp_path: Path):
    # Deployment A: flat, reviewed. Frame 2 kept, frame 1 dropped.
    _write(tmp_path, "Site 1/1.9.19.2024/STC_0001.JPG", b"a" * 10)
    _write(tmp_path, "Site 1/1.9.19.2024/STC_0002.JPG", b"b" * 11)
    _write(tmp_path, "Site 1/1.9.19.2024_Filtered/STC_0002.JPG", b"b" * 11)
    # Deployment B: nested card folders with colliding names; only 100STLTH reviewed.
    _write(tmp_path, "Site 2/2.1.5.2025/100STLTH/STC_0001.JPG", b"c" * 12)
    _write(tmp_path, "Site 2/2.1.5.2025/100STLTH/STC_0002.JPG", b"c" * 99)
    _write(tmp_path, "Site 2/2.1.5.2025/101STLTH/STC_0001.JPG", b"d" * 13)
    _write(tmp_path, "Site 2/2.1.5.2025 (Filtered_EB)/100STLTH/STC_0001.JPG", b"c" * 12)
    # Deployment C: unreliable filtered folder; kept frame stays kept, others unreviewed.
    _write(tmp_path, "Site 3/3.2.8.2025/STC_0001.JPG", b"e" * 14)
    _write(tmp_path, "Site 3/3.2.8.2025/STC_0002.JPG", b"f" * 15)
    _write(tmp_path, "Site 3/3.2.8.2025_filtered(not really)/STC_0001.JPG", b"e" * 14)
    # Filtered copy whose raw original was deleted.
    _write(tmp_path, "Site 1/1.9.19.2024_Filtered/STC_0009.JPG", b"z" * 16)

    rows = assign_labels(list(iter_files(tmp_path, UNRELIABLE)))
    got = {r["rel_path"]: (r["filter_label"], r["raw_missing"]) for r in rows}
    assert got == {
        "Site 1/1.9.19.2024/STC_0001.JPG": ("dropped", False),
        "Site 1/1.9.19.2024/STC_0002.JPG": ("kept", False),
        "Site 1/1.9.19.2024_Filtered/STC_0009.JPG": ("kept", True),
        "Site 2/2.1.5.2025/100STLTH/STC_0001.JPG": ("kept", False),
        "Site 2/2.1.5.2025/100STLTH/STC_0002.JPG": ("dropped", False),
        "Site 2/2.1.5.2025/101STLTH/STC_0001.JPG": ("unreviewed", False),
        "Site 3/3.2.8.2025/STC_0001.JPG": ("kept", False),
        "Site 3/3.2.8.2025/STC_0002.JPG": ("unreviewed", False),
    }
