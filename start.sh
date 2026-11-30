#!/usr/bin/env bash
# Start moosevision (or update it after pulling changes): builds what changed and starts the app
# with Docker Compose, waits until it answers, and says where the models run. Set up first with
# ./install.sh.
#
#   ./start.sh            # start: http://localhost:8765 (PORT in .env)
#   ./start.sh --logs     # then follow the backend's log (Ctrl-C stops following, not the app)
#   ./start.sh --force    # restart even while moosevision is labelling photos (that run stops)
#
# Running already and nothing changed: it's left running. Something changed (after a git pull):
# that part is rebuilt and restarted.
# Stop with: docker compose down
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"
. scripts/lib/env.sh

LOGS=0; FORCE=0
for arg in "$@"; do
  case "$arg" in
    --logs) LOGS=1 ;;
    --force) FORCE=1 ;;
    -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $arg (see --help)" >&2; exit 2 ;;
  esac
done

fail() { echo "error: $*" >&2; exit 1; }
abs() { case "$1" in /*) echo "$1" ;; *) echo "$ROOT/${1#./}" ;; esac; }

# set up? (missing folders would be made by Docker, as root, so check them here)
command -v docker >/dev/null && docker info >/dev/null 2>&1 || fail "can't talk to Docker: is it running?"
[ -f .env ] || fail "not set up yet: run ./install.sh first"
photos="$(env_get PHOTOS_DIR)"; output="$(env_get OUTPUT_DIR)"
placeholder "$photos" && fail "PHOTOS_DIR isn't set in .env: run ./install.sh"
[ -d "$photos" ] || fail "the photos folder $photos isn't there (moved? run ./install.sh to change it)"
placeholder "$output" && fail "OUTPUT_DIR isn't set in .env: run ./install.sh"
[ -d "$output" ] || fail "the output folder $output isn't there: run ./install.sh to make it"
models="$(abs "$(env_get MODELS_DIR)")"; [ "$models" = "$ROOT/" ] && models="$ROOT/models"
[ -f "$models/manifest.json" ] || fail "no models in $models: run ./install.sh (it makes them)"
data="$(abs "$(env_get DATA_DIR)")"; [ "$data" = "$ROOT/" ] && data="$ROOT/data"
[ -d "$data" ] || fail "the data folder $data isn't there: run ./install.sh to make it"

port="$(env_get PORT)"; port="${port:-8765}"

# a restart would stop a run of the models half way (what's labelled is kept, but still)
running="$(curl -s -m 3 "http://127.0.0.1:$port/api/workspaces" 2>/dev/null | grep -o '"running":true' || true)"
if [ -n "$running" ] && [ "$FORCE" = 0 ]; then
  fail "moosevision is labelling photos right now, and a restart would stop it. Wait for it (or Stop it in the app), or run ./start.sh --force"
fi

# Build attestations differ on every build, so an unchanged image would get a new id and compose
# would restart the app for nothing: without them, an unchanged app is left running.
export BUILDX_NO_DEFAULT_ATTESTATIONS=1
echo "Starting moosevision (the first time builds the images: a few minutes)…"
docker compose up -d --build
echo -n "waiting for it to answer"
code=000
for _ in $(seq 120); do
  code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/api/workspaces" 2>/dev/null || true)
  [ "$code" = 200 ] && break
  echo -n .; sleep 1
done
echo
if [ "$code" != 200 ]; then
  docker compose logs --tail 20 backend
  fail "it didn't answer on port $port; the log above says why (docker compose logs backend for more)"
fi

engine="$(docker compose exec -T backend moosevision doctor --benchmark=false 2>/dev/null | sed -n 's/^will run on *//p')"
cat <<EOF

moosevision is running: http://localhost:$port
  models run on   ${engine:-(unknown: docker compose exec backend moosevision doctor)}
  stop            docker compose down
  log             docker compose logs -f backend
  speed check     docker compose exec backend moosevision doctor
EOF

if [ "$LOGS" = 1 ]; then
  echo
  exec docker compose logs -f backend
fi
