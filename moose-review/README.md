# moose-review

The web app for checking and correcting moosevision's labels: browse every photo, verify or fix its
labels, then update the event folders or export them with the labels embedded. Its backend is
`moosevision serve` ([moosevision-rs](../moosevision-rs)).

## Run it

With Docker, from the repository root: `./install.sh`, then `./start.sh` (see the [main README](../README.md)).

For development:

```bash
moosevision serve --models /path/to/models    # the backend, on 127.0.0.1:8080
npm install && npm run dev                     # the app on http://localhost:5173, reloading as you edit
```

`npm run dev` passes `/api` to the backend (`MOOSE_REVIEW_API` to point elsewhere).

## Workspaces

A workspace is a photos folder and the output folder its event folders and labels go in. Switch or
add one from the workspace name in the header. A folder of `Site N` folders is sorted one site at a
time. The first time a workspace opens, every photo is read once; after that it opens in seconds.

## The photos page

Photos are grouped by site, then by event folder (or **Group by: site only**). Each tile's tag:

| Tag | |
|---|---|
| *(none)* | unverified |
| **look** | unverified, and likely wrong: unsure, an unnamed animal, or a label taken from nearby photos |
| **verified** | a person confirmed or set its labels; they stay whatever re-runs later |
| **no labels** | not labelled yet |

An orange outline means the folders don't match the photo's labels yet (see **Apply to folders**).

**Filters** (kept in the address): site, label, state (unverified / verified), event folder, file
name, **needs a look**, **not applied**. The **24h / 12h** button switches how times are shown.

**Selecting:** click a tile's circle (Shift-click for a range), or **Select** on an event. Then give
all of them the same labels, or unverify them. Otherwise, click a photo to label it.

## Labelling a photo

Shows the photo with its detection boxes and the suggested labels. Next/previous follow the photos
page's filters and order.

| Key | |
|---|---|
| `1`–`9`, `0` | toggle the first ten labels (`unidentified` and `no_animal` stand alone) |
| `Enter` | save these labels (verified) and go to the next photo |
| `A` | verify the suggested labels |
| `Delete` | unverify: back to the suggested labels |
| `←` `→` | previous / next |
| `B` | hide or show the boxes |
| `Esc` | back to the photos page |

New labels can be added under the label buttons (lowercase, spaces become `_`).

## The buttons

- **Run moosevision** labels photos that don't have labels yet, then files all photos into event
  folders. Verified photos keep their labels. Runs in the background; Stop keeps what's done.
- **Apply to folders** updates the event folders to match your label changes. No models run.
- **Export with labels** copies the event folders with each photo's labels saved inside it (XMP
  keywords, read by Lightroom, digiKam, `exiftool`). **zip** also makes one file. Originals are never changed.

## Where things are kept

In the output folder: `labels.jsonl` (all labels, keyed by each photo's content, so they follow a
renamed photo), `labels.vocab.json` (labels you added), the event folders, `events.csv` and
`results.jsonl`. The workspaces are in the backend's database (`DATA_DIR` in Docker).

## Tests

```bash
npm test && npm run typecheck
cd ../moosevision-rs && cargo test    # the backend, including the API
```
