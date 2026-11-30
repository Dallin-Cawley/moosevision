#!/usr/bin/env bash
# Set moosevision up to run with Docker. It starts nothing: ./start.sh (docker compose) runs the app.
#   1. checks Docker, Docker Compose and git
#   2. checks moosevision-ml is here (where the models come from)
#   3. writes .env: your photos and output folders, your user and group
#   4. makes the folders it needs, as you (a folder Docker makes belongs to root)
#   5. finds the GPU and sets the backend up for it (scripts/detect-gpu.sh)
#   6. makes the models, unless they're there (scripts/install-models.sh: a one-off container
#      that exports them and exits)
#
#   ./install.sh                                   # asks for what it needs
#   ./install.sh --photos DIR --output DIR         # or give it (DIR: absolute paths)
#   ./install.sh --cpu                             # don't use a GPU
#   ./install.sh --models-again                    # make the models again (after changing them)
# Safe to run again: it keeps what's set up and only does what's missing.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"
. scripts/lib/env.sh

PHOTOS=""; OUTPUT=""; GPU=auto; MODELS_AGAIN=0
while [ $# -gt 0 ]; do
  case "$1" in
    --photos) PHOTOS="$2"; shift 2 ;;
    --output) OUTPUT="$2"; shift 2 ;;
    --cpu) GPU=cpu; shift ;;
    --models-again) MODELS_AGAIN=1; shift ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
fail() { echo "error: $*" >&2; exit 1; }
ask() {  # ask VAR "question" "default"
  local answer
  [ -t 0 ] || fail "$2: not given (run in a terminal to be asked, or see --help)"
  read -r -p "$2${3:+ [$3]}: " answer
  printf -v "$1" '%s' "${answer:-$3}"
}

# ------------------------------------------------------------------ 1
step "1/6 Checking Docker and git"
command -v git >/dev/null || fail "git not found"
command -v docker >/dev/null || fail "Docker not found: install Docker Engine (https://docs.docker.com/engine/install/)"
docker compose version >/dev/null 2>&1 || fail "Docker Compose v2 not found (the 'docker compose' plugin)"
docker info >/dev/null 2>&1 || fail "can't talk to Docker: is it running, and are you in the docker group? (sudo usermod -aG docker \$USER, then log in again)"
echo "docker $(docker version -f '{{.Server.Version}}'), $(docker compose version --short | sed 's/^/compose /')"

# ------------------------------------------------------------------ 2
step "2/6 Checking moosevision-ml"
[ -f moosevision-ml/pyproject.toml ] || fail "moosevision-ml/ is missing: this isn't a full copy of the repository"
echo "moosevision-ml: ok"

# ------------------------------------------------------------------ 3
step "3/6 Settings (.env)"
[ -f .env ] || { cp .env.example .env; echo "made .env from .env.example"; }
[ -n "$PHOTOS" ] || { PHOTOS="$(env_get PHOTOS_DIR)"; placeholder "$PHOTOS" && PHOTOS=""; } || true
[ -n "$PHOTOS" ] || ask PHOTOS "Folder with your trail-camera photos (absolute path; 'Site N' subfolders are fine)" ""
PHOTOS="${PHOTOS%/}"
case "$PHOTOS" in /*) ;; *) fail "the photos folder must be an absolute path: $PHOTOS" ;; esac
[ -d "$PHOTOS" ] || fail "no such folder: $PHOTOS"
[ -n "$OUTPUT" ] || { OUTPUT="$(env_get OUTPUT_DIR)"; placeholder "$OUTPUT" && OUTPUT=""; } || true
[ -n "$OUTPUT" ] || ask OUTPUT "Folder for the event folders and labels (made if missing)" "$(dirname "$PHOTOS")/sorted"
OUTPUT="${OUTPUT%/}"
case "$OUTPUT" in /*) ;; *) fail "the output folder must be an absolute path: $OUTPUT" ;; esac
case "$PHOTOS/" in "$OUTPUT"/*) fail "the output folder can't be the photos folder or contain it" ;; esac
env_set PHOTOS_DIR "$PHOTOS"
env_set OUTPUT_DIR "$OUTPUT"
env_set UID "$(id -u)"
env_set GID "$(id -g)"
# several "Site N" folders: each site is sorted on its own (as the app does for its own workspaces)
sites=$(find "$PHOTOS" -type d -iregex '.*/site ?[0-9]+' 2>/dev/null | sed -E 's|.*/[Ss]ite ?([0-9]+)$|\1|' | sort -u | wc -l)
if [ "$sites" -gt 1 ]; then env_set MOOSEVISION_PER_SITE true; per_site="yes ($sites sites)"; else per_site=no; fi
MODELS="$(env_get MODELS_DIR)"; placeholder "$MODELS" && { env_unset MODELS_DIR; MODELS=""; }
echo "photos      $PHOTOS"
echo "output      $OUTPUT"
echo "per site    $per_site"
echo "you         $(id -u):$(id -g)"

# ------------------------------------------------------------------ 4
step "4/6 Folders"
MODELS="${MODELS:-$ROOT/models}"
DATA="$(env_get DATA_DIR)"; DATA="${DATA:-$ROOT/data}"
case "$DATA" in /*) ;; *) DATA="$ROOT/${DATA#./}" ;; esac
case "$MODELS" in /*) ;; *) MODELS="$ROOT/${MODELS#./}" ;; esac
for d in "$OUTPUT" "$MODELS" "$DATA"; do
  mkdir -p "$d" 2>/dev/null && [ -w "$d" ] || fail "can't write to $d"
  echo "ok          $d"
done

# ------------------------------------------------------------------ 5
step "5/6 GPU"
if [ "$GPU" = cpu ]; then
  env_set MOOSEVISION_ENGINE cpu
  env_set COMPOSE_FILE docker-compose.yml
  env_unset RENDER_GID
  echo "--cpu: the models run on the CPU"
else
  scripts/detect-gpu.sh | sed '/^Now: /d'
fi

# ------------------------------------------------------------------ 6
step "6/6 Models"
if [ -f "$MODELS/manifest.json" ] && [ "$MODELS_AGAIN" = 0 ]; then
  echo "already in $MODELS ($(du -sh "$MODELS" | cut -f1)); --models-again makes them again"
else
  echo "making them into $MODELS: downloads PyTorch and the weights once (several GB, a few minutes)"
  MODELS_DIR="$MODELS" scripts/install-models.sh
fi

# ------------------------------------------------------------------ done
port="$(env_get PORT)"; port="${port:-8765}"
step "Set up"
cat <<EOF
install.sh doesn't start anything. Start the app with:

  ./start.sh                                       docker compose up, then http://localhost:$port

or Docker Compose itself (it reads .env, GPU included):
  docker compose up -d --build                     start (the first time builds the images)
  docker compose exec backend moosevision doctor   where the models run (GPU or CPU), and how fast
  docker compose logs -f backend                   what it's doing
  docker compose down                              stop

Run ./install.sh again after pulling changes or moving your photos: it only does what's missing.
EOF
