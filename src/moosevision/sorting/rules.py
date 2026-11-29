"""Event rules, matching moose-identifier's SORTING_RULES.md (sections 1.2, 1.3 and 2).

Only the *labeler* differs (MegaDetector + zero-shot species instead of Jev's
answers); everything that decides events, names and folders is the same:

- Labels are these animals, in this order: human, dog, wild_canid, cougar, deer, elk, turkey, moose
  (moose-identifier has the six without wild_canid and turkey).
  A photo with an animal none of them explains is ``unidentified``; one with no
  animal is ``no_animal``.
- Only photos with an animal take part in events. An event ends when WINDOW
  (10 minutes) passes with no animal: a photo with an animal taken WINDOW or more
  after the previous one starts a new event. Exactly 10:00 is a gap. No maximum length.
- The event's name lists every animal identified anywhere in it, moose first, then
  the order above; ``unidentified`` only when nothing was identified.
- Folder: ``<YYYY-MM-DD>_<HHMMSS>_<name>`` from the first animal photo.
- Smoothing: a photo gains an animal it was *unsettled* about when the photo
  directly before or after it (less than WINDOW away) has it *confirmed*.
  Only neighbours' own confirmations count, so additions never chain.
- Carry-over (not in moose-identifier): an unidentified animal photo taken at most
  ``carry_moose_secs`` after a photo with moose becomes moose too. Only the previous photo's own
  labels count (confirmed or smoothed), so it never chains; the same guards as event consensus apply.
- Event consensus (not in moose-identifier): in an event with at least ``event_moose_min``
  moose photos and no dog/cougar/deer/elk, an unidentified animal photo becomes moose,
  unless its own box was confidently another species or it is unsettled about dog/cougar/deer/elk.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field, replace
from datetime import datetime, timedelta
from pathlib import Path

HUMAN, DOG, WILD_CANID, COUGAR, DEER, ELK, TURKEY, MOOSE = ANIMALS = (
    "human", "dog", "wild_canid", "cougar", "deer", "elk", "turkey", "moose")
NO_ANIMAL = "no_animal"
UNIDENTIFIED = "unidentified"
UNSURE_DIR = "unsure"
WINDOW = timedelta(minutes=10)


def ordered(animals) -> tuple[str, ...]:
    present = set(animals)
    return tuple(a for a in ANIMALS if a in present)


@dataclass(frozen=True)
class PhotoLabels:
    """One photo's labels; same semantics as moose-identifier's ``Labels``."""

    path: Path
    animal_sure: bool                         # tier 1: an animal (or person) is surely there
    distractor: bool = False                  # a box confidently won by a distractor (e.g. raccoon)
    confirmed: tuple[str, ...] = ()           # identified from this photo alone
    unsettled: tuple[str, ...] = ()           # may be there; smoothing can confirm from a neighbour
    smoothed: tuple[str, ...] = ()            # added by smoothing
    carried: tuple[str, ...] = ()             # added by carry-over from the previous photo
    from_event: tuple[str, ...] = ()          # added by event consensus
    probabilities: dict = field(default_factory=dict, compare=False)
    cached: bool = False

    @property
    def animals(self) -> tuple[str, ...]:
        return ordered(set(self.confirmed) | set(self.smoothed) | set(self.carried) | set(self.from_event))

    @property
    def has_animal(self) -> bool:
        return self.animal_sure or bool(self.animals)

    @property
    def keywords(self) -> tuple[str, ...]:
        if self.animals:
            return self.animals
        return (UNIDENTIFIED,) if self.has_animal else (NO_ANIMAL,)


def smooth(labels: dict[Path, PhotoLabels], timeline: Sequence[tuple[Path, datetime]]) -> dict[Path, PhotoLabels]:
    """``timeline``: every photo of the run in time order (including unlabelled ones)."""
    out = dict(labels)
    for i, (path, taken) in enumerate(timeline):
        own = labels.get(path)
        if own is None or not own.unsettled:
            continue
        borrowed: set[str] = set()
        for j in (i - 1, i + 1):
            if 0 <= j < len(timeline):
                other_path, other_taken = timeline[j]
                other = labels.get(other_path)
                if other is not None and abs(other_taken - taken) < WINDOW:
                    borrowed |= set(own.unsettled) & set(other.confirmed)
        if borrowed:
            out[path] = replace(own, smoothed=ordered(borrowed))
    return out


OTHER_ANIMALS = (DOG, WILD_CANID, COUGAR, DEER, ELK, TURKEY)  # seeing one stops carry-over and consensus


def _could_be_moose(lab: PhotoLabels) -> bool:
    """An animal is there but nothing names it, and nothing suggests it's another species."""
    return lab.has_animal and not lab.animals and not lab.distractor and not set(lab.unsettled) & set(OTHER_ANIMALS)


