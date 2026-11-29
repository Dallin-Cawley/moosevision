# moose-review

Check and correct [moosevision](../moosevision-rs)'s labels in a browser. Browse every photo as a
thumbnail, filter them down to the ones worth a look, and label any photo by hand. Then re-sort
moosevision's event folders from your labels, or export them with the labels embedded in each photo.

- **One set of labels.** Labels live in moosevision's label store (`labels.jsonl` in its output
  folder), keyed by each photo's content (SHA-256), so they follow a photo even if it's renamed or moved.
  moosevision's labels are the starting point. A label you give replaces them completely, and no
  moosevision rule (smoothing, carry-over, event consensus) changes it. That stays true when you
  re-sort with other settings or newer models, and on the command line too (`moosevision sort`).
- **Labels in the photos.** *Export with labels* makes the event folders real copies, each carrying
  its labels as XMP keywords (`dc:subject`), the way moose-identifier's `--export` does. Lightroom,
  digiKam and `exiftool` read them. Your original photos are never changed.

It's two parts: this Vue + Vite app, and its backend `moosevision serve` (in moosevision-rs).

## Run it with Docker

From the root of the repository (where `docker-compose.yml` is):

```bash
cp .env.example .env              # set PHOTOS_DIR, OUTPUT_DIR, MODELS_DIR, UID/GID and your MOOSEVISION_* settings
docker compose up -d --build      # then open http://localhost:8765
docker compose logs -f backend    # what it loaded
docker compose down               # stop
```

Two containers: `backend` (`moosevision serve`, built from `moosevision-rs/`, not published to the
host) and `frontend` (this app on nginx, on `127.0.0.1:PORT`, passing `/api/` on to the backend).

- `OUTPUT_DIR` is a folder moosevision sorted into, holding its `labels.jsonl`. Put the
  `MOOSEVISION_*` settings you sort with in `.env` (e.g. `MOOSEVISION_PER_SITE=true`,
  `MOOSEVISION_IGNORE_SPECIES`), so the review app files photos the same way.
- Photos are mounted read-only, at the same paths as on the host (the store and the folders' links
  use host paths). The backend never runs the models: `MODELS_DIR` is only read for `manifest.json`,
  to tell which stored results are current.
- Photos added after the backend started appear after `docker compose restart backend`. Photos that
  moosevision hasn't labelled yet can still be labelled by hand.

## Run it without Docker

```bash
# 1. the backend, with the same settings you sort with
moosevision serve "/photos/Moose Cameras" -o /sorted --per-site --models /path/to/models
# 2a. the app, for development (http://localhost:5173, reloads as you edit)
npm install && npm run dev
# 2b. or build it once and let the backend serve it too (http://localhost:8080)
npm run build && moosevision serve ... --web dist
```

`moosevision serve` listens on `127.0.0.1:8080` (`--listen` / `MOOSEVISION_LISTEN`). `npm run dev`
passes `/api` on to it; set `MOOSE_REVIEW_API` to point elsewhere.

## The photos page

Every photo, by site and time, with its labels. A tile's tag says where its labels stand:

| Tag | |
|---|---|
| *(none)* | moosevision's labels, and nothing suggests they're wrong |
| **look** | moosevision's labels, but worth checking (see below) |
| **checked** | you kept moosevision's labels |
| **corrected** | you changed them |
| **no labels** | moosevision has no result for this photo |

An orange outline means the event folders don't reflect the photo's labels yet (see Apply).

**Filters** (kept in the address, so a view survives a reload): site, label, who labelled it
(moosevision only, you, you changing moosevision's labels, nobody), event folder, file name, plus:

- **needs a look**: photos you haven't labelled where moosevision is likeliest to be wrong. It was
  unsure or couldn't name the animal (`unidentified`), it added a label from other photos rather
  than seeing it here (smoothing, carry-over, event consensus), or it has no result.
- **not applied**: photos whose folders change when you apply.

Click a photo to label it. **Ctrl/⌘-click** selects photos (**Shift-click** a range). A bar then
appears to give all of them the same labels, or to drop your labels on them.

## Labelling a photo

The photo, with moosevision's detection boxes (dashed ones are below the animal threshold), and what
moosevision said about it: its labels, whether it was unsure, and labels it took from other photos.
Next and previous follow the photos page's filters and order.

| Key | |
|---|---|
| `1`–`9`, `0` | toggle the first ten labels. `unidentified` and `no_animal` stand alone |
| `Enter` | save these labels and go to the next photo |
| `A` | accept moosevision's labels (they become yours) and go to the next photo |
| `Delete` | drop your labels: moosevision's count again |
| `←` `→` | previous / next photo |
| `B` | hide or show the boxes |
| `Esc` | back to the photos page, at this photo |

Turn on "next skips photos labelled by hand" to work through only what's left.

**Labels of your own:** type a name under the labels and press Add. Names are lowercased, with
spaces turned into `_`. They're kept in `labels.vocab.json` in the output folder. One that no photo
uses can be removed (×). An event with one of them is named after it after the usual animals
(`moose-deer-bobcat`).

## Apply and export

Labels are saved to the label store as you go. The folders only change when you say:

- **Apply to folders** re-sorts the event folders, `events.csv` and `results.jsonl` from the labels,
  exactly as `moosevision sort` would but without running any model. It only acts on photos that
  have labels. In `results.jsonl`, `source` says whose labels a photo has (`manual` or
  `moosevision`), and `model_labels` gives what moosevision decided.
- **Export with labels** applies first if needed, then replaces the links in the event folders with
  copies carrying their labels as XMP keywords. `unsure/` stays links. With *zip*, it also writes
  `<output folder>.zip`. Set `MOOSEVISION_EXPORT=DIR` to export into another folder instead.
  Export again after changing labels: every copy is re-made from its original.

## Tests

```bash
npm test                 # filters and label choices (vitest)
npm run typecheck
cd ../moosevision-rs && cargo test   # the backend, including the API
```
