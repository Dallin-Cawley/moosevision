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
  use host paths). The app can only open workspaces inside the mounted folders.
- The database (workspaces, and each photo file's hash and capture time) is in `DATA_DIR`
  (default `./data`, which belongs to you; make your own folder first if you set another).
- Photos added later appear when the workspace is opened again, or after a run of moosevision.
  Photos that moosevision hasn't labelled yet can still be labelled by hand.

## Workspaces

The app works in one **workspace** at a time: a photos folder and the output folder it's sorted into.
Pick **Pick a workspace** (or the workspace's name) in the header to open another one or make a new
one: browse to the photos folder, and the output folder defaults to `<photos>-sorted` next to it. A
folder of `Site N` folders is sorted one site at a time, as with `--per-site`.

Workspaces are kept in a SQLite database (`~/.local/share/moosevision/moosevision.db`; `--db` /
`MOOSEVISION_DB` to put it elsewhere), with each photo file's SHA-256 and capture time. So a photo is
read in full only the first time a workspace is opened; after that, opening it takes seconds. Labels
are not in the database: they stay in the output folder's `labels.jsonl`, which `moosevision sort`
shares. Forgetting a workspace leaves its photos, output folder and labels as they are.

Started with a photos folder (on the command line or `MOOSEVISION_INPUT`, as in Docker), the backend
makes that a workspace and opens it. Started without one, it opens the workspace used last.

## Run it without Docker

```bash
# 1. the backend (pick the photos in the app), with the same settings you sort with
moosevision serve --models /path/to/models
#    or straight into a workspace for these photos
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
| *(none)* | unverified, and nothing suggests the labels are wrong |
| **look** | unverified, and worth checking (see below) |
| **verified** | a person confirmed or set its labels; they stay whatever re-sorts later |
| **no labels** | no labels yet |

An orange outline means the event folders don't reflect the photo's labels yet (see Apply).

**Filters** (kept in the address, so a view survives a reload): site, label (the labels alone,
verified or not), state (**unverified** or **verified**), event folder, file name, plus:

- **needs a look**: photos you haven't labelled where moosevision is likeliest to be wrong. It was
  unsure or couldn't name the animal (`unidentified`), it added a label from other photos rather
  than seeing it here (smoothing, carry-over, event consensus), or it has no result.
- **not applied**: photos whose folders change when you apply.

Click a photo to label it. Its **circle** (top left, on hover), or **Ctrl/⌘-click**, selects it
(**Shift-click** a range); while photos are selected, a click selects too. A bar then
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

Turn on "next skips verified photos" to work through only what's left.

**Labels of your own:** type a name under the labels and press Add. Names are lowercased, with
spaces turned into `_`. They're kept in `labels.vocab.json` in the output folder. One that no photo
uses can be removed (×). An event with one of them is named after it after the usual animals
(`moose-deer-bobcat`).

## Running moosevision

**Run moosevision** (in the header, with the number of photos that have no result yet) does what
`moosevision sort` does, as a background job of the backend: the models label every photo without a
result from the current models (a verified photo is skipped: its labels stay), then every
photo is filed into event folders. A bar shows how far it's got and how long is left; **Stop** ends it
early, keeping every photo labelled so far (the folders are left as they were). Labels can't be changed
while it runs. When it's done, the workspace is read again, so new photos and results show up.

It needs the models (`MODELS_DIR` / `--models`). On a CPU it can take many hours for a big collection: the bar shows the actual pace.

The API: `POST /api/sort` starts it, `POST /api/sort/stop` stops it, and `job` in
`GET /api/workspaces` says how far it's got (or how it ended).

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
