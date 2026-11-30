"""``moosevision`` command line. Run stages in order; each is resumable/incremental."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Annotated, Optional

import typer

from .config import load_config

app = typer.Typer(no_args_is_help=True, add_completion=False)
ConfigOpt = Annotated[Optional[Path], typer.Option("--config", "-c", help="YAML config (default: configs/default.yaml)")]


def _scope_paths(cfg, scope: str, sample: int | None, seed: int = 0) -> list[str]:
    import pandas as pd

    df = pd.read_parquet(cfg.manifest_path, columns=["path", "filter_label", "site"])
    if scope != "all":
        df = df[df["filter_label"].isin(scope.split(","))]
    if sample:
        df = df.sample(n=min(sample, len(df)), random_state=seed)
    return df["path"].tolist()


@app.command()
def index(config: ConfigOpt = None):
    """1. Scan the archive and build work/manifest.parquet with weak filter labels."""
    from .index import build_manifest

    cfg = load_config(config)
    df = build_manifest(cfg.data_root, cfg.manifest_path, cfg.index.unreliable_filter_patterns)
    typer.echo(df.groupby("filter_label").size().to_string())
    typer.echo(f"\nper site:\n{df.pivot_table(index='site', columns='filter_label', values='path', aggfunc='count', fill_value=0)}")
    typer.echo(f"\nwrote {cfg.manifest_path}")


@app.command()
def mirror(
    dst: Path = typer.Option(Path.home() / "Moose", help="local destination root"),
    src: Optional[Path] = typer.Option(None, help="source root (default: data_root from config)"),
    exclude: str = typer.Option("not really", help="comma list; skip filtered dirs whose name contains any of these"),
    max_width: int = 1600,
    quality: int = 85,
    workers: Optional[int] = None,
    config: ConfigOpt = None,
):
    """0. Copy reviewer-kept frames to local disk, downscaled, EXIF preserved (resumable)."""
    from .mirror import mirror_filtered

    cfg = load_config(config)
    src_root = src or cfg.data_root
    mirror_filtered(src_root, dst / src_root.name, [e for e in exclude.split(",") if e], max_width, quality, workers)


@app.command()
def exif(
    config: ConfigOpt = None,
    scope: str = typer.Option("kept", help="comma list of filter labels (kept,dropped,unreviewed) or 'all'"),
    workers: int = 16,
):
    """2. Read capture timestamps/GPS from EXIF for frames in scope."""
    from .exif import extract_exif

    cfg = load_config(config)
    extract_exif(_scope_paths(cfg, scope, None), cfg.exif_path, workers=workers)


@app.command()
def sequences(config: ConfigOpt = None):
    """3. Group frames into motion-trigger events."""
    from .sequences import build_sequences

    cfg = load_config(config)
    df = build_sequences(cfg.manifest_path, cfg.exif_path, cfg.sequences_path, cfg.sequences.max_gap_seconds)
    typer.echo(f"{len(df)} frames → {df['sequence_id'].nunique()} sequences")


@app.command()
def detect(
    config: ConfigOpt = None,
    scope: str = typer.Option("kept", help="comma list of filter labels or 'all'"),
    sample: Optional[int] = typer.Option(None, help="random subset size (for quick baselines)"),
    prompts: Optional[str] = typer.Option(None, help="comma list of animals (OWLv2 backend only)"),
):
    """4. Run the animal detector; writes resumable shards to work/detections/."""
    from .detect.run import run_detection

    cfg = load_config(config)
    run_detection(cfg, _scope_paths(cfg, scope, sample), prompts.split(",") if prompts else None)


@app.command()
def crops(config: ConfigOpt = None):
    """5. Save padded crops of confident animal detections (a few per event)."""
    from .crops import build_crops

    cfg = load_config(config)
    df = build_crops(cfg)
    typer.echo(f"{len(df)} crops in {cfg.crops_dir}")


@app.command()
def species(config: ConfigOpt = None, candidates: Optional[str] = typer.Option(None, help="comma list; default from config")):
    """6. Zero-shot species tags on crops (lets you label moose crops first)."""
    from .crops import tag_species

    cfg = load_config(config)
    cands = candidates.split(",") if candidates else cfg.species.default_candidates
    df = tag_species(cfg, cands)
    typer.echo(df["species"].value_counts().to_string())


@app.command("label-export")
def label_export(
    config: ConfigOpt = None,
    only_species: Optional[str] = typer.Option("moose", help="filter on zero-shot species; '' for all"),
    limit: Optional[int] = None,
):
    """7a. Write Label Studio config + tasks for behavior labeling."""
    from .labeling import export_tasks

    cfg = load_config(config)
    out = export_tasks(cfg, only_species or None, limit)
    typer.echo(f"wrote {out}/config.xml and {out}/tasks.json")


@app.command("label-import")
def label_import(export_json: Path, config: ConfigOpt = None):
    """7b. Merge a Label Studio JSON export into work/labels.csv."""
    from .labeling import import_labels

    cfg = load_config(config)
    df = import_labels(cfg, export_json)
    typer.echo(df.groupby(["species_check", "behavior"], dropna=False).size().to_string())


@app.command()
def embed(config: ConfigOpt = None):
    """8. DINOv2 embeddings for labeled crops (incremental)."""
    from .behavior import embed_crops

    cfg = load_config(config)
    typer.echo(f"wrote {embed_crops(cfg)}")


@app.command("train-behavior")
def train_behavior(config: ConfigOpt = None):
    """9. Train the behavior probe and report site-held-out validation metrics."""
    from .behavior import train_probe

    cfg = load_config(config)
    typer.echo(f"saved {train_probe(cfg)}")


@app.command("sort")
def sort_cmd(
    inputs: Annotated[list[Path], typer.Argument(help="image files and/or directories")],
    out: Path = typer.Option(Path("sorted"), "--out", "-o", help="output directory"),
    labels: Optional[Path] = typer.Option(None, help="label store (default: <out>/labels.jsonl)"),
    smooth: bool = typer.Option(True, "--smooth/--no-smooth", help="confirm an unsettled animal from a neighbouring frame"),
    per_site: bool = typer.Option(False, "--per-site", help="inputs span several camera sites: sort each into <out>/<Site N>/"),
    dry_run: bool = typer.Option(False, "--dry-run", "-n", help="label and print only; write nothing"),
    labels_only: bool = typer.Option(False, "--labels-only", help="only fill the label store (labels.jsonl); make no links"),
    link_mode: str = typer.Option("auto", "--link-mode", help="auto | symlink | hardlink | copy (auto: first that works here)"),
    config: ConfigOpt = None,
):
    """Label photos and symlink them into moose-identifier-style event folders."""
    from .sorting import camtz
    from .sorting.run import find_images, sort_photos, split_by_site

    cfg = load_config(config)
    try:
        camtz.parse(cfg.sort.camera_tz)  # a typo should stop the run before any work
    except ValueError as e:
        raise typer.BadParameter(f"sort.camera_tz: {e}") from None
    images = find_images(inputs, exclude=out)
    if not images:
        raise typer.BadParameter("no images found in the given inputs")
    by_site = split_by_site(images)
    if len(by_site) > 1 and not per_site:
        sites = ", ".join("unknown" if s is None else f"Site {s}" for s in sorted(by_site, key=lambda s: (s is None, s or 0)))
        typer.echo(f"error: inputs span {len(by_site)} camera sites ({sites}). Events are one camera's timeline, "
                   "so sort one site at a time, or pass --per-site to write <out>/<Site N>/ for each.", err=True)
        raise typer.Exit(2)
    code = 0
    for site, imgs in sorted(by_site.items(), key=lambda kv: (kv[0] is None, kv[0] or 0)):
        site_out = out / ("unknown-site" if site is None else f"Site {site}") if per_site else out
        site_labels = labels if labels and not per_site else None
        typer.echo(f"== {len(imgs)} photos -> {site_out}", err=True)
        code |= sort_photos(cfg, imgs, site_out, site_labels, smoothing=smooth, dry_run=dry_run,
                            labels_only=labels_only, link_mode=link_mode)
    raise typer.Exit(code)


@app.command("onnx-export")
def onnx_export(
    config: ConfigOpt = None,
    text_only: bool = typer.Option(False, "--text-only", help="only refresh species text embeddings (after adding species); keep the .onnx models"),
    out: Optional[Path] = typer.Option(None, "--out", "-o", help="folder to write the models to (default: onnx.dir from the config)"),
):
    """Export MegaDetector + BioCLIP to ONNX (run in WSL; needs PyTorch). Re-run after changing species names."""
    from .onnx.export import export_all, export_text_only

    cfg = load_config(config)
    if out is not None:
        cfg.onnx.dir = str(out.resolve())
    out = export_text_only(cfg) if text_only else export_all(cfg)
    for f in sorted(out.iterdir()):
        typer.echo(f"{f.stat().st_size / 1e6:8.1f} MB  {f}")


@app.command()
def doctor(
    benchmark: bool = typer.Option(True, "--benchmark/--no-benchmark", help="time the detector on each GPU"),
    config: ConfigOpt = None,
):
    """Check this machine: engine and GPU in use, models, how photos will be linked, speed."""
    import platform
    import tempfile

    cfg = load_config(config)
    typer.echo(f"system      {platform.system()} {platform.release()}, Python {platform.python_version()}")
    try:
        import onnxruntime as ort
    except ImportError:
        typer.echo("engine      onnxruntime is not installed: run the install script")
        raise typer.Exit(1)
    from .onnx.gpus import list_adapters, plan_providers
    from .onnx.runtime import benchmark_plan, load_manifest

    available = ort.get_available_providers()
    typer.echo(f"engine      onnxruntime {ort.__version__}; available: {', '.join(available)}")
    adapters = list_adapters() if "DmlExecutionProvider" in available else []
    plan = plan_providers(cfg.onnx.providers, available, cfg.onnx.gpu, adapters)
    typer.echo(f"will run on {plan.description}   (onnx.gpu: {cfg.onnx.gpu})")

    try:
        manifest = load_manifest(cfg.onnx_dir)
        typer.echo(f"models      {cfg.onnx_dir}: {manifest['megadetector']['file']}, {manifest['bioclip']['file']}")
    except FileNotFoundError as exc:
        typer.echo(f"models      MISSING: {exc}")
        manifest = None

    with tempfile.TemporaryDirectory() as d:
        src, dst = Path(d) / "a", Path(d) / "b"
        src.write_text("x")
        try:
            dst.symlink_to(src)
            how = "symlinks"
        except OSError:
            how = "hard links (no symlink rights here; same result, no extra space when photos and output share a drive)"
    typer.echo(f"links       {how}")

    if benchmark and manifest:
        typer.echo("speed       MegaDetector, ms per image:")
        candidates = [plan]
        if adapters:  # DirectML: time every GPU so the choice can be checked
            candidates = [plan_providers(["DmlExecutionProvider"], available, a.index, adapters) for a in adapters if not a.software]
        for c in candidates:
            ms = benchmark_plan(cfg.onnx_dir, c)
            mark = "  <- used" if c.providers == plan.providers else ""
            typer.echo(f"            {('%6.0f' % ms) if ms is not None else '  fail'}  {c.description}{mark}")


@app.command()
def predict(
    images: list[Path],
    animals: Optional[str] = typer.Option(None, help="comma list of candidate animals for this request"),
    config: ConfigOpt = None,
):
    """Run the full pipeline on images and print JSON."""
    from .pipeline import MooseAnalyzer

    cfg = load_config(config)
    analyzer = MooseAnalyzer(cfg)
    cands = animals.split(",") if animals else None
    for img in images:
        typer.echo(json.dumps({"image": str(img), **analyzer.analyze(str(img), cands)}, indent=2))


if __name__ == "__main__":
    app()
