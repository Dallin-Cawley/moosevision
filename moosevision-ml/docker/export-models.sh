#!/bin/sh
# Entry point of the models image: make the ONNX models moosevision runs, into /models.
# Which models and species: configs/default.yaml (detector.megadetector_version, species.model,
# species.taxonomy, sort.distractors).
#   (no arguments)   export everything (downloads the original weights once, into /cache)
#   --text-only      only new species text embeddings, after adding species; keeps the .onnx files
set -eu
OUT=/models
[ -w "$OUT" ] || { echo "error: $OUT isn't writable by this user ($(id -u):$(id -g)): mount a folder of yours there" >&2; exit 1; }

if [ "${1:-}" = "--text-only" ]; then
  moosevision onnx-export --text-only --out "$OUT"
  exit 0
fi

# Export to a staging folder, then move into place with manifest.json last: a backend reading
# /models never sees a manifest whose model files aren't all there yet.
STAGE="$OUT/.export-staging"
rm -rf "$STAGE"
mkdir -p "$STAGE"
moosevision onnx-export --out "$STAGE" "$@"
for f in "$STAGE"/*; do
  name=$(basename "$f")
  [ "$name" = manifest.json ] || mv -f "$f" "$OUT/$name"
done
mv -f "$STAGE/manifest.json" "$OUT/manifest.json"
rmdir "$STAGE"
echo
echo "models in $OUT (mounted from the host):"
ls -l "$OUT"
