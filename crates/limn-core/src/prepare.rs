//! The picture the model sees: Baidu's README recipe, pixel for pixel.
//!
//! Baidu's Python (`infer_hf.py`): `ImageOps.exif_transpose`, transparent pixels flattened onto
//! white (`Image.paste` with the alpha as mask), then `ImageOps.pad(image, (2048, 2048),
//! method=BICUBIC, color=(127, 127, 127))`. This module ports Pillow's integer arithmetic
//! (`Resample.c`: bicubic a = -0.5, coefficients in 22-bit fixed point, a horizontal then a
//! vertical pass, each rounded to 8 bits; `Paste.c`: `DIV255` blending) and Python's
//! round-half-to-even, so a PNG input gives the same bytes as Baidu's script (checked against
//! the Python worker's `generate.prepare` in the tests and bench/). JPEG decoders differ by a
//! few levels between libjpeg-turbo and Rust's decoder: the only place the input can differ.

use std::path::Path;

use anyhow::{Context, Result};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, RgbaImage};

/// Baidu's input size (`base_size = image_size = 2048`, one global view, no tiles).
pub const SIZE: u32 = 2048;
/// The padding colour (`ImageOps.pad(..., color=(127, 127, 127))`).
pub const PAD: [u8; 3] = [127, 127, 127];

/// What the model saw, and where the image sits in it (for cropping the SVG's viewBox later).
pub struct Prepared {
    pub image: RgbImage,
    /// The source image's size after EXIF rotation.
    pub source_size: (u32, u32),
    /// The resized image inside the 2048 square: x, y, width, height.
    pub placed: (u32, u32, u32, u32),
    pub had_alpha: bool,
}

/// Decode, rotate per EXIF, flatten alpha onto white, pad to 2048 x 2048 (Baidu's recipe).
pub fn prepare(path: &Path) -> Result<Prepared> {
    let reader = ImageReader::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .with_guessed_format()?;
    let mut decoder = reader.into_decoder().with_context(|| format!("{} is not an image this app can read", path.display()))?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let source_size = (img.width(), img.height());
    let had_alpha = img.color().has_alpha();
    let rgb = if had_alpha { flatten_onto_white(&img.to_rgba8()) } else { img.to_rgb8() };
    let (image, placed) = pad(&rgb, SIZE, SIZE);
    Ok(Prepared { image, source_size, placed, had_alpha })
}

/// `Image.new("RGB", size, white).paste(rgba, mask=alpha)`: Pillow's `BLEND` with `DIV255`.
pub fn flatten_onto_white(rgba: &RgbaImage) -> RgbImage {
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = p[3] as u32;
        for c in 0..3 {
            let v = 255 * (255 - a) + p[c] as u32 * a;
            let t = v + 128;
            o[c] = (((t >> 8) + t) >> 8) as u8;
        }
    }
    out
}

/// Python's `round()` on a float: half to even.
fn py_round(x: f64) -> i64 {
    let r = if (x - x.trunc()).abs() == 0.5 { 2.0 * (x / 2.0).round() } else { x.round() };
    r as i64
}

/// `ImageOps.pad(image, (w, h), method=BICUBIC, color=PAD, centering=(0.5, 0.5))`.
pub fn pad(image: &RgbImage, w: u32, h: u32) -> (RgbImage, (u32, u32, u32, u32)) {
    let (iw, ih) = (image.width() as f64, image.height() as f64);
    let im_ratio = iw / ih;
    let dest_ratio = w as f64 / h as f64;
    if im_ratio == dest_ratio {
        return (resize_bicubic(image, w, h), (0, 0, w, h));
    }
    let mut out = RgbImage::from_pixel(w, h, image::Rgb(PAD));
    let (rw, rh, x, y) = if im_ratio > dest_ratio {
        let new_h = py_round(ih / iw * w as f64) as u32;
        (w, new_h, 0, py_round((h - new_h) as f64 * 0.5) as u32)
    } else {
        let new_w = py_round(iw / ih * h as f64) as u32;
        (new_w, h, py_round((w - new_w) as f64 * 0.5) as u32, 0)
    };
    let resized = if (rw, rh) == (image.width(), image.height()) { image.clone() } else { resize_bicubic(image, rw, rh) };
    image::imageops::replace(&mut out, &resized, x as i64, y as i64);
    (out, (x, y, rw, rh))
}

const PRECISION_BITS: u32 = 32 - 8 - 2;

fn bicubic(x: f64) -> f64 {
    const A: f64 = -0.5;
    let x = x.abs();
    if x < 1.0 {
        ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0
    } else if x < 2.0 {
        (((x - 5.0) * x + 8.0) * x - 4.0) * A
    } else {
        0.0
    }
}

