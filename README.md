# moosevision

Sort trail-camera photos by the animals in them, then check and correct the labels in a browser.

| Folder | |
|---|---|
| [`moosevision-rs/`](moosevision-rs) | `moosevision`, a single Rust program: `sort` labels photos with MegaDetector + BioCLIP and places them into event folders; `serve` is the API behind moose-review |
| [`moose-review/`](moose-review) | the review app (Vue + Vite): every photo as a thumbnail, labelling by hand, re-sorting the folders from your labels, and exporting them with the labels as XMP keywords |
| `docker-compose.yml` | runs both (see below) |

The Python research code (training, Label Studio export, the original sorter) is in the separate
`moosevision-ml` repository.

## Docker

```bash
cp .env.example .env               # set PHOTOS_DIR, OUTPUT_DIR, MODELS_DIR, UID/GID and settings
docker compose run --rm sort doctor  # check the setup
docker compose run --rm sort       # sort the photos (runs the models, on the CPU)
docker compose up -d --build       # the review app: http://localhost:8765
docker compose down                # stop it
```

Three services share one `.env`, so sorting and reviewing use the same settings:

- `sort`: `moosevision sort` (and `doctor`). Started only by `docker compose run`.
- `backend`: `moosevision serve`, the review app's API. It never runs the models and isn't
  published to the host.
- `frontend`: the review app on nginx at `127.0.0.1:PORT`, passing `/api/` on to the backend.

The models folder (about 900 MB) isn't in this repository. See
[moosevision-rs/README.md](moosevision-rs/README.md) for building, settings and how photos are
labelled, and [moose-review/README.md](moose-review/README.md) for the review app.