def carry_moose(labels: dict[Path, PhotoLabels], timeline: Sequence[tuple[Path, datetime]],
                max_secs: float) -> dict[Path, PhotoLabels]:
    """Carry-over (see the module docstring). ``timeline``: every photo of the run in time order."""
    out = dict(labels)
    if max_secs <= 0:
        return out
    max_gap = timedelta(milliseconds=round(max_secs * 1000))
    for (prev_path, prev_taken), (path, taken) in zip(timeline, timeline[1:]):
        prev, own = labels.get(prev_path), labels.get(path)
        if (prev is not None and own is not None and taken - prev_taken <= max_gap
                and MOOSE in prev.animals and _could_be_moose(own)):
            out[path] = replace(own, carried=(MOOSE,))
    return out


def fill_from_events(labels: dict[Path, PhotoLabels], events: Sequence["Event"], min_moose: int) -> dict[Path, PhotoLabels]:
    """Event consensus (see the module docstring). Only photos already in a moose event gain moose."""
    out = dict(labels)
    if min_moose <= 0:
        return out
    for e in events:
        animals = [labels[p].animals for p in e.photos if p in labels]
        if sum(MOOSE in a for a in animals) < min_moose or any(x in OTHER_ANIMALS for a in animals for x in a):
            continue
        for p in e.photos:
            lab = labels.get(p)
            if lab is not None and _could_be_moose(lab):
                out[p] = replace(lab, from_event=(MOOSE,))
    return out


def event_name(animals) -> str:
    present = set(animals)
    order = [MOOSE] + [a for a in ANIMALS if a != MOOSE]
    return "-".join(a for a in order if a in present) or (UNIDENTIFIED if UNIDENTIFIED in present else "")


@dataclass(frozen=True)
class Event:
    start: datetime
    end: datetime
    animals: tuple[str, ...]      # in event_name order
    photos: tuple[Path, ...]      # in time order

    @property
    def name(self) -> str:
        return event_name(self.animals)

    @property
    def type(self) -> str:
        if self.animals == (MOOSE,):
            return "moose"
        if MOOSE in self.animals:
            return "mixed"
        return "other"

    @property
    def folder(self) -> str:
        return f"{self.start:%Y-%m-%d_%H%M%S}_{self.name}"


def group_events(photos: Sequence[tuple[Path, datetime, Sequence[str]]], window: timedelta = WINDOW) -> list[Event]:
    """(path, capture time, labels) → events in time order. Empty labels = no animal, left out."""
    with_animals = sorted(((t, p, tuple(a)) for p, t, a in photos if a), key=lambda x: x[0])
    groups: list[list[tuple[datetime, Path, tuple[str, ...]]]] = []
    for item in with_animals:
        if not groups or item[0] - groups[-1][-1][0] >= window:
            groups.append([])
        groups[-1].append(item)
    events = []
    for g in groups:
        animals = {a for _, _, labels in g for a in labels}
        events.append(Event(g[0][0], g[-1][0], tuple(event_name(animals).split("-")), tuple(p for _, p, _ in g)))
    return events