/// Pillow's `precompute_coeffs` + `normalize_coeffs_8bpc`: per output pixel, the first input
/// pixel and the fixed-point weights.
fn coefficients(in_size: u32, out_size: u32) -> (usize, Vec<(usize, usize)>, Vec<i32>) {
    let scale = in_size as f64 / out_size as f64;
    let filterscale = scale.max(1.0);
    let support = 2.0 * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let mut bounds = Vec::with_capacity(out_size as usize);
    let mut kk = vec![0i32; out_size as usize * ksize];
    let mut weights = vec![0f64; ksize];
    for xx in 0..out_size as usize {
        let center = (xx as f64 + 0.5) * scale;
        let ss = 1.0 / filterscale;
        let xmin = ((center - support + 0.5) as i64).max(0) as usize;
        let xmax = ((center + support + 0.5) as i64).min(in_size as i64) as usize - xmin;
        let mut ww = 0.0;
        for (x, w) in weights.iter_mut().enumerate().take(xmax) {
            *w = bicubic((x as f64 + xmin as f64 - center + 0.5) * ss);
            ww += *w;
        }
        for x in 0..ksize {
            let w = if x < xmax && ww != 0.0 { weights[x] / ww } else { 0.0 };
            let f = w * (1u32 << PRECISION_BITS) as f64;
            kk[xx * ksize + x] = if w < 0.0 { (-0.5 + f) as i32 } else { (0.5 + f) as i32 };
        }
        bounds.push((xmin, xmax));
    }
    (ksize, bounds, kk)
}

fn clip8(v: i32) -> u8 {
    (v >> PRECISION_BITS).clamp(0, 255) as u8
}

/// `image.resize((w, h), Image.BICUBIC)` for an RGB image: Pillow's two-pass 8-bit resample.
pub fn resize_bicubic(image: &RgbImage, w: u32, h: u32) -> RgbImage {
    let (iw, ih) = (image.width(), image.height());
    let src = image.as_raw();
    // horizontal pass (all rows: the same values as Pillow's row-limited pass)
    let mid: Vec<u8> = if w != iw {
        let (ksize, bounds, kk) = coefficients(iw, w);
        let mut mid = vec![0u8; (w * ih * 3) as usize];
        for y in 0..ih as usize {
            let row = &src[y * iw as usize * 3..(y + 1) * iw as usize * 3];
            for (xx, &(xmin, xmax)) in bounds.iter().enumerate() {
                let k = &kk[xx * ksize..xx * ksize + xmax];
                for c in 0..3 {
                    let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                    for (x, &kx) in k.iter().enumerate() {
                        ss += row[(x + xmin) * 3 + c] as i32 * kx;
                    }
                    mid[(y * w as usize + xx) * 3 + c] = clip8(ss);
                }
            }
        }
        mid
    } else {
        src.to_vec()
    };
    if h == ih {
        return RgbImage::from_raw(w, h, mid).expect("buffer size");
    }
    let (ksize, bounds, kk) = coefficients(ih, h);
    let mut out = vec![0u8; (w * h * 3) as usize];
    let stride = w as usize * 3;
    for (yy, &(ymin, ymax)) in bounds.iter().enumerate() {
        let k = &kk[yy * ksize..yy * ksize + ymax];
        for xc in 0..stride {
            let mut ss: i32 = 1 << (PRECISION_BITS - 1);
            for (y, &ky) in k.iter().enumerate() {
                ss += mid[(y + ymin) * stride + xc] as i32 * ky;
            }
            out[yy * stride + xc] = clip8(ss);
        }
    }
    RgbImage::from_raw(w, h, out).expect("buffer size")
}

/// The prepared picture as a PNG (lossless) for llama-server.
pub fn to_png(image: &RgbImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut bytes,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    image.write_with_encoder(encoder)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_round_is_half_to_even() {
        assert_eq!(py_round(0.5), 0);
        assert_eq!(py_round(1.5), 2);
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(682.6666), 683);
    }

    #[test]
    fn pad_centres_like_imageops_pad() {
        let img = RgbImage::from_pixel(1200, 800, image::Rgb([10, 20, 30]));
        let (out, placed) = pad(&img, SIZE, SIZE);
        // 800 / 1200 * 2048 = 1365.33 -> 1365 rows, (2048 - 1365) / 2 = 341.5 -> 342 (half to even)
        assert_eq!(placed, (0, 342, 2048, 1365));
        assert_eq!(out.get_pixel(5, 5).0, PAD);
        assert_eq!(out.get_pixel(1000, 1000).0, [10, 20, 30]);
    }

    #[test]
    fn flat_colour_survives_resampling() {
        let img = RgbImage::from_pixel(300, 300, image::Rgb([200, 100, 50]));
        assert!(resize_bicubic(&img, 2048, 2048).pixels().all(|p| p.0 == [200, 100, 50]));
    }

    #[test]
    fn alpha_blends_like_pillow() {
        let rgba = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 128]));
        // DIV255(255 * 127 + 0 * 128) = 127
        assert_eq!(flatten_onto_white(&rgba).get_pixel(0, 0).0, [127, 127, 127]);
    }
}
