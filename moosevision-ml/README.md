# moosevision

Moose detection, per-moose behavior classification, and identification of other
animals constrained to a caller-supplied list, for the Stealth Cam archive in
`/mnt/d/Moose/Moose Cameras`.

## Architecture

```
frame ─► strip info bar ─► MegaDetector (animal/person/vehicle boxes)
                              └─► padded square crop per animal
                                    ├─► BioCLIP zero-shot over ["moose", *request_list]  → species
                                    └─► if moose: DINOv2 features → logistic probe        → behavior
```

Only the behavior head is trained. Species ID is zero-shot, because the answer
must come from the list in the request. Detection uses MegaDetector off the shelf.
Fine-tune either one only if the evaluation says so.

## The dataset (what the indexer assumes)

- `Site N/<site>.<m>.<d>.<yyyy>/…` = one deployment (one card pull). Some sites
  nest these under season folders (`2025-2026/`) and card folders (`100STLTH/`).
- `*filtered*` folders hold byte-identical copies of the frames a reviewer kept.
  The folder names vary (`_Filtered`, `(Filtered_EB)`, `100STLTH_filteredEJ`, …),
  so copies are matched to raw frames by `(deployment, filename, size)`.
- Every frame gets a weak `filter_label`:
  - `kept`: copied into a filtered folder
  - `dropped`: its raw folder was reviewed, but this frame wasn't kept
  - `unreviewed`: no evidence either way
  - Folders matching `index.unreliable_filter_patterns` (e.g. `(not really)`,
    `Filtered through 7846`) never mark a frame as `dropped`.
- **Confirm what "filtered" meant to the reviewers** (any animal? moose only? any
  motion?). It decides whether `kept`/`dropped` can be used to measure detector recall.

## Quick start: the same on Linux and Windows

**1. Install** (once). This needs Python 3.11 or newer. Install it with
`winget install Python.Python.3.14` on Windows, or `sudo apt install python3 python3-venv` on Ubuntu.

| | Linux / WSL / macOS | Windows (PowerShell) |
|---|---|---|
| Install | `./install.sh` | `powershell -ExecutionPolicy Bypass -File install.ps1` |
| Check | `./moosevision doctor` | `.\moosevision doctor` |
| Sort | `./moosevision sort <photos> -o <output>` | `.\moosevision sort <photos> -o <output>` |

The installer picks the engine for the machine. On Windows that's DirectML, which uses any
GPU. On Linux it's CUDA if an NVIDIA GPU works, otherwise the CPU. `doctor` reports what will
be used:

```
will run on GPU: AMD Radeon RX 7900 XT (20 GB dedicated) via DirectML (device 0)
models      .../work/onnx: megadetector-mdv5a.onnx, bioclip-image.onnx
links       hard links (no symlink rights here; same result, no extra space ...)
```

**2. Models.** The `.onnx` files live in `work/onnx/` (about 900 MB) and aren't in the code.
Either copy that folder from someone who has it, or create it yourself. Creating it needs
PyTorch, which only this step uses:

```bash
./install.sh --export          # Windows: install.ps1 -Export
./moosevision onnx-export      # Windows: .\moosevision onnx-export
```

**3. Sort.** The output and the commands are identical on both systems. Only the way photos are
placed in the event folders differs, and `--link-mode` overrides it:

- **Linux:** symlinks.
- **Windows:** symlinks if allowed (Developer Mode or admin); otherwise hard links, which look
  like normal files and take no extra space when photos and output are on the same drive;
  otherwise copies.

The originals are never moved or changed.

**Choosing the GPU.** `onnx.gpu: auto` uses the graphics card with the most video memory,
never the integrated GPU or Windows' software renderer. Set `onnx.gpu` to a number or part of a
name (`"RTX"`, `"7900"`) to pick another one. `moosevision doctor` lists each GPU with its speed.

