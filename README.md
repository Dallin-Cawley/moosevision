# moosevision

Sort trail-camera photos by the animals in them, then check and correct the labels in a browser.

| Folder | |
|---|---|
| [`moosevision-rs/`](moosevision-rs) | the `moosevision` program (Rust): labels photos and files them into event folders; also the app's API |
| [`moose-review/`](moose-review) | the web app (Vue): browse, label, verify and export photos |
| [`moosevision-ml/`](moosevision-ml) | Python research code, and where the models come from |
| [`docs/GPU.md`](docs/GPU.md) | which GPUs work, and adding another |

## Install and start

Needs Docker (with Compose) and git.

```bash
git clone git@git.championtourney.com:/timmy2654/moosevision.git
cd moosevision
./install.sh    # set up: asks for your photos and output folders
./start.sh      # start: http://localhost:8765
```

- **`install.sh`** sets up and starts nothing: it writes `.env`, finds your GPU and downloads the
  models (about 900 MB, once). Run it again after pulling changes. `--cpu` skips the GPU; `--help` lists the rest.
- **`start.sh`** starts the app with Docker Compose and says whether the models run on the GPU or the
  CPU. It leaves an unchanged running app alone and won't restart one that's labelling photos (`--force` will).

Day to day:

```bash
./start.sh                                       # start, or update after a git pull
docker compose down                              # stop
docker compose logs -f backend                   # what it's doing
docker compose exec backend moosevision doctor   # GPU or CPU, and how fast
```

## Using it

Everything happens in the app: pick a **workspace** (a photos folder and its output folder), click
**Run moosevision** to label the photos, check and correct the labels, then **Apply to folders** and
**Export with labels**. Hover a button's ⓘ for what it does. See [moose-review/README.md](moose-review/README.md).

## GPU

The models run on an Intel GPU (Arc, or Core Ultra graphics) by default, several times faster than the CPU, and
fall back to the CPU only if the GPU can't be used (the app says so). `install.sh` finds the GPU;
`scripts/detect-gpu.sh --check` shows what it found. NVIDIA and AMD aren't set up yet: see
[docs/GPU.md](docs/GPU.md).

## Models

Two models: MegaDetector finds animals and people, and BioCLIP names the species. Which ones, and the
species to choose from, are set in [`moosevision-ml/configs/default.yaml`](moosevision-ml/configs/default.yaml).
After changing them, run `scripts/install-models.sh` (`--text-only` if you only added species).

More: [moosevision-rs/README.md](moosevision-rs/README.md) (settings, how photos are labelled, the
command line).
