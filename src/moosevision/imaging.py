"""Image loading and crop geometry.

Convention: every bounding box in this project is normalized ``(x0, y0, x1, y1)``
relative to the image *after* the info bar has been stripped.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from PIL import Image

Box = tuple[float, float, float, float]


def load_image(path: str, info_bar_fraction: float) -> "Image.Image":
    from PIL import Image, ImageOps

    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im).convert("RGB")
    return strip_info_bar(im, info_bar_fraction)


def strip_info_bar(im: "Image.Image", info_bar_fraction: float) -> "Image.Image":
    bar = round(im.height * info_bar_fraction)
    return im.crop((0, 0, im.width, im.height - bar)) if bar > 0 else im


def padded_square_box(box: Box, width: int, height: int, pad_fraction: float) -> tuple[int, int, int, int]:
    """Expand a normalized box by ``pad_fraction`` per side, make it square, clamp to image.

    Squaring keeps aspect ratio when the crop is later resized for a ViT; when
    the square hits an image edge it is shifted rather than shrunk where possible.
    """
    x0, y0, x1, y1 = box[0] * width, box[1] * height, box[2] * width, box[3] * height
    bw, bh = x1 - x0, y1 - y0
    side = max(bw, bh) * (1 + 2 * pad_fraction)
    side = max(1, round(min(side, width, height)))
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    left = round(min(max(cx - side / 2, 0), width - side))
    top = round(min(max(cy - side / 2, 0), height - side))
    return left, top, left + side, top + side


def crop(im: "Image.Image", box: Box, pad_fraction: float, max_side: int | None = None) -> "Image.Image":
    out = im.crop(padded_square_box(box, im.width, im.height, pad_fraction))
    if max_side and max(out.size) > max_side:
        out.thumbnail((max_side, max_side))
    return out
