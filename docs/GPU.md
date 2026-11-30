# Running the models on your GPU

moosevision runs two models per photo (MegaDetector, then BioCLIP on each animal it finds) through
[ONNX Runtime](https://onnxruntime.ai). ONNX Runtime reaches a GPU through an **execution provider**
("engine" here): OpenVINO for Intel, CUDA for NVIDIA, MIGraphX for AMD, DirectML on Windows.

`./install.sh` (and `scripts/detect-gpu.sh` on its own) finds the GPU and sets `.env` up for it.
Today the Docker setup has an image for **Intel GPUs**; on anything else it runs on the CPU and tells
you so. This page is how to check what you get, and how to bring up another GPU.

## How the engine is chosen

- `MOOSEVISION_PROVIDERS` lists engines in order (default `cuda,migraphx,directml,openvino,cpu`). The
  first one **built into the binary** is used. Which ones are built in is fixed when the backend image
  is built (`MOOSEVISION_ENGINE`, the Dockerfile's `ENGINE`).
- `MOOSEVISION_GPU` picks the device: `auto`, a number, or a name (OpenVINO: `GPU`, `GPU.1`, `NPU`).
- If the engine can't load a model (no device in the container, a driver missing or too old), that
  model runs on the CPU instead. A run in the app then shows *"the GPU couldn't be used"* with the
  reason, and `docker compose logs backend` has it too.

Check any time:

```bash
docker compose exec backend moosevision doctor
#   engines     built in: OpenVINO, CPU
#   will run on GPU: GPU via OpenVINO   (MOOSEVISION_GPU=auto)
#   speed       MegaDetector, ms per image:
#                  245  GPU: GPU via OpenVINO  <- used
```

A line like `CPU (OpenVINO failed to load: …)` under *speed* means the GPU isn't being used; the text
after `failed to load` says why. For scale: on an Intel Arc 140V, about 250 ms a photo on the GPU
and about 1.6 s on the CPU.

## Intel (supported)

Arc cards, and the Xe graphics of Core Ultra (Meteor Lake, Lunar Lake, Arrow Lake) and 11th–14th gen
Core. `detect-gpu.sh` sets:

```ini
MOOSEVISION_ENGINE=openvino
COMPOSE_FILE=docker-compose.yml:docker-compose.intel-gpu.yml
RENDER_GID=991            # the group of /dev/dri/renderD128 on your machine
```

The image brings its own user-space driver (Intel compute runtime from Ubuntu 26.04) and OpenVINO; the
host only needs the kernel driver (`i915` or `xe`, in any recent kernel). If it doesn't work:

| `doctor` / log says | Do |
|---|---|
| `GPU.0 is not found` / no device | Is `/dev/dri/renderD*` there on the host (`ls -l /dev/dri`)? Is `COMPOSE_FILE` in `.env`? |
| `Permission denied` on `/dev/dri` | `RENDER_GID` must be the group of `/dev/dri/renderD*`: run `scripts/detect-gpu.sh` again |
| a newer GPU than the driver knows | Rebuild on a newer base image: in `moosevision-rs/Dockerfile`, `runtime-openvino` uses `ubuntu:26.04` |
| several GPUs, the wrong one used | `MOOSEVISION_GPU=GPU.1` in `.env` (OpenVINO numbers them `GPU.0`, `GPU.1`, …) |

The Intel **NPU** (`/dev/accel/accel0`) isn't used: its user-space driver isn't packaged for the
image. To try it, install Intel's `linux-npu-driver` in the `runtime-openvino` stage, pass
`/dev/accel` in `docker-compose.intel-gpu.yml`, and set `MOOSEVISION_GPU=npu`.

`MOOSEVISION_OPENVINO_PRECISION=FP16` is about 20% faster than the default `FP32`, but on close calls
between two species it can pick the other one (see *Checking the results* below).

## NVIDIA (to set up)

Needs the NVIDIA driver on the host and the
[NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html)
so containers can use the GPU:

```bash
nvidia-smi                                         # the driver works
sudo nvidia-ctk runtime configure --runtime=docker && sudo systemctl restart docker
docker run --rm --gpus all ubuntu nvidia-smi       # a container sees the GPU
```

Then the project needs a CUDA image and compose file, following the Intel ones:

1. **Image** — in `moosevision-rs/Dockerfile`, a `cuda` engine: build with `--features cuda` (ONNX
   Runtime with CUDA is downloaded at build time), and a `runtime-cuda` stage on an
   `nvidia/cuda:<12.x>-cudnn-runtime-ubuntu24.04` image whose CUDA and cuDNN versions match what that
   ONNX Runtime build expects (see the `ort` crate's docs for the version in `Cargo.toml`):

   ```dockerfile
   # in the build stage's case:  cuda) FEATURES="--features cuda" ;;
   FROM nvidia/cuda:12.8.0-cudnn-runtime-ubuntu24.04 AS runtime-cuda
   ENV MOOSEVISION_PROVIDERS=cuda,cpu
   ```
   The binary has to run on that image's glibc: build it on a base no newer than the runtime one.
2. **Compose** — `docker-compose.nvidia-gpu.yml`:

   ```yaml
   services:
     backend:
       environment:
         MOOSEVISION_PROVIDERS: cuda,cpu
       deploy:
         resources:
           reservations:
             devices:
               - driver: nvidia
                 count: 1
                 capabilities: [gpu]
   ```
3. **Detection** — in `scripts/detect-gpu.sh`, where it reports an NVIDIA GPU: set `engine=cuda` and
   `files=docker-compose.yml:docker-compose.nvidia-gpu.yml` when `docker info` lists the `nvidia`
   runtime.

Then `./install.sh`, `docker compose up -d --build`, and `doctor` should say `GPU: device 0 via CUDA`.

## AMD (to set up)

On Linux, through ROCm and the MIGraphX engine. Needs ROCm's kernel driver on the host (`/dev/kfd`
and `/dev/dri` exist) and a GPU ROCm supports. The pattern is the same as Intel's, because ONNX
Runtime with MIGraphX isn't a ready download for the Rust build either:

1. Build with `--no-default-features --features migraphx` plus `ort/load-dynamic` (as the `openvino`
   feature does), and load an ONNX Runtime built with MIGraphX at run time (`ORT_DYLIB_PATH`): from
   AMD's ROCm ONNX Runtime packages, or built from source with `--use_migraphx`. Check its API version
   against the `ort/api-NN` feature (`openvino` uses `api-24` for ONNX Runtime 1.24).
2. A `runtime-migraphx` stage on a `rocm/dev-ubuntu-24.04` (or similar) image with MIGraphX.
3. `docker-compose.amd-gpu.yml`: `devices: [/dev/kfd, /dev/dri]` and `group_add` with the `video` and
   `render` groups' ids.
4. Detection in `scripts/detect-gpu.sh`, as for NVIDIA.

## Without Docker

`cargo build --release` gives a CPU build. GPU builds:

| GPU | Build | Runs with |
|---|---|---|
| any, Windows | `cargo build --release --features directml` | nothing else; `MOOSEVISION_GPU` picks the card |
| NVIDIA | `cargo build --release --features cuda` | CUDA and cuDNN on the machine |
| Intel | `cargo build --release --no-default-features --features openvino` | `ORT_DYLIB_PATH` = `libonnxruntime.so.1.24.1` from the `onnxruntime-openvino` 1.24.1 wheel (its `onnxruntime/capi/` folder, also on `LD_LIBRARY_PATH`), and Intel's compute runtime |

`moosevision doctor` shows what it will use.

## Adding an engine: checklist

1. `moosevision-rs/src/gpu.rs`: the `Provider`, its name, and how `MOOSEVISION_GPU` maps to a device.
2. `moosevision-rs/src/models.rs` (`execution_provider`): how to set it up for a session.
3. `moosevision-rs/Cargo.toml`: a feature that enables it in `ort`.
4. `moosevision-rs/Dockerfile`: an `ENGINE` value, its build features and a `runtime-<engine>` stage.
5. `docker-compose.<gpu>.yml`: give the container the device.
6. `scripts/detect-gpu.sh`: recognise the GPU and write `MOOSEVISION_ENGINE`, `COMPOSE_FILE` (and any
   group ids) to `.env`.
7. Check it: `doctor` says the GPU is used, and the results match the CPU's (below).

## Checking the results

A GPU can compute slightly differently from the CPU (reduced precision especially), and BioCLIP's
species scores magnify small differences. Label the same few dozen photos both ways and compare:

```bash
# CPU, and the GPU (in the backend container); --labels-only writes only labels.jsonl
docker compose exec -e MOOSEVISION_PROVIDERS=cpu backend moosevision sort "$PHOTOS" -o /tmp/cpu --labels-only
docker compose exec backend moosevision sort "$PHOTOS" -o /tmp/gpu --labels-only
```

Compare each photo's `raw.detections` (by `sha256`) in the two `labels.jsonl` files: box
confidences and species scores should agree to a few thousandths, and the top species should be the
same. With OpenVINO in `FP32` they matched the CPU exactly on the photos tried; in `FP16`, one photo
in 30 changed its top species.
