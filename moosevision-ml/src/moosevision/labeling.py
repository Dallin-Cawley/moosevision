"""Label Studio round-trip for behavior labels.

Export writes ``work/label_studio/{config.xml,tasks.json}``. Serve crops as local files:

    export LABEL_STUDIO_LOCAL_FILES_SERVING_ENABLED=true
    export LABEL_STUDIO_LOCAL_FILES_DOCUMENT_ROOT=<ml>/work
    label-studio start

Create a project, paste config.xml into Labeling Interface, add a "Local files"
storage pointing at <ml>/work/crops (treat every file as a task: OFF), then
import tasks.json. When done, Export → JSON and run ``moosevision label-import``.
"""

from __future__ import annotations

import json
from pathlib import Path
from xml.sax.saxutils import quoteattr

from .config import Config

SPECIES_CHECK = ["moose", "other animal", "no animal / false detection"]


def label_config_xml(behaviors: list[str]) -> str:
    beh = "\n".join(f"    <Choice value={quoteattr(b)}/>" for b in behaviors)
    sp = "\n".join(f"    <Choice value={quoteattr(s)}/>" for s in SPECIES_CHECK)
    return f"""<View>
  <Image name="image" value="$image" zoom="true"/>
  <Header value="What is in the crop?"/>
  <Choices name="species_check" toName="image" choice="single" required="true" showInline="true">
{sp}
  </Choices>
  <Header value="Moose behavior (skip if not a moose)"/>
  <Choices name="behavior" toName="image" choice="single" showInline="true"
           visibleWhen="choice-selected" whenTagName="species_check" whenChoiceValue="moose">
{beh}
  </Choices>
  <TextArea name="notes" toName="image" placeholder="optional notes" maxSubmissions="1"/>
</View>
"""


def export_tasks(cfg: Config, only_species: str | None = "moose", limit: int | None = None, seed: int = 0) -> Path:
    import pandas as pd

    df = pd.read_parquet(cfg.crops_index_path)
    if only_species and "species" in df.columns:
        df = df[df["species"] == only_species]
    if limit:
        df = df.sample(n=min(limit, len(df)), random_state=seed)

    out_dir = cfg.work_dir / "label_studio"
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "config.xml").write_text(label_config_xml(cfg.behavior.classes))
    tasks = [
        {"data": {
            "image": f"/data/local-files/?d=crops/{r.crop_id}.jpg",
            "crop_id": r.crop_id, "site": int(r.site) if pd.notna(r.site) else None,
            "source": r.path,
        }}
        for r in df.itertuples()
    ]
    (out_dir / "tasks.json").write_text(json.dumps(tasks, indent=1))
    return out_dir


def parse_export(export: list[dict]) -> list[dict]:
    """Label Studio JSON export → ``[{crop_id, species_check, behavior, notes}]`` (latest annotation wins)."""
    rows = []
    for task in export:
        anns = [a for a in task.get("annotations", []) if not a.get("was_cancelled")]
        if not anns:
            continue
        ann = max(anns, key=lambda a: a.get("updated_at") or a.get("created_at") or "")
        row = {"crop_id": task["data"]["crop_id"], "species_check": None, "behavior": None, "notes": None}
        for r in ann.get("result", []):
            v = r.get("value", {})
            if r.get("from_name") in ("species_check", "behavior") and v.get("choices"):
                row[r["from_name"]] = v["choices"][0]
            elif r.get("from_name") == "notes" and v.get("text"):
                row["notes"] = " ".join(v["text"])
        rows.append(row)
    return rows


def import_labels(cfg: Config, export_path: Path):
    import pandas as pd

    rows = parse_export(json.loads(Path(export_path).read_text()))
    new = pd.DataFrame(rows, columns=["crop_id", "species_check", "behavior", "notes"])
    if cfg.labels_path.exists():
        old = pd.read_csv(cfg.labels_path)
        new = pd.concat([old[~old["crop_id"].isin(new["crop_id"])], new], ignore_index=True)
    new.to_csv(cfg.labels_path, index=False)
    return new
