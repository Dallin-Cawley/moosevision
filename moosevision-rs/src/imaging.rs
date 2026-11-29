//! Image loading and the exact pre-processing the models were exported with.
//!
//! - MegaDetector: OpenCV-style bilinear resize (fast_image_resize `Interpolation`) and
//!   grey (114) letterbox padding to multiples of 64 ("classic" mode).
//! - BioCLIP: Pillow-style bicubic resizes (fast_image_resize `Convolution(CatmullRom)`).
//!
//! Python's `round()` rounds halves to even; `round_ties_even` is used wherever it was.

use anyhow::{Context, Result};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};

pub type BoxN = [f64; 4]; // normalized x0, y0, x1, y1 on the bar-stripped image

pub fn pyround(x: f64) -> f64 {
    x.round_ties_even()
}

/// Decode (honouring EXIF orientation) and cut off the camera's info bar.
pub fn decode(bytes: &[u8], info_bar_fraction: f64) -> Result<RgbImage> {
    let mut decoder = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let rgb = img.into_rgb8();
    let (w, h) = rgb.dimensions();
    let bar = pyround(h as f64 * info_bar_fraction) as u32;
    Ok(if bar > 0 && bar < h { image::imageops::crop_imm(&rgb, 0, 0, w, h - bar).to_image() } else { rgb })
}

fn resize(src: &RgbImage, w: u32, h: u32, alg: ResizeAlg) -> Result<RgbImage> {
    if src.dimensions() == (w, h) {
        return Ok(src.clone());
    }
    let src_img = Image::from_vec_u8(src.width(), src.height(), src.as_raw().clone(), PixelType::U8x3)?;
    let mut dst = Image::new(w, h, PixelType::U8x3);
    Resizer::new().resize(&src_img, &mut dst, &ResizeOptions::new().resize_alg(alg))?;
    RgbImage::from_raw(w, h, dst.into_vec()).context("resize buffer")
}

/// OpenCV INTER_LINEAR equivalent (no antialiasing), as MegaDetector's yolov5 letterbox uses.
pub fn resize_bilinear(src: &RgbImage, w: u32, h: u32) -> Result<RgbImage> {
    resize(src, w, h, ResizeAlg::Interpolation(FilterType::Bilinear))
}

/// Pillow BICUBIC equivalent (with antialiasing), as open_clip and Image.thumbnail use.
pub fn resize_bicubic(src: &RgbImage, w: u32, h: u32) -> Result<RgbImage> {
    resize(src, w, h, ResizeAlg::Convolution(FilterType::CatmullRom))
}

pub struct Letterboxed {
    pub chw: Vec<f32>, // 1×3×H×W, RGB in [0,1]
    pub height: usize,
    pub width: usize,
}

/// yolov5 letterbox, auto=True, scaleup=True: long side to `size`, pad to a multiple of `stride`.
pub fn letterbox(img: &RgbImage, size: u32, stride: u32) -> Result<Letterboxed> {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let r = (size as f64 / h).min(size as f64 / w);
    let (new_w, new_h) = (pyround(w * r) as u32, pyround(h * r) as u32);
    let dw = ((size - new_w) % stride) as f64 / 2.0;
    let dh = ((size - new_h) % stride) as f64 / 2.0;
    let resized = resize_bilinear(img, new_w, new_h)?;
    let (top, bottom) = (pyround(dh - 0.1) as u32, pyround(dh + 0.1) as u32);
    let (left, right) = (pyround(dw - 0.1) as u32, pyround(dw + 0.1) as u32);
    let (out_w, out_h) = ((new_w + left + right) as usize, (new_h + top + bottom) as usize);
    let plane = out_w * out_h;
    let mut chw = vec![114.0f32 / 255.0; 3 * plane];
    for (x, y, px) in resized.enumerate_pixels() {
        let idx = (y as usize + top as usize) * out_w + x as usize + left as usize;
        for c in 0..3 {
            chw[c * plane + idx] = px[c] as f32 / 255.0;
        }
    }
    Ok(Letterboxed { chw, height: out_h, width: out_w })
}

/// Expand a normalized box by `pad` per side, make it square, keep it inside the image
/// (shifted rather than shrunk). Returns pixel (left, top, side).
pub fn padded_square_box(b: &BoxN, width: u32, height: u32, pad: f64) -> (u32, u32, u32) {
    let (wf, hf) = (width as f64, height as f64);
    let (x0, y0, x1, y1) = (b[0] * wf, b[1] * hf, b[2] * wf, b[3] * hf);
    let side = ((x1 - x0).max(y1 - y0) * (1.0 + 2.0 * pad)).min(wf).min(hf);
    let side = pyround(side).max(1.0);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let left = pyround((cx - side / 2.0).max(0.0).min(wf - side));
    let top = pyround((cy - side / 2.0).max(0.0).min(hf - side));
    (left as u32, top as u32, side as u32)
}

/// Square crop around a box, shrunk to `max_side` if larger (like PIL's thumbnail).
pub fn crop(img: &RgbImage, b: &BoxN, pad: f64, max_side: u32) -> Result<RgbImage> {
    let (left, top, side) = padded_square_box(b, img.width(), img.height(), pad);
    let out = image::imageops::crop_imm(img, left, top, side, side).to_image();
    if side > max_side { resize_bicubic(&out, max_side, max_side) } else { Ok(out) }
}

/// open_clip preprocessing: shortest side to `size` (bicubic), center crop, normalize → 3×size×size.
pub fn clip_preprocess(img: &RgbImage, size: u32, mean: &[f32; 3], std: &[f32; 3]) -> Result<Vec<f32>> {
    let (w, h) = img.dimensions();
    let (new_w, new_h) = if w <= h { (size, (size as u64 * h as u64 / w as u64) as u32) } else { ((size as u64 * w as u64 / h as u64) as u32, size) };
    let resized = resize_bicubic(img, new_w, new_h)?;
    let left = pyround((new_w - size) as f64 / 2.0) as u32;
    let top = pyround((new_h - size) as f64 / 2.0) as u32;
    let s = size as usize;
    let mut out = vec![0f32; 3 * s * s];
    for y in 0..s {
        for x in 0..s {
            let px = resized.get_pixel(left + x as u32, top + y as u32);
            for c in 0..3 {
                out[c * s * s + y * s + x] = (px[c] as f32 / 255.0 - mean[c]) / std[c];
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_shape_matches_megadetector() {
        let img = RgbImage::new(1600, 846);
        let lb = letterbox(&img, 1280, 64).unwrap();
        assert_eq!((lb.height, lb.width), (704, 1280));
        assert_eq!(lb.chw.len(), 3 * 704 * 1280);
        assert!((lb.chw[0] - 114.0 / 255.0).abs() < 1e-6); // padding row
    }

    #[test]
    fn square_box_stays_inside() {
        let (left, top, side) = padded_square_box(&[0.9, 0.4, 1.0, 0.6], 2688, 1420, 0.15);
        assert!(left + side <= 2688 && top + side <= 1420);
        assert_eq!(left + side, 2688);
        let (_, top, side) = padded_square_box(&[0.0, 0.0, 1.0, 1.0], 2688, 1420, 0.15);
        assert_eq!((top, side), (0, 1420));
    }

    #[test]
    fn python_rounding() {
        assert_eq!(pyround(2.5), 2.0);
        assert_eq!(pyround(3.5), 4.0);
        assert_eq!(pyround(13.4), 13.0);
    }
}