**AMD GPU on Linux.** Install AMD's ROCm build of ONNX Runtime; `doctor` then shows
`MIGraphX`/`ROCm`. This hasn't been tested yet; until then it runs on the CPU. Inside WSL there's
no GPU access: run on Windows for the GPU (see below).

**Developers:** `pip install -e ".[cpu,train,dev]"` for the training tools, then `pytest`.


## The models for the Rust moosevision (Docker)

The Rust `moosevision` (sort and the review app) runs the models this project exports. To make them
without installing Python or PyTorch, build the `Dockerfile` here: it installs CPU-only PyTorch,
downloads the weights named in `configs/default.yaml`, and runs `moosevision onnx-export` into a
mounted `/models` folder (manifest.json last, so a reader never sees half an export):

```bash
docker build -t moosevision-models .
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/work/onnx:/models" -v moosevision-cache:/cache moosevision-models
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/work/onnx:/models" -v moosevision-cache:/cache moosevision-models --text-only
```

From the root of the moosevision repository (this is its `moosevision-ml/` folder), `scripts/install-models.sh` does this
into its `MODELS_DIR`. `moosevision onnx-export --out DIR` writes somewhere other than `onnx.dir`.

## Workflow

Each stage writes to `work/` and is resumable. Re-running one skips work that is already done.

| # | Command | Output | Notes |
|---|---|---|---|
| 1 | `moosevision index` | `manifest.parquet` | Stats 1.8M files on `/mnt/d`; slow (hours) over WSL's drive mount. Copying to the Linux filesystem helps a lot. |
| 2 | `moosevision exif --scope kept` | `exif.parquet` | timestamps + GPS |
| 3 | `moosevision sequences` | `sequences.parquet` | groups bursts/events (`max_gap_seconds`) |
| 4 | `moosevision detect --scope kept` | `detections/shard_*.parquet` | Start with `--sample 2000`. ~200k kept frames is roughly a day on CPU. |
| 5 | `moosevision crops` | `crops/*.jpg`, `crops.parquet` | at most `max_per_sequence` crops per event |
| 6 | `moosevision species` | adds `species` to `crops.parquet` | zero-shot, so moose crops can be labeled first |
| 7 | `moosevision label-export` → Label Studio → `moosevision label-import export.json` | `labels.csv` | see `labeling.py` docstring for Label Studio setup |
| 8 | `moosevision embed` | `embeddings/*.npz` | DINOv2 features of labeled crops |
| 9 | `moosevision train-behavior` | `models/behavior_probe.joblib` | prints a site-held-out report and confusion matrix |
| – | `moosevision predict img.jpg --animals "elk,mule deer,coyote"` | JSON | end-to-end |

### Sorting into events (`moosevision sort`)

Produces the same event folders and output files as
[moose-identifier](https://github.com/Dallin-Cawley/moose-identifier) (its `SORTING_RULES.md`).
Only the labeler is different: MegaDetector + BioCLIP instead of a hosted model, so no API costs.

```bash
moosevision sort "~/Moose/Moose Cameras/Site 17" -o ~/Moose/sorted/site-17
moosevision sort "~/Moose/Moose Cameras" -o ~/Moose/sorted --per-site   # one tree per site
```

```
sorted/
├── labels.jsonl                        # label store/cache, keyed by SHA-256 of each photo
├── results.jsonl                       # one line per photo: taken, event_folder, labels, unsure, smoothed, ...
├── events.csv                          # folder,name,type,start,end,photos,human,dog,cougar,deer,elk,moose,unidentified
├── 2024-10-30_162804_moose-deer/       # <start>_<animals>: moose first, then human,dog,cougar,deer,elk
│   └── STC_3120.JPG -> /…/STC_3120.JPG
└── unsure/                             # links to photos with an animal none of the six explains
```

- **Labels:** `human`, `dog`, `cougar`, `deer`, `elk`, `moose`. A photo with an animal none of
  them explains is `unidentified`; one with no animal is `no_animal`.
- **Events:** only photos with an animal take part. A gap of 10 minutes or more (exactly 10:00
  counts) between animal photos starts a new event, and there's no maximum length. Times come from
  EXIF; a photo without a capture time is an error.
- **Smoothing** (`--no-smooth` turns it off): a photo gains an animal it was unsettled about when
  the photo right before or after it, less than 10 minutes away, has it confirmed. Additions never chain.
- **One camera per timeline.** moose-identifier sorts one SD card per run. Inputs spanning
  several `Site N` folders are refused, because their events would merge. Use `--per-site` to
  write `<out>/Site N/` for each site.
- **Tuning:** thresholds are under `sort:` in the config. Raw model output is cached in
  `labels.jsonl`, so changing a threshold re-sorts without re-running any model. Changing a model
  or prompt relabels those photos on the next run.
- **Not ported here:** moose-identifier's `--export`/`--zip` with XMP keywords. moosevision-rs has them (`sort --export`, and moose-review's Export).

