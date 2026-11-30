"""Turn MegaDetector boxes + zero-shot species scores into moose-identifier's labels.

Per photo we store the *raw* model output (boxes, their confidences, species
scores), so thresholds can be retuned without re-running any model, and derive
labels from it with the rules below. Mapping to SORTING_RULES.md tiers:

| Tier | Here |
|---|---|
| 1 animal? | any ``animal`` or ``person`` box ≥ ``animal_threshold`` (animal boxes smaller than
  ``min_box_side`` count here but name nothing: too little of the animal to identify) |
| 2 moose?  | an animal box whose top species is moose (any probability, like Jev's top option) |
| 3 others  | ``person`` box ≥ ``human_threshold`` → human; animal box whose top species is deer/elk/cougar/turkey with p ≥ ``other_min_confidence`` |
| canids    | top species dog/coyote/fox/wolf: ``dog`` only when p(dog) > ``dog_min_confidence``, else ``wild_canid``, when the canids together reach ``other_min_confidence`` |

A weaker ``person`` box (above ``animal_threshold``) still means an animal is there, and an
unsettled human that smoothing can confirm from a neighbouring frame.

Species are scored over the five non-human animals plus ``distractors`` (coyote,
bird, …). A box whose top species is a distractor, or a non-moose animal below
``other_min_confidence``, identifies nothing: the photo becomes ``unidentified``.

Species in ``ignore_species`` (ones that can't occur at the cameras) can't be a box's top
species. Thresholds still use the raw probabilities, so ignoring a species never makes another
animal look more certain. Applied at labelling time, so it reuses stored results.
A box confidently won by a distractor sets ``distractor`` (event consensus leaves it alone).

Unsettled (for smoothing): moose when an animal is sure, moose isn't top, and
p(moose) ≥ ``smooth_min_moose``; others when their top-species box (or person box)
falls between ``unsettled_min`` and the confirm threshold.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from ..config import Config, SortCfg
from .rules import COUGAR, DEER, DOG, ELK, HUMAN, MOOSE, TURKEY, WILD_CANID, PhotoLabels, ordered

SPECIES_ANIMALS = (MOOSE, DEER, ELK, COUGAR, DOG)   # first candidates; order is part of the fingerprint
NAMED_SPECIES = (DEER, ELK, COUGAR, TURKEY)          # top species → the label of the same name
WILD_CANIDS = ("coyote", "fox", "red fox", "gray wolf")  # all labelled wild_canid


def _is_canid(species: str) -> bool:
    return species == DOG or species in WILD_CANIDS


def species_candidates(cfg: SortCfg) -> list[str]:
    seen = dict.fromkeys([*SPECIES_ANIMALS, *(d.strip().lower() for d in cfg.distractors)])
    return [c for c in seen if c]


def fingerprint(cfg: Config) -> str:
    """Identifies everything that changes raw model output; thresholds deliberately excluded."""
    key = {
        "detector": [cfg.detector.backend, model_name(cfg), cfg.detector.conf_threshold],
        "species": [cfg.species.model, cfg.species.prompt_templates, species_candidates(cfg.sort),
                    {c: cfg.species.taxonomy.get(c) for c in species_candidates(cfg.sort)}],
        "image": cfg.image.info_bar_fraction, "pad": cfg.crops.pad_fraction,
    }
    return hashlib.sha256(json.dumps(key, sort_keys=True).encode()).hexdigest()[:12]


def model_name(cfg: Config) -> str:
    det = {"megadetector": cfg.detector.megadetector_version, "owlv2": cfg.detector.owlv2_model,
           "pytorchwildlife": cfg.detector.pytorchwildlife_version,
           "onnx": f"onnx:{cfg.detector.megadetector_version}"}.get(cfg.detector.backend, cfg.detector.backend)
    species = f"onnx:{cfg.species.model}" if cfg.species.backend == "onnx" else cfg.species.model
    return f"{det}+{species}"


def _without(species: dict[str, float], ignore) -> dict[str, float]:
    """Drop ignored species (Rust: ``without``). The rest keep their raw probabilities."""
    ignored = {i.strip().lower() for i in ignore if i.strip()}
    return {n: p for n, p in species.items() if n.lower() not in ignored}


def labels_from_raw(path: Path, raw: dict, cfg: SortCfg, cached: bool = False) -> PhotoLabels:
    animal_sure = False
    distractor = False
    confirmed: set[str] = set()
    unsettled: set[str] = set()
    probs: dict = {"animal": 0.0, "human": 0.0, "species": {}}

    for det in raw.get("detections", []):
        conf = det["confidence"]
        if det["label"] == "person":
            probs["human"] = max(probs["human"], conf)
            if conf >= cfg.animal_threshold:
                animal_sure = True
            if conf >= cfg.human_threshold:
                confirmed.add(HUMAN)
            elif conf >= cfg.unsettled_min:
                unsettled.add(HUMAN)
            continue
        if det["label"] != "animal":
            continue  # vehicles never count
        probs["animal"] = max(probs["animal"], conf)
        species = det.get("species") or {}
        for name, p in species.items():
            probs["species"][name] = max(probs["species"].get(name, 0.0), p)
        if conf < cfg.animal_threshold:
            continue
        animal_sure = True
        x0, y0, x1, y1 = det["box"]
        species = _without(species, cfg.ignore_species)
        if not species or min(x1 - x0, y1 - y0) < cfg.min_box_side:
            continue  # too small to name: counts as an animal, identifies nothing
        top = max(species, key=species.get)
        if top == MOOSE:
            confirmed.add(MOOSE)
        elif species.get(MOOSE, 0.0) >= cfg.smooth_min_moose:
            unsettled.add(MOOSE)
        # Which label the top species names, and the probability its thresholds apply to.
        if _is_canid(top):
            # Prefer wild_canid: only a near-certain dog is called a dog (pets are domestic dogs).
            p_dog = species.get(DOG, 0.0)
            named = (DOG, p_dog) if p_dog > cfg.dog_min_confidence else \
                (WILD_CANID, sum(p for n, p in species.items() if _is_canid(n)))
        else:
            named = (top, species[top]) if top in NAMED_SPECIES else None
        if named is not None:
            label, p = named
            if p >= cfg.other_min_confidence:
                confirmed.add(label)
            elif p >= cfg.unsettled_min:
                unsettled.add(label)
        elif top != MOOSE and species[top] >= cfg.other_min_confidence:
            distractor = True  # e.g. a raccoon: event consensus must not call it a moose

    return PhotoLabels(
        path=path,
        animal_sure=animal_sure,
        distractor=distractor,
        confirmed=ordered(confirmed),
        unsettled=ordered(unsettled - confirmed),
        probabilities=probs,
        cached=cached,
    )


class RawLabeler:
    """Runs the models on one photo. Loaded lazily: a fully cached run needs no models."""

    def __init__(self, cfg: Config):
        from ..detect import build_detector
        from ..species import build_species

        self.cfg = cfg
        self.detector = build_detector(cfg.detector, cfg.onnx_dir, cfg.onnx)
        self.species = build_species(cfg)
        self.candidates = species_candidates(cfg.sort)

    def __call__(self, path: Path) -> dict:
        from ..imaging import crop, load_image

        img = load_image(str(path), self.cfg.image.info_bar_fraction)
        dets = self.detector.detect(img, self.candidates)
        for d in dets:  # OWLv2 labels boxes by prompt; species is decided below either way
            if d.label not in ("animal", "person", "vehicle"):
                d.label = "animal"
        animal_dets = [d for d in dets if d.label == "animal"]
        scores = []
        if animal_dets:
            crops = [crop(img, d.box, self.cfg.crops.pad_fraction, self.cfg.crops.max_side) for d in animal_dets]
            scores = [p.scores for p in self.species.classify(crops, self.candidates)]
        it = iter(scores)
        return {"detections": [
            {"label": d.label, "confidence": round(d.confidence, 4), "box": [round(v, 4) for v in d.box],
             **({"species": {k: round(v, 4) for k, v in next(it).items()}} if d.label == "animal" else {})}
            for d in dets
        ]}
