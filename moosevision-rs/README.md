# moosevision

Sort trail-camera photos by the animals in them. moosevision finds the animals in each photo,
names them (moose, deer, elk, human, dog, wild canids, cougar, turkey), groups the photos into
**events** (one visit by one or more animals), and places each event's photos into its own
folder:

```
sorted/
  2024-10-08_181454_moose/          moose only
  2024-10-08_182851_moose-deer/     moose and other animals
  2024-10-09_064210_human-dog/      no moose
  unsure/                           an animal is there, but couldn't be named
  events.csv                        one row per event
```

It's a single program with no other software to install. It runs on the CPU, or on a GPU when
built for one, and your original photos are never moved or changed.

## Contents

1. [What you need](#what-you-need)
2. [Install](#install)
3. [Set up](#set-up)
4. [Sort photos](#sort-photos)
5. [What you get](#what-you-get)
6. [How photos are labelled](#how-photos-are-labelled)
7. [Review and correct labels](#review-and-correct-labels)
8. [Settings](#settings)
9. [Docker](#docker)
10. [Troubleshooting](#troubleshooting)

## What you need

- **The `moosevision` program**, which you build yourself (see [Install](#install)) or run in
  [Docker](#docker).
- **The models folder** (about 900 MB). It holds the two neural networks moosevision uses and is
  distributed separately from the program:

  | File | |
  |---|---|
  | `manifest.json` | which models these are, and their settings |
  | `megadetector-mdv5a.onnx` | MegaDetector: finds animals, people and vehicles |
  | `bioclip-image.onnx` | BioCLIP: says which species an animal is |
  | `text-embeddings.json` | the species BioCLIP can choose between |

- **Photos** as `.jpg`, `.jpeg` or `.png` files with the capture time in their EXIF data, which
  trail cameras write automatically.

## Install

### Build from source (Linux)

You need [Rust](https://rustup.rs) plus a C toolchain and OpenSSL headers:

```bash
sudo apt install build-essential pkg-config libssl-dev
cargo build --release
```

The program is then `target/release/moosevision`. Copy it anywhere, for example
`~/.local/bin/`. The AI engine (ONNX Runtime) is built into the program.

To use a GPU, build with the engine for your card:

| Computer | Build command | Also needed at run time |
|---|---|---|
| Linux, CPU only | `cargo build --release` | nothing |
| Linux + NVIDIA GPU | `cargo build --release --features cuda` | NVIDIA driver and CUDA 13 libraries |
| Linux + AMD GPU | `cargo build --release --features migraphx` | ROCm |
| Windows, any GPU | `cargo xwin build --release --target x86_64-pc-windows-msvc --features directml` | nothing (DirectML is part of Windows) |

Every build can also run on the CPU, and does when no GPU engine works.

### Build for Windows

The Windows build is cross-compiled on Linux (or WSL) with
[cargo-xwin](https://github.com/rust-cross/cargo-xwin):

```bash
sudo apt install clang lld
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
cargo xwin build --release --target x86_64-pc-windows-msvc --features directml
```

The program is `target/x86_64-pc-windows-msvc/release/moosevision.exe`. DirectML runs on any
DirectX 12 GPU: NVIDIA, AMD or Intel.

## Set up

1. Put the models folder somewhere, for example next to the program as `models/`.
2. Tell moosevision where it is, unless it's `models/` in the folder you run from:

   ```bash
   export MOOSEVISION_MODELS=/path/to/models
   ```

3. Check everything works:

   ```bash
   moosevision doctor
   ```

   ```
   system      linux x86_64, moosevision 0.1.0
   engines     built in: CPU
   will run on CPU   (MOOSEVISION_GPU=auto)
   models      /path/to/models: megadetector-mdv5a.onnx, bioclip-image.onnx
   links       symlinks
   speed       MegaDetector, ms per image:
                  614  CPU  <- used
   ```

   `doctor` shows which engine and GPU will be used, whether the models load, how photos will
   be placed in folders (see `--link-mode`), and how fast detection is. With several GPUs it
   times each one and uses the one with the most video memory unless you choose with `--gpu`.


## Sort photos

Sort one camera's photos:

```bash
moosevision sort "/photos/Site 17" -o "/sorted/Site 17"
```

Every photo under the input folder is included, in all subfolders. You can give several
folders or files.

**Several cameras at once.** Events follow one camera's timeline, so each camera needs its
own output folder. When the photos are in folders named `Site 1`, `Site 2`, …, `--per-site`
sorts each into `<output>/Site N/`:

```bash
moosevision sort "/photos/Moose Cameras" -o /sorted --per-site
```

Without `--per-site`, moosevision refuses to mix sites in one output folder. Photos outside any
`Site N` folder go to `<output>/unknown-site/`.

**Running again is cheap.** Each photo's model results are saved in `labels.jsonl` in the
output folder. The next run reuses them and only runs the models on new photos. That makes
it quick to:

- add newly collected photos and sort again;
- change a setting such as `--carry-moose-secs` or `--ignore-species` and sort again. These are
  applied to the saved results, so no models run.

Settings that change what the models see do re-run them: `--distractors`,
`--detection-threshold`, `--crop-pad`, `--info-bar-fraction`, and a different models folder.

Folders and links that no longer apply after a re-run are removed. Your photos are never touched.

**Other ways to run it:**

| | |
|---|---|
| `--dry-run` | label and print the results; write nothing |
| `--labels-only` | only fill `labels.jsonl`; make no folders. Use it to run the slow labelling on one computer (e.g. Windows with a GPU) and sort on another. The label store recognizes photos by their content, so the paths may differ between the two |
| `--labels FILE` | keep the label store somewhere else, e.g. one store shared by several output folders |

## What you get

```
<output>/
  2024-10-08_181454_moose/     an event: links to its photos
  unsure/                      photos with an animal that couldn't be named
  events.csv                   one row per event
  results.jsonl                one line per photo: its labels, event and scores
  labels.jsonl                 saved model results (the cache for the next run)
  links.json                   what was placed where (used to tidy up on re-runs)
```

**Event folders** are named `<date>_<start time>_<animals>`. The animals are every animal seen
in the event, moose first, then human, dog, wild_canid, cougar, deer, elk, turkey. An event
where no animal could be named is called `unidentified`. Photos with no animal at all belong to
no event and aren't placed anywhere.

**Photos are linked, not copied.** By default each event folder holds symbolic links to the
original photos, so sorting takes no disk space. `--link-mode` chooses how:

| Mode | |
|---|---|
| `auto` (default) | symbolic links where possible, else hard links, else copies |
| `symlink` | symbolic links. They break if the originals are moved, and Windows can't open links made on Linux |
| `hardlink` | hard links: real files that share the original's data, so no extra space. Windows Explorer opens them. Output must be on the same drive as the photos |
| `copy` | real copies, for handing the sorted folders to someone else |

With hard links, a photo in an event folder *is* the original. Deleting it from the event
folder is safe, but editing it (rotating, saving over it) changes the original.

If two photos in the same event have the same file name (from different camera folders), the
second gets a short tag added to its name.

**`events.csv`** has one row per event: `folder`, `name`, `type` (`moose`, `mixed` or
`other`), `start`, `end`, `photos`, then how many photos show each animal (`human`, `dog`,
`wild_canid`, `cougar`, `deer`, `elk`, `turkey`, `moose`, `unidentified`).

**`results.jsonl`** has one JSON object per photo: `path`, `taken`, `event_folder`,
`labels`, `source` (`manual` when a person labelled it, else `moosevision`), `model_labels`
(what moosevision alone decided), `unsure`, `probabilities`, and which rules added a label
(`smoothed`, `carried`, `from_event`, see below).

**Labels inside the photos.** `--export` turns the event folders into real copies, each with its
labels as XMP keywords (`dc:subject`), like moose-identifier's export. `--export` alone does it
in the output folder; `--export DIR` writes the tree (plus `events.csv`, `results.jsonl` and
`labels.jsonl`) to `DIR`, or `DIR/Site N` with `--per-site`. `--zip` also writes `<folder>.zip`
(or `--zip PATH`, one folder only). `unsure/` stays links. The originals are never changed; a
photo that already carries XMP from another program is copied without keywords, with a warning.
Export again after the labels change: each copy is re-made from its original.

### Times

Photo times are reported exactly as the camera's clock shows them, with nothing added or
converted. Keep the camera clocks on local time: a photo stamped 06:00 is listed as 06:00,
whether it was taken in February or July. Event grouping, folder names, `events.csv` and
`results.jsonl` all use that time, e.g. `2024-10-08T18:14:54`.

So keep the cameras accurate. After a daylight-saving change, photos taken before a camera's
clock was reset are an hour off.

`labels.jsonl` also records when each photo was labelled, in this computer's local time.

Only if every camera was kept on one fixed offset all year (no daylight-saving change) can
`--camera-tz` add it to every written time, e.g. `--camera-tz MST` gives
`2024-10-08T18:14:54-07:00`. Accepted values: `MDT`, `MST`, `CDT`, `CST`, `EDT`, `EST`, `PDT`,
`PST`, `AKDT`, `AKST`, `UTC`, an offset such as `-06:00`, `-6` or `+0530`, or `none` (the
default).

## How photos are labelled

1. **Is there an animal?** MegaDetector draws a box around each animal and person, with a
   confidence. A box of at least `--animal-threshold` (0.4) means an animal is there.
2. **Which animal?** Each animal box is cut out and BioCLIP scores it against the species list.
   A photo with several animals gets every species found, e.g. `deer, moose`.

| The box's top species | Label |
|---|---|
| moose | `moose`, whatever its score |
| deer, elk, cougar, turkey | that species, if its score is at least `--other-min-confidence` (0.5) |
| dog, coyote, fox, wolf | `wild_canid` when the canids together reach 0.5. Only a near-certain dog (above `--dog-min-confidence`, 0.9) is `dog`. Pets are dogs |
| anything else (raccoon, bobcat, bird, …) | nothing |
| a person box | `human`, if its confidence is at least `--human-threshold` (0.6) |

A photo with an animal but no name is `unidentified` and goes to `unsure/`. A photo without
an animal is `no_animal`. Boxes too small to identify, such as a sliver of an animal at the
edge of the frame (`--min-box-side`), mean an animal is there but name nothing.

3. **Help from neighbouring photos.** A moose seen from behind is often unclear, while the
   frames around it show its head. Three rules use that:

   | Rule | What it does | Setting |
   |---|---|---|
   | Smoothing | a photo gains an animal it was unsure about (score between `--unsettled-min` and the threshold, or a moose score of at least `--smooth-min-moose`) when the photo just before or after it shows that animal for sure | `--smooth` (on) |
   | Carry-over | an unidentified photo taken within N seconds after a moose photo becomes moose | `--carry-moose-secs` (10; 0 turns it off) |
   | Event consensus | in an event with at least N moose photos and no other animal species, unidentified photos become moose | `--event-moose-min` (3; 0 turns it off) |

   Carry-over and event consensus never label a photo moose when it confidently shows another
   species, or might be a deer, elk, cougar, dog, wild canid or turkey. None of these rules
   chain: a label added to one photo doesn't spread to the next.

4. **Events.** Photos with an animal are grouped in time. A gap of 10 minutes or more with no
   animal starts a new event. An event has no maximum length.

### Tuning for your cameras

- **Species that can't occur at your cameras** steal score from moose. A dark moose may score
  higher as a black bear, cow or horse than as a moose. List them with `--ignore-species`, e.g.
  `--ignore-species "cow,horse,black bear"`, so they can never be a box's top species. This
  needs no re-labelling.
- **The species list** (`--distractors`) gives BioCLIP more choices, so non-target animals are
  called what they are and not a moose or deer. Only species in the models folder's
  `text-embeddings.json` can be used. The current models include `coyote`, `fox`, `red fox`,
  `gray wolf`, `black bear`, `bobcat`, `rabbit`, `snowshoe hare`, `squirrel`, `raccoon`, `bird`,
  `turkey`, `cow`, `domestic cow`, `horse`, `mule deer` and `white-tailed deer`. Changing the
  list re-runs the models.
- **Info bar.** Most trail cameras print a bar with the date and temperature along the bottom
  of the photo. `--info-bar-fraction` (0.06 = 6% of the height) is cut off before detection.

## Review and correct labels

[moose-review](../moose-review) is a browser app for checking moosevision's labels and fixing
them. Its backend is part of this program:

```bash
moosevision serve "/photos/Moose Cameras" -o /sorted --per-site
```

Give it the same photos, output folder and settings as `sort`. It shows every photo with its
labels and lets you label any photo by hand. It never runs the models (only `manifest.json` in the
models folder is read).

**Labels a person gives replace moosevision's.** They're stored in the label store (`labels.jsonl`)
next to the model results, under `"manual"`, keyed by the photo's content. No rule (smoothing,
carry-over, event consensus) changes them, but they help their neighbours: a photo labelled moose
by hand can confirm an unsure moose in the next frame. They stay when you sort again with other
settings or other models, and every `sort` uses them. A photo with manual labels doesn't need the
models at all. Labels of your own, such as `bobcat`, name events after the usual animals
(`moose-deer-bobcat`) and are written to `results.jsonl`, but have no column in `events.csv`.

| | |
|---|---|
| `--listen` / `MOOSEVISION_LISTEN` | address, default `127.0.0.1:8080` (`0.0.0.0:8080` only in a container) |
| `--web` / `MOOSEVISION_WEB` | also serve moose-review's built app (`dist/`) from here |

The app's *Apply to folders* runs the same sort from the stored results (no models), and its
*Export with labels* runs `--export` (into `MOOSEVISION_EXPORT` if set).

## Settings

Every setting is a command-line flag or a `MOOSEVISION_*` environment variable. Flags win.
On/off settings accept `true/false/yes/no/1/0`, and as flags they're written `--per-site` or
`--smooth=false`.

### Sorting

| Flag | Environment variable | Default | |
|---|---|---|---|
| `<inputs>` | `MOOSEVISION_INPUT` | (required) | photo folders or files; in the variable, separate several with `;` |
| `-o, --out` | `MOOSEVISION_OUTPUT` | `sorted` | output folder |
| `--per-site` | `MOOSEVISION_PER_SITE` | `false` | one output folder per `Site N` |
| `--labels` | `MOOSEVISION_LABELS` | `<out>/labels.jsonl` | label store |
| `--link-mode` | `MOOSEVISION_LINK_MODE` | `auto` | `auto`, `symlink`, `hardlink` or `copy` |
| `--camera-tz` | `MOOSEVISION_CAMERA_TZ` | `none` | `none`: times exactly as the camera shows them. A fixed zone (`MST`, `-07:00`, …) is added to every time |
| `-n, --dry-run` | `MOOSEVISION_DRY_RUN` | `false` | label and print only |
| `--labels-only` | `MOOSEVISION_LABELS_ONLY` | `false` | only fill the label store |
| `--threads` | `MOOSEVISION_THREADS` | `0` | threads reading photos (0 = one per CPU core) |
| `--export [DIR]` | `MOOSEVISION_EXPORT` | (off) | after sorting, make the event folders copies with XMP keywords: in place, or into `DIR` |
| `--zip [PATH]` | `MOOSEVISION_ZIP` | (off) | with `--export`: also zip the exported folder |

### Engine

| Flag | Environment variable | Default | |
|---|---|---|---|
| `--models` | `MOOSEVISION_MODELS` | `models` | the models folder |
| `--providers` | `MOOSEVISION_PROVIDERS` | `cuda,migraphx,directml,cpu` | engines to try, in order; ones not built in are skipped |
| `--gpu` | `MOOSEVISION_GPU` | `auto` | `auto` (most video memory), a GPU number from `doctor`, or part of its name, e.g. `RTX` |

### Labelling

These apply to the saved model results, so changing them needs no new model runs, except
where noted.

| Flag | Environment variable | Default | |
|---|---|---|---|
| `--animal-threshold` | `MOOSEVISION_ANIMAL_THRESHOLD` | `0.4` | box confidence that means an animal is there |
| `--human-threshold` | `MOOSEVISION_HUMAN_THRESHOLD` | `0.6` | person-box confidence that names a human. A weaker person box still counts as an animal |
| `--other-min-confidence` | `MOOSEVISION_OTHER_MIN_CONFIDENCE` | `0.5` | score needed to name deer, elk, cougar, turkey or wild_canid |
| `--dog-min-confidence` | `MOOSEVISION_DOG_MIN_CONFIDENCE` | `0.9` | a canid is `dog` only above this, otherwise `wild_canid` |
| `--unsettled-min` | `MOOSEVISION_UNSETTLED_MIN` | `0.2` | below this an animal is ruled out; above it, smoothing may confirm it |
| `--smooth` | `MOOSEVISION_SMOOTH` | `true` | smoothing from neighbouring photos |
| `--smooth-min-moose` | `MOOSEVISION_SMOOTH_MIN_MOOSE` | `0.1` | moose score smoothing needs when moose isn't the top species |
| `--carry-moose-secs` | `MOOSEVISION_CARRY_MOOSE_SECS` | `10` | carry-over window in seconds (0 = off) |
| `--event-moose-min` | `MOOSEVISION_EVENT_MOOSE_MIN` | `3` | moose photos an event needs for event consensus (0 = off) |
| `--min-box-side` | `MOOSEVISION_MIN_BOX_SIDE` | `0.06` | boxes smaller than this fraction of the photo name nothing |
| `--ignore-species` | `MOOSEVISION_IGNORE_SPECIES` | (none) | species that can't occur at your cameras |
| `--distractors` | `MOOSEVISION_DISTRACTORS` | `coyote,fox,black bear,bobcat,rabbit,squirrel,raccoon,bird,turkey,cow,horse` | more species to choose from. **Re-runs the models** |
| `--detection-threshold` | `MOOSEVISION_DETECTION_THRESHOLD` | `0.2` | boxes below this aren't saved. **Re-runs the models** |
| `--info-bar-fraction` | `MOOSEVISION_INFO_BAR_FRACTION` | `0.06` | height of the camera's info bar. **Re-runs the models** |
| `--crop-pad` | `MOOSEVISION_CROP_PAD` | `0.15` | space kept around each animal before naming it. **Re-runs the models** |
| `--crop-max-side` | `MOOSEVISION_CROP_MAX_SIDE` | `518` | larger cut-outs are shrunk first (pixels). Applies only to photos labelled after the change |

`moosevision sort --help` and `moosevision doctor --help` list them all.

## Docker

The Docker image runs moosevision on the CPU. `docker-compose.yml` is at the root of this
repository (one folder up); run these commands there.

1. Copy the example settings and edit them:

   ```bash
   cp .env.example .env
   ```

   | Setting in `.env` | |
   |---|---|
   | `PHOTOS_DIR` | the photos to sort (mounted read-only) |
   | `OUTPUT_DIR` | where the event folders go |
   | `MODELS_DIR` | the models folder |
   | `UID`, `GID` | your user and group id (`id -u`, `id -g`), so the output belongs to you |
   | `MOOSEVISION_*` | any setting from [Settings](#settings) |

2. Build the image and run:

   ```bash
   docker compose build
   docker compose run --rm sort doctor     # check the setup
   docker compose run --rm sort            # sort
   ```

   `docker compose up -d` starts the review app (moose-review) with the same settings.

The photos and output are mounted at the same paths inside the container as on your computer,
so the links in the event folders point at the real photos and work outside the container too.
Your computer's time zone (`/etc/localtime`) is mounted too, so "labelled at" times are your
local time.

## Troubleshooting

| Problem | What to do |
|---|---|
| `models: MISSING: …/manifest.json not found` | set `MOOSEVISION_MODELS` (or `--models`) to the models folder |
| `no text embedding for ["…"]` | a species in `--distractors` isn't in the models folder. Remove it, or use a models folder that includes it |
| `cannot read capture time` | the photo has no EXIF capture time. It's left out and the run ends with exit code 1. Everything else is sorted |
| `inputs span N camera sites` | add `--per-site`, or sort one site at a time |
| runs on the CPU although there's a GPU | run `doctor`: this build may not include your GPU's engine (see [Install](#install)), or the driver/CUDA/ROCm libraries are missing |
| event-folder photos won't open on Windows | the folders hold Linux symbolic links. Sort with `--link-mode hardlink` (or `copy`) |
| photos are in the wrong events | check the cameras' clocks: events follow the capture times exactly as the camera recorded them |
| some photos failed, events look split | run the same command again: only the failed photos are re-labelled |

**Exit codes:** `0` everything sorted; `1` some photos couldn't be read or labelled (the
rest are sorted); `2` the command couldn't run (e.g. mixed sites without `--per-site`).
