"""Writing capture times (Rust: ``camtz.rs``). By default (``none``) they're written exactly as
the camera shows them: local wall-clock time, with no zone. A fixed zone (``MDT``, ``-06:00``)
adds that offset to every time; use it only for cameras kept on one offset all year.
Grouping and folder names always use the camera's own clock.
"""

from __future__ import annotations

import re
import time
from datetime import datetime, timedelta, timezone

ABBREVIATIONS = {"UTC": 0, "GMT": 0, "Z": 0, "EDT": -4, "EST": -5, "CDT": -5, "CST": -6,
                 "MDT": -6, "MST": -7, "PDT": -7, "PST": -8, "AKDT": -8, "AKST": -9}
_OFFSET = re.compile(r"^(?:UTC|GMT)?([+-])(\d{1,2})(?::(\d{2})|(\d{2}))?$")


def parse(s: str | None) -> timezone | None:
    """``MDT``, ``MST``, ``UTC``, …, an offset like ``-06:00`` / ``+0530`` / ``UTC-7``, or ``none`` (no zone)."""
    t = (s or "").strip().upper()
    if t in ("", "NONE"):
        return None
    if t in ABBREVIATIONS:
        return timezone(timedelta(hours=ABBREVIATIONS[t]))
    m = _OFFSET.match(t)
    if m:
        sign = 1 if m.group(1) == "+" else -1
        h, mins = int(m.group(2)), int(m.group(3) or m.group(4) or 0)
        if h <= 14 and mins < 60:
            return timezone(sign * timedelta(hours=h, minutes=mins))
    raise ValueError(f"unknown time zone {s!r}: use e.g. MDT, MST, -06:00 or none")


def stamp(t: datetime, tz: timezone | None) -> str:
    """A capture time (camera clock), with the camera's zone."""
    return t.replace(tzinfo=tz).isoformat() if tz else t.isoformat()


def now(tz: timezone | None) -> str:
    """Now, in the camera's zone (without one: this machine's local time)."""
    if tz is None:
        return time.strftime("%Y-%m-%dT%H:%M:%S")
    return datetime.now(tz).replace(microsecond=0).isoformat()
