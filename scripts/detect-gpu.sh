#!/usr/bin/env bash
# Find this machine's GPU and set .env up so docker compose runs the models on it.
#   scripts/detect-gpu.sh          # detect, then write the settings into .env
#   scripts/detect-gpu.sh --check  # only say what it found; change nothing
# Then: docker compose up -d --build
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
CHECK=0
case "${1:-}" in --check) CHECK=1 ;; "") ;; -h|--help) sed -n '2,5p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;; *) echo "unknown option: $1" >&2; exit 2 ;; esac

gpus="$( (lspci 2>/dev/null || true) | grep -iE 'vga|3d controller|display controller' || true)"
echo "GPUs:"; [ -n "$gpus" ] && sed 's/^/  /' <<<"$gpus" || echo "  none found (lspci)"

render=""
for d in /dev/dri/renderD*; do [ -e "$d" ] && render="$d" && break; done

engine=cpu; files="docker-compose.yml"; gid=""
if grep -qiE 'intel' <<<"$gpus" && [ -n "$render" ]; then
  engine=openvino
  files="docker-compose.yml:docker-compose.intel-gpu.yml"
  gid="$(stat -c %g "$render")"
  echo "Intel GPU: $render (group $gid) -> OpenVINO"
  [ -e /dev/accel/accel0 ] && echo "note: an Intel NPU (/dev/accel) is here too; the image has no NPU driver, so the GPU is used."
fi
if [ "$engine" = cpu ] && grep -qi nvidia <<<"$gpus"; then
  echo "NVIDIA GPU found, but this project has no NVIDIA (CUDA) image yet."
  if docker info 2>/dev/null | grep -qi 'runtimes:.*nvidia'; then
    echo "  Docker's NVIDIA runtime is installed, so it can be added: see docs/GPU.md (NVIDIA)."
  else
    echo "  It needs the NVIDIA Container Toolkit, then an image: see docs/GPU.md (NVIDIA)."
  fi
fi
if [ "$engine" = cpu ] && grep -qiE 'amd|ati' <<<"$gpus"; then
  echo "AMD GPU found, but this project has no AMD (ROCm/MIGraphX) image yet${render:+ ($( [ -e /dev/kfd ] && echo "/dev/kfd is here" || echo "no /dev/kfd: the ROCm kernel driver isn't loaded"))}: see docs/GPU.md (AMD)."
fi
[ "$engine" = cpu ] && echo "-> the models run on the CPU"

if [ "$CHECK" = 1 ]; then exit 0; fi

. "$ROOT/scripts/lib/env.sh"
[ -f .env ] || cp .env.example .env
env_set MOOSEVISION_ENGINE "$engine"
env_set COMPOSE_FILE "$files"
if [ -n "$gid" ]; then env_set RENDER_GID "$gid"; else env_unset RENDER_GID; fi
echo
echo "wrote to .env:"; grep -E '^(MOOSEVISION_ENGINE|COMPOSE_FILE|RENDER_GID)=' .env | sed 's/^/  /'
echo "Now: docker compose up -d --build   (then: docker compose exec backend moosevision doctor)"
