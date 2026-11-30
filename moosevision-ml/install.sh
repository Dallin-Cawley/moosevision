#!/usr/bin/env bash
# Install moosevision on Linux (or WSL/macOS). Same steps and result as install.ps1 on Windows.
#   ./install.sh                 # picks the engine for this machine: CUDA if an NVIDIA GPU works, else CPU
#   ./install.sh --runtime cpu   # or force one: cpu | cuda
#   ./install.sh --export        # also install PyTorch tools to re-create the .onnx models
set -euo pipefail
cd "$(dirname "$0")"
RUNTIME=auto; EXPORT=0
while [ $# -gt 0 ]; do
  case "$1" in
    --runtime) RUNTIME="$2"; shift 2 ;;
    --export) EXPORT=1; shift ;;
    -h|--help) sed -n '2,6p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

PY="${PYTHON:-}"
if [ -z "$PY" ]; then
  for c in python3.14 python3.13 python3.12 python3.11 python3; do
    if command -v "$c" >/dev/null && "$c" -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null; then PY="$c"; break; fi
  done
fi
[ -n "$PY" ] || { echo "Python 3.11+ not found. Install it (e.g. sudo apt install python3 python3-venv)." >&2; exit 1; }

if [ ! -x .venv/bin/python ]; then
  "$PY" -m venv .venv || { echo "Creating the venv failed: install the venv module (e.g. sudo apt install python3-venv)." >&2; exit 1; }
fi
VPY=.venv/bin/python

if [ "$RUNTIME" = auto ]; then
  if command -v nvidia-smi >/dev/null && nvidia-smi -L >/dev/null 2>&1; then
    RUNTIME=cuda
  else
    RUNTIME=cpu
    if command -v rocminfo >/dev/null || lspci 2>/dev/null | grep -qiE "vga.*(amd|ati)|display.*(amd|ati)"; then
      echo "note: AMD GPU found. Installing the CPU engine; for AMD GPU support on Linux see README (ROCm/MIGraphX)."
    fi
  fi
fi
case "$RUNTIME" in cpu|cuda) ;; *) echo "--runtime must be cpu or cuda on Linux (directml is Windows-only)" >&2; exit 2 ;; esac
echo "engine: $RUNTIME"

# only one onnxruntime flavour may be installed at a time
for other in onnxruntime onnxruntime-gpu onnxruntime-directml; do
  want=$([ "$RUNTIME" = cpu ] && echo onnxruntime || echo onnxruntime-gpu)
  [ "$other" = "$want" ] || "$VPY" -m pip uninstall -y -q "$other" 2>/dev/null || true
done

"$VPY" -m pip install -q --upgrade pip
EXTRAS="$RUNTIME"; [ "$EXPORT" = 1 ] && EXTRAS="$EXTRAS,export"
"$VPY" -m pip install -q -e ".[$EXTRAS]"
if [ "$EXPORT" = 1 ]; then
  "$VPY" -m pip install -q --no-deps ultralytics-yolov5
  "$VPY" -m pip install -q megadetector
fi

echo
./moosevision doctor --no-benchmark
echo
echo "Done. Run:  ./moosevision sort <photos folder> -o <output folder>"
