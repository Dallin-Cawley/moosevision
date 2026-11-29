"""Typed view over configs/*.yaml."""

from __future__ import annotations

from dataclasses import dataclass, field, fields, is_dataclass
from pathlib import Path
from typing import Any

ML_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CONFIG = ML_ROOT / "configs" / "default.yaml"


@dataclass
class IndexCfg:
    unreliable_filter_patterns: list[str] = field(default_factory=list)


@dataclass
class ImageCfg:
    info_bar_fraction: float = 0.06


@dataclass
class SequenceCfg:
    max_gap_seconds: float = 30.0


@dataclass
class DetectorCfg:
    backend: str = "megadetector"
    megadetector_version: str = "MDV5A"
    pytorchwildlife_version: str = "MDV6-yolov9-c"
    owlv2_model: str = "google/owlv2-base-patch16-ensemble"
    conf_threshold: float = 0.2
    device: str = "cpu"


@dataclass
class CropCfg:
    min_conf: float = 0.4
    pad_fraction: float = 0.15
    max_side: int = 518
    max_per_sequence: int = 3


@dataclass
class OnnxCfg:
    dir: str = "work/onnx"   # relative to the ml/ directory
    # tried in order; unavailable ones are skipped (DirectML exists only in onnxruntime-directml on Windows)
    providers: list[str] = field(default_factory=lambda: [
        "CUDAExecutionProvider", "MIGraphXExecutionProvider", "ROCMExecutionProvider",
        "DmlExecutionProvider", "CPUExecutionProvider"])
    gpu: str | int = "auto"  # DirectML GPU: auto | adapter number | part of its name (see onnx/gpus.py)


@dataclass
class SpeciesCfg:
    backend: str = "open_clip"   # open_clip | onnx
    model: str = "hf-hub:imageomics/bioclip"
    prompt_templates: list[str] = field(default_factory=lambda: ["a photo of {}."])
    taxonomy: dict[str, str] = field(default_factory=dict)  # candidate → taxonomic string for prompts
    min_confidence: float = 0.35
    default_candidates: list[str] = field(default_factory=lambda: ["moose"])


@dataclass
class BehaviorCfg:
    classes: list[str] = field(default_factory=list)
    backbone: str = "facebook/dinov2-base"
    probe_C: float = 1.0
    batch_size: int = 16


@dataclass
class SortCfg:
    animal_threshold: float = 0.4
    human_threshold: float = 0.6
    other_min_confidence: float = 0.5
    unsettled_min: float = 0.2
    smooth_min_moose: float = 0.1
    dog_min_confidence: float = 0.9
    min_box_side: float = 0.06
    distractors: list[str] = field(default_factory=list)
    ignore_species: list[str] = field(default_factory=list)
    carry_moose_secs: float = 10.0
    camera_tz: str = "none"
    event_moose_min: int = 3


@dataclass
class SplitCfg:
    val_sites: list[int] = field(default_factory=list)
    test_sites: list[int] = field(default_factory=list)
    val_fraction: float = 0.15
    test_fraction: float = 0.15


@dataclass
class Config:
    data_root: Path = Path(".")
    work_dir: Path = ML_ROOT / "work"
    index: IndexCfg = field(default_factory=IndexCfg)
    image: ImageCfg = field(default_factory=ImageCfg)
    sequences: SequenceCfg = field(default_factory=SequenceCfg)
    detector: DetectorCfg = field(default_factory=DetectorCfg)
    crops: CropCfg = field(default_factory=CropCfg)
    species: SpeciesCfg = field(default_factory=SpeciesCfg)
    behavior: BehaviorCfg = field(default_factory=BehaviorCfg)
    sort: SortCfg = field(default_factory=SortCfg)
    onnx: OnnxCfg = field(default_factory=OnnxCfg)
    splits: SplitCfg = field(default_factory=SplitCfg)

    # Well-known artifact locations -------------------------------------------
    @property
    def onnx_dir(self) -> Path:
        d = Path(self.onnx.dir)
        return d if d.is_absolute() else ML_ROOT / d

    @property
    def manifest_path(self) -> Path:
        return self.work_dir / "manifest.parquet"

    @property
    def exif_path(self) -> Path:
        return self.work_dir / "exif.parquet"

    @property
    def sequences_path(self) -> Path:
        return self.work_dir / "sequences.parquet"

    @property
    def detections_dir(self) -> Path:
        return self.work_dir / "detections"

    @property
    def crops_dir(self) -> Path:
        return self.work_dir / "crops"

    @property
    def crops_index_path(self) -> Path:
        return self.work_dir / "crops.parquet"

    @property
    def labels_path(self) -> Path:
        return self.work_dir / "labels.csv"

    @property
    def embeddings_dir(self) -> Path:
        return self.work_dir / "embeddings"

    @property
    def models_dir(self) -> Path:
        return self.work_dir / "models"


def _build(cls: type, raw: dict[str, Any] | None) -> Any:
    raw = raw or {}
    known = {f.name: f for f in fields(cls)}
    unknown = set(raw) - set(known)
    if unknown:
        raise ValueError(f"Unknown config keys for {cls.__name__}: {sorted(unknown)}")
    kwargs: dict[str, Any] = {}
    for name, value in raw.items():
        default = known[name].default_factory() if callable(known[name].default_factory) else known[name].default
        kwargs[name] = _build(type(default), value) if is_dataclass(default) else value
    return cls(**kwargs)


def _deep_merge(base: dict, over: dict) -> dict:
    out = dict(base)
    for k, v in over.items():
        out[k] = _deep_merge(out[k], v) if isinstance(v, dict) and isinstance(out.get(k), dict) else v
    return out


def _read_yaml(path: Path) -> dict:
    """Read a config; ``extends: other.yaml`` (relative to this file) is loaded first and overridden."""
    import yaml

    with open(path) as fh:
        raw = yaml.safe_load(fh) or {}
    parent = raw.pop("extends", None)
    return _deep_merge(_read_yaml(path.parent / parent), raw) if parent else raw


def load_config(path: str | Path | None = None) -> Config:
    path = Path(path) if path else DEFAULT_CONFIG
    raw = _read_yaml(path)
    cfg: Config = _build(Config, raw)
    cfg.data_root = Path(cfg.data_root)
    work = Path(cfg.work_dir)
    cfg.work_dir = work if work.is_absolute() else ML_ROOT / work
    return cfg
