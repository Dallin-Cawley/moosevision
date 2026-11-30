# moosevision

Sort trail-camera photos by the animals in them, then check and correct the labels in a browser.

| Folder | |
|---|---|
| [`moosevision-rs/`](moosevision-rs) | `moosevision`, a single Rust program: `sort` labels photos with MegaDetector + BioCLIP and places them into event folders; `serve` is the API behind moose-review |
| [`moose-review/`](moose-review) | the review app (Vue + Vite): every photo as a thumbnail, labelling by hand, re-sorting the folders from your labels, and exporting them with the labels as XMP keywords |
| [`moosevision-ml/`](moosevision-ml) | the Python research code (training, Label Studio export, the original sorter), and where the models come from |
| `install.sh`, `start.sh` | set it up, then start it (see below) |
| `scripts/` | the steps on their own: `install-models.sh` (the models), `detect-gpu.sh` (the GPU) |
| `docker-compose.yml` | runs it all; `docker-compose.intel-gpu.yml` adds an Intel GPU |
| [`docs/GPU.md`](docs/GPU.md) | which GPUs work, and how to bring up another one |

## Install

Needs Docker (Engine with the Compose plugin) and git. On Linux:

```bash
git clone git@git.championtourney.com:/timmy2654/moosevision.git
cd moosevision
./install.sh    # set up: asks for your photos and output folders (or --photos DIR --output DIR)
./start.sh      # start it: http://localhost:8765
```

`install.sh` only sets up; it starts nothing. It checks Docker, writes `.env` (your folders, your user,
one output tree per camera site if there are `Site N` folders), finds the GPU
(`scripts/detect-gpu.sh`), and makes the models (`scripts/install-models.sh`, about 900 MB, once).
Run it again after pulling changes: it only does what's missing. `--cpu` skips the GPU, `--help` for
the rest.

`start.sh` runs `docker compose up -d --build` (the first time builds the images; after pulling changes,
only what changed), waits until the app answers, and says where the models run (GPU or CPU).
`./start.sh --logs` then follows the backend's log. Stop with `docker compose down`. It checks the
setup first and says to run `install.sh` if something's missing. Already running with nothing changed,
it leaves the app as it is; it won't restart it while moosevision is labelling photos (`--force` does).

A plain `docker compose up -d --build` restarts the app even when nothing changed: Docker's build
attestations differ every build. `start.sh` turns them off (`BUILDX_NO_DEFAULT_ATTESTATIONS=1`); do the
same to get that with Compose directly.

## Docker

```bash
docker compose up -d --build       # start (or update): http://localhost:8765
docker compose exec backend moosevision doctor   # check the engine, GPU and models
docker compose logs -f backend     # what it's doing
docker compose down                # stop it
```

Everything happens in the app: pick a workspace, **Run moosevision** on it (the models, on the GPU),
check and correct the labels, apply them to the event folders, export. Two services:

- `backend`: `moosevision serve`, the app's API. It sorts a workspace when the app asks, as a
  background job you can follow and stop, and keeps its workspaces in a SQLite database in
  `DATA_DIR` (default `./data`, mounted at `/data`). Not published to the host.
- `frontend`: the app on nginx at `127.0.0.1:PORT`, passing `/api/` on to the backend.

`moosevision sort` still works on the command line, outside Docker, for scripts.

## GPU

The GPU is the default. The backend image (`MOOSEVISION_ENGINE=openvino`) runs the models on an Intel
GPU (Arc, or the Xe graphics of Core Ultra / Lunar Lake) through OpenVINO, and falls back to the CPU
only when it has to: no GPU passed into the container, or its driver fails. A run that falls back says
so in the app ("the GPU couldn't be used, …") and in `docker compose logs backend`.

The container gets the GPU from `docker-compose.intel-gpu.yml` (`/dev/dri` and the `render` group).
`scripts/detect-gpu.sh` finds the GPU and writes `COMPOSE_FILE`, `RENDER_GID` and
`MOOSEVISION_ENGINE` into `.env`, so the plain commands use it:

```bash
scripts/detect-gpu.sh                              # once per machine (--check: only report)
docker compose up -d --build                       # start (or update) with the GPU
docker compose exec backend moosevision doctor     # "will run on GPU: GPU via OpenVINO", and its speed
docker compose logs -f backend                     # what it's doing
docker compose down                                # stop
```

Without `.env`'s `COMPOSE_FILE`, name both files:
`docker compose -f docker-compose.yml -f docker-compose.intel-gpu.yml up -d --build`.

On an Arc 140V, MegaDetector takes about 240 ms a photo on the GPU against about 1.6 s on the CPU in a
container. `MOOSEVISION_OPENVINO_PRECISION` is `FP32` by default, which gives exactly the CPU's results;
`FP16` is about 20% faster, but a close call between two species can come out the other way. Compiled
models are kept in `DATA_DIR/openvino-cache`. `MOOSEVISION_ENGINE=cpu` builds a smaller CPU-only
image. NVIDIA and AMD images aren't set up yet, and the Intel NPU isn't used: see
[docs/GPU.md](docs/GPU.md) for checking what your GPU does and the steps to bring up another one.

## Models

moosevision runs two models, exported to ONNX: MegaDetector (finds animals, people and vehicles) and
BioCLIP (names the species of each animal it found). Which ones, and the species BioCLIP chooses
between, are set in [`moosevision-ml/configs/default.yaml`](moosevision-ml/configs/default.yaml)
(`detector.megadetector_version`, `species.model`, `species.taxonomy`, `sort.distractors`).

`scripts/install-models.sh` makes them (about 900 MB) into `MODELS_DIR`: it builds the `models`
service (moosevision-ml's `Dockerfile`, with CPU-only PyTorch), which downloads the original weights
and exports them into the folder the backend reads; the two containers share it as a bind mount.
Downloaded weights are kept in the `models-cache` volume, so exporting again is quicker.

- `--text-only`: after adding species to the config, only new text embeddings (the `.onnx` files stay).
- `--local`: without Docker, in moosevision-ml's Python venv.

Changing the models changes every stored result's model name: the next run labels every photo
again (your own labels are kept). See
[moosevision-rs/README.md](moosevision-rs/README.md) for building, settings and how photos are
labelled, and [moose-review/README.md](moose-review/README.md) for the review app.