### Photos inside WSL, GPU on Windows

When the photos live in WSL's filesystem (`~/Moose`) and the GPU is only reachable from Windows,
Windows can't place links in WSL. Label on Windows, then sort in WSL. Both read and write the
same `labels.jsonl`:

```powershell
# Windows: label on the GPU (fills <output>\labels.jsonl; makes no folders)
.\moosevision sort "\\wsl.localhost\Ubuntu-26.04\home\timmy2654\Moose\Moose Cameras" `
  -o "\\wsl.localhost\Ubuntu-26.04\home\timmy2654\Moose\sorted" --per-site --labels-only
```
```bash
# WSL: builds the folders from labels.jsonl in minutes (no model runs)
./moosevision sort "$HOME/Moose/Moose Cameras" -o "$HOME/Moose/sorted" --per-site
```


### Suggested first week

1. Index the archive and look at the `kept`/`dropped` counts per site.
2. Run `detect --scope kept,dropped --sample 3000`. On the reviewed folders, check how
   often MegaDetector fires on `kept` frames compared with `dropped` ones. That gives a
   rough recall/false-positive estimate at no labeling cost. Try `--prompts` with
   `detector.backend: owlv2` as a comparison.
3. Make crops, tag species, and label about 300 moose crops. Train the probe and read
   the confusion matrix. Merge classes that can't be told apart from a single frame.

## Behavior labeling rules (edit before labeling, then keep stable)

| Class | Visual rule |
|---|---|
| standing | Upright, legs vertical, no stride, head at or above shoulder, not feeding |
| walking | Visible stride (legs splayed front to back), not running |
| running | Suspended or extended gait, motion blur, or several legs off the ground |
| browsing | Mouth on shrubs or branches at shoulder height or above |
| grazing_drinking | Head at ground or water level |
| bedded | Body on the ground |
| grooming | Mouth, hoof or antler in contact with its own body |
| sparring_rutting | Antler contact with another moose, thrashing vegetation, or flehmen |
| nursing | Calf at the cow's udder |
| uncertain | Too occluded, blurred, or cropped at the frame edge to tell |

Label the behavior of the moose *in the crop*. When there are several moose, each
detection gets its own label.

## Splits

Splits are by **site**: `splits.val_sites` / `test_sites`, or hashed when both are
empty. Frames from one camera are near-duplicates, so a random image split would
inflate every metric.

## Next steps once the baseline works

- **More context:** classify a whole sequence (vote or average across burst frames)
  instead of single frames. Motion behaviors improve the most.
- **Fine-tune:** unfreeze the DINOv2 backbone with a small learning rate. This needs a GPU.
- **Rust serving:** export the detector, BioCLIP image/text towers and DINOv2 to ONNX.
  Precompute the text embeddings per candidate and run them with the `ort` crate. The
  JSON in `pipeline.py` is the response contract.
