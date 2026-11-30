#!/usr/bin/env bash
# Install the models moosevision runs: MegaDetector and BioCLIP, exported to ONNX, with the species
# text embeddings (about 900 MB). Which models and species: moosevision-ml/configs/default.yaml.
#
#   scripts/install-models.sh               # with Docker: no Python or PyTorch needed on this machine
#   scripts/install-models.sh --local       # with Python 3.11+ instead (moosevision-ml's venv)
#   scripts/install-models.sh --text-only   # after adding species to the config: only new text embeddings
#
# Where: MODELS_DIR (from the environment, else .env, else ./models), the folder the backend reads.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

MODE=docker; ARGS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --local) MODE=local; shift ;;
    --text-only) ARGS+=(--text-only); shift ;;
    -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done

. "$ROOT/scripts/lib/env.sh"
# MODELS_DIR as docker compose sees it: the environment, else .env, else ./models
[ -n "${MODELS_DIR:-}" ] || MODELS_DIR="$(env_get MODELS_DIR)"
placeholder "$MODELS_DIR" && MODELS_DIR=""
MODELS_DIR="${MODELS_DIR:-./models}"
case "$MODELS_DIR" in /*) ;; *) MODELS_DIR="$ROOT/${MODELS_DIR#./}" ;; esac
# Made here, as you: a folder Docker makes for a bind mount belongs to root.
mkdir -p "$MODELS_DIR" 2>/dev/null && [ -w "$MODELS_DIR" ] || {
  echo "error: can't write to MODELS_DIR=$MODELS_DIR. Set MODELS_DIR in .env to a folder of yours (or remove it for ./models)." >&2
  exit 1
}
export MODELS_DIR
echo "models folder: $MODELS_DIR"

if [ ! -f moosevision-ml/pyproject.toml ]; then
  echo "fetching moosevision-ml (git submodule)…"
  git submodule update --init moosevision-ml
fi

if [ "$MODE" = docker ]; then
  command -v docker >/dev/null || { echo "error: Docker not found; use --local to install with Python instead" >&2; exit 1; }
  export UID GID="${GID:-$(id -g)}"
  docker compose --profile setup build models
  docker compose --profile setup run --rm models "${ARGS[@]}"
else
  (cd moosevision-ml && ./install.sh --runtime cpu --export)
  if [ "${#ARGS[@]}" -gt 0 ]; then
    moosevision-ml/moosevision onnx-export --text-only --out "$MODELS_DIR"
  else
    STAGE="$MODELS_DIR/.export-staging"
    rm -rf "$STAGE"
    moosevision-ml/moosevision onnx-export --out "$STAGE"
    for f in "$STAGE"/*; do [ "$(basename "$f")" = manifest.json ] || mv -f "$f" "$MODELS_DIR/"; done
    mv -f "$STAGE/manifest.json" "$MODELS_DIR/manifest.json"
    rmdir "$STAGE"
  fi
fi

echo
echo "Done. The backend reads the models from $MODELS_DIR:"
echo "  Docker:  docker compose up -d   (MODELS_DIR is mounted at /models)"
echo "  local:   moosevision serve --models \"$MODELS_DIR\""
