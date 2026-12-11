//! Ambient backdrop image pipeline: cover-crop to a 64 px square, three small
//! box-blur passes, then a CPU crossfade into the single `Pixels` texture.
//!
//! This is the GPUI `blurred_backdrop` recipe at the same 64 px source size:
//! an area-average downsample and three box passes. Nothing here runs per frame
//! unless the pager's continuous page actually changed.

/// Ambient texture side, in texels. Also the decode target (long side) before
/// the square cover crop.
pub(crate) const AMBIENT_SIZE: u32 = 64;
/// Black wash over the colour field, baked into the blend. GPUI uses
/// `#07070a8c`; the 64 px + box-blur source keeps colour, so 0.64 reads close.
pub(crate) const AMBIENT_SCRIM: f32 = 0.64;
const BLUR_RADIUS: i32 = 6;
const BLUR_PASSES: u32 = 3;

/// One post's prepared `AMBIENT_SIZE` square, straight-alpha sRGB RGBA8.
#[derive(Clone, Debug)]
pub(crate) struct AmbientImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

impl AmbientImage {
    /// Cover-crop `rgba` to a 64x64 square, then box-blur it three times.
    /// Returns `None` for empty or mismatched input.
    pub(crate) fn prepare(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return None;
        }
        let mut out = cover_square(rgba, width, height, AMBIENT_SIZE);
        for _ in 0..BLUR_PASSES {
            box_blur_rgba(&mut out, AMBIENT_SIZE, AMBIENT_SIZE, BLUR_RADIUS);
        }
        Some(Self {
            width: AMBIENT_SIZE,
            height: AMBIENT_SIZE,
            rgba: out,
        })
    }

    /// Fast cover-crop for live video frames: centre-samples each destination
    /// cell instead of area-averaging the full source block (a 1920x1080
    /// frame averages ~285 source pixels per cell). The three box-blur
    /// passes that follow hide the sampling aliasing; this feeds a blurred
    /// glow behind the video, not a thumbnail anyone inspects.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) fn prepare_sampled(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return None;
        }
        let mut out = cover_square_sampled(rgba, width, height, AMBIENT_SIZE);
        for _ in 0..BLUR_PASSES {
            box_blur_rgba(&mut out, AMBIENT_SIZE, AMBIENT_SIZE, BLUR_RADIUS);
        }
        Some(Self {
            width: AMBIENT_SIZE,
            height: AMBIENT_SIZE,
            rgba: out,
        })
    }
}

/// Blend the available sides by `t` (0..=255) and bake the dark scrim into the
/// RGB. `out` is reused; returns false when neither side is available.
///
/// - both: a straight crossfade;
/// - base only: the base at full strength;
/// - next only: fades in from black with `t` (so a resting page with no
///   current source stays on the root fill instead of showing the neighbour).
pub(crate) fn render(
    base: Option<&AmbientImage>,
    next: Option<&AmbientImage>,
    t: u8,
    out: &mut Vec<u8>,
) -> bool {
    let both = base.is_some() && next.is_some();
    let next_only = base.is_none() && next.is_some();
    if !both && base.is_none() && !next_only {
        return false;
    }
    if next_only && t == 0 {
        return false;
    }
    let len = (AMBIENT_SIZE * AMBIENT_SIZE * 4) as usize;
    let valid = |image: &AmbientImage| {
        image.width == AMBIENT_SIZE && image.height == AMBIENT_SIZE && image.rgba.len() == len
    };
    if base.is_some_and(|image| !valid(image)) || next.is_some_and(|image| !valid(image)) {
        return false;
    }
    if out.len() != len {
        out.resize(len, 0);
    }
    let mix = if both {
        let t = u32::from(t);
        (255 - t, t)
    } else if base.is_some() {
        (255, 0)
    } else {
        (255 - u32::from(t), u32::from(t))
    };
    let keep = (255.0 * (1.0 - AMBIENT_SCRIM)).round() as u32;
    let zero: &[u8] = &[0, 0, 0, 0];
    for (i, pixel) in out.chunks_exact_mut(4).enumerate() {
        let at = i * 4;
        let a = base.map_or(zero, |image| &image.rgba[at..at + 4]);
        let b = next.map_or(zero, |image| &image.rgba[at..at + 4]);
        let r = (u32::from(a[0]) * mix.0 + u32::from(b[0]) * mix.1 + 127) / 255;
        let g = (u32::from(a[1]) * mix.0 + u32::from(b[1]) * mix.1 + 127) / 255;
        let bl = (u32::from(a[2]) * mix.0 + u32::from(b[2]) * mix.1 + 127) / 255;
        let alpha_mix = if base.is_none() || next.is_none() {
            a[3].max(b[3])
        } else {
            ((u32::from(a[3]) * mix.0 + u32::from(b[3]) * mix.1 + 127) / 255) as u8
        };
        pixel[0] = ((r * keep + 127) / 255) as u8;
        pixel[1] = ((g * keep + 127) / 255) as u8;
        pixel[2] = ((bl * keep + 127) / 255) as u8;
        pixel[3] = alpha_mix;
    }
    true
}

/// Raw crossfade of two prepared ambients at `t` (0..=255), without the
/// scrim: baking the *currently displayed* blend into a fresh
/// [`AmbientImage`] when a live-blend is retargeted or folded into a pager
/// drag. Applying [`render`] here instead would bake the wash in twice.
/// Returns `None` when either side is not a well-formed 64x64 ambient.
pub(crate) fn blend_raw(base: &AmbientImage, next: &AmbientImage, t: u8) -> Option<AmbientImage> {
    let len = (AMBIENT_SIZE * AMBIENT_SIZE * 4) as usize;
    let valid = |image: &AmbientImage| {
        image.width == AMBIENT_SIZE && image.height == AMBIENT_SIZE && image.rgba.len() == len
    };
    if !valid(base) || !valid(next) {
        return None;
    }
    let t = u32::from(t);
    let (keep_base, keep_next) = (255 - t, t);
    let mut rgba = vec![0u8; len];
    for (pixel, at) in rgba.chunks_exact_mut(4).zip((0..len).step_by(4)) {
        for channel in 0..4 {
            pixel[channel] = ((u32::from(base.rgba[at + channel]) * keep_base
                + u32::from(next.rgba[at + channel]) * keep_next
                + 127)
                / 255) as u8;
        }
    }
    Some(AmbientImage {
        width: AMBIENT_SIZE,
        height: AMBIENT_SIZE,
        rgba,
    })
}

/// Area-average cover crop to a `size` square: the source is scaled so it
/// covers the square and the surplus is cropped from both sides. Matches
/// `SurfaceFit::Fill` semantics at a tiny size, so nothing is stretched.
fn cover_square(src: &[u8], width: u32, height: u32, size: u32) -> Vec<u8> {
    let (sw, sh) = (width as f32, height as f32);
    let scale = (size as f32 / sw).max(size as f32 / sh);
    let crop_w = size as f32 / scale;
    let crop_h = size as f32 / scale;
    let ox = (sw - crop_w) * 0.5;
    let oy = (sh - crop_h) * 0.5;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        let sy0 = (oy + y as f32 * crop_h / size as f32).floor() as i32;
        let sy1 = (oy + (y + 1) as f32 * crop_h / size as f32).ceil() as i32;
        let sy0 = sy0.clamp(0, height as i32 - 1);
        let sy1 = sy1.clamp(sy0 + 1, height as i32);
        for x in 0..size {
            let sx0 = (ox + x as f32 * crop_w / size as f32).floor() as i32;
            let sx1 = (ox + (x + 1) as f32 * crop_w / size as f32).ceil() as i32;
            let sx0 = sx0.clamp(0, width as i32 - 1);
            let sx1 = sx1.clamp(sx0 + 1, width as i32);
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for sy in sy0..sy1 {
                let row = sy as usize * width as usize;
                for sx in sx0..sx1 {
                    let at = (row + sx as usize) * 4;
                    r += u64::from(src[at]);
                    g += u64::from(src[at + 1]);
                    b += u64::from(src[at + 2]);
                    a += u64::from(src[at + 3]);
                    n += 1;
                }
            }
            let n = n.max(1);
            let at = ((y * size + x) * 4) as usize;
            out[at] = (r / n) as u8;
            out[at + 1] = (g / n) as u8;
            out[at + 2] = (b / n) as u8;
            out[at + 3] = (a / n) as u8;
        }
    }
    out
}

/// Centre-sampled variant of [`cover_square`]: one source read per
/// destination texel at the centre of its cover-crop cell.
fn cover_square_sampled(src: &[u8], width: u32, height: u32, size: u32) -> Vec<u8> {
    let (sw, sh) = (width as f32, height as f32);
    let scale = (size as f32 / sw).max(size as f32 / sh);
    let crop_w = size as f32 / scale;
    let crop_h = size as f32 / scale;
    let ox = (sw - crop_w) * 0.5;
    let oy = (sh - crop_h) * 0.5;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        let sy = (oy + (y as f32 + 0.5) * crop_h / size as f32).floor() as i32;
        let sy = sy.clamp(0, height as i32 - 1) as usize;
        for x in 0..size {
            let sx = (ox + (x as f32 + 0.5) * crop_w / size as f32).floor() as i32;
            let sx = sx.clamp(0, width as i32 - 1) as usize;
            let from = (sy * width as usize + sx) * 4;
            let at = ((y * size + x) * 4) as usize;
            out[at..at + 4].copy_from_slice(&src[from..from + 4]);
        }
    }
    out
}

fn reflect(index: i32, length: i32) -> i32 {
    if length <= 1 {
        return 0;
    }
    let period = 2 * (length - 1);
    let mut index = index.rem_euclid(period);
    if index >= length {
        index = period - index;
    }
    index
}

/// Separable box blur (the GPUI `box_blur_rgba` kernel): horizontal then
/// vertical pass, reflected edges, integer area average.
fn box_blur_rgba(bytes: &mut [u8], width: u32, height: u32, radius: i32) {
    if radius <= 0 || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as i32, height as i32);
    let mut scratch = vec![0u8; bytes.len()];
    for y in 0..h {
        for x in 0..w {
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for dx in -radius..=radius {
                let sx = reflect(x + dx, w);
                let at = ((y * w + sx) * 4) as usize;
                r += u32::from(bytes[at]);
                g += u32::from(bytes[at + 1]);
                b += u32::from(bytes[at + 2]);
                a += u32::from(bytes[at + 3]);
                n += 1;
            }
            let at = ((y * w + x) * 4) as usize;
            scratch[at] = (r / n) as u8;
            scratch[at + 1] = (g / n) as u8;
            scratch[at + 2] = (b / n) as u8;
            scratch[at + 3] = (a / n) as u8;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for dy in -radius..=radius {
                let sy = reflect(y + dy, h);
                let at = ((sy * w + x) * 4) as usize;
                r += u32::from(scratch[at]);
                g += u32::from(scratch[at + 1]);
                b += u32::from(scratch[at + 2]);
                a += u32::from(scratch[at + 3]);
                n += 1;
            }
            let at = ((y * w + x) * 4) as usize;
            bytes[at] = (r / n) as u8;
            bytes[at + 1] = (g / n) as u8;
            bytes[at + 2] = (b / n) as u8;
            bytes[at + 3] = (a / n) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(size: u32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.repeat(size as usize * size as usize)
    }

    #[test]
    fn prepare_produces_a_64_square() {
        let source = solid(8, [200, 40, 10, 255]);
        let image = AmbientImage::prepare(8, 8, &source).expect("prepares");
        assert_eq!((image.width, image.height), (AMBIENT_SIZE, AMBIENT_SIZE));
        assert_eq!(image.rgba.len(), (AMBIENT_SIZE * AMBIENT_SIZE * 4) as usize);
        assert_eq!(&image.rgba[..4], &[200, 40, 10, 255]);
    }

    #[test]
    fn blur_keeps_a_solid_colour() {
        let source = solid(64, [90, 120, 60, 255]);
        let mut out = source.clone();
        for _ in 0..BLUR_PASSES {
            box_blur_rgba(&mut out, 64, 64, BLUR_RADIUS);
        }
        assert!(out.chunks_exact(4).all(|pixel| pixel == [90, 120, 60, 255]));
    }

    #[test]
    fn cover_crop_is_not_stretched() {
        // 2x1 red/blue source: cover-crop to the middle 1x1 means the square is
        // half red and half blue, not a red-blue horizontal stretch.
        let source = [
            255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
        ];
        let image = AmbientImage::prepare(4, 1, &source).expect("prepares");
        let left = &image.rgba[(32 * 64 + 16) * 4..(32 * 64 + 16) * 4 + 3];
        let right = &image.rgba[(32 * 64 + 48) * 4..(32 * 64 + 48) * 4 + 3];
        assert!(
            left[0] > left[2],
            "the left half keeps the left colour: {left:?}"
        );
        assert!(
            right[2] > right[0],
            "the right half keeps the right colour: {right:?}"
        );
    }

    #[test]
    fn render_mixes_at_the_midpoint_and_applies_the_wash() {
        let red = AmbientImage::prepare(64, 64, &solid(64, [255, 0, 0, 255])).expect("red");
        let blue = AmbientImage::prepare(64, 64, &solid(64, [0, 0, 255, 255])).expect("blue");
        let mut out = Vec::new();
        assert!(render(Some(&red), Some(&blue), 128, &mut out));
        let keep = (255.0 * (1.0 - AMBIENT_SCRIM)).round() as u32;
        let expected_red = (127 * keep + 127) / 255;
        let expected_blue = (128 * keep + 127) / 255;
        assert!((u32::from(out[0]) as i32 - expected_red as i32).abs() <= 1);
        assert_eq!(out[1], 0);
        assert!((u32::from(out[2]) as i32 - expected_blue as i32).abs() <= 1);
        assert_eq!(out[3], 255);
    }

    #[test]
    fn render_at_the_ends_is_the_current_post() {
        let red = AmbientImage::prepare(64, 64, &solid(64, [255, 0, 0, 255])).expect("red");
        let blue = AmbientImage::prepare(64, 64, &solid(64, [0, 0, 255, 255])).expect("blue");
        let mut out = Vec::new();
        assert!(render(Some(&red), Some(&blue), 0, &mut out));
        assert!(out[0] > 0 && out[2] == 0, "t=0 is the base: {out:?}");
        assert!(render(Some(&red), Some(&blue), 255, &mut out));
        assert!(out[2] > 0 && out[0] == 0, "t=255 is the next: {out:?}");
    }

    #[test]
    fn render_skips_a_next_only_resting_page() {
        let blue = AmbientImage::prepare(64, 64, &solid(64, [0, 0, 255, 255])).expect("blue");
        let mut out = Vec::new();
        assert!(!render(None, Some(&blue), 0, &mut out));
        assert!(render(None, Some(&blue), 128, &mut out));
        assert!(out[2] > 0, "a mid-drag fade appears: {out:?}");
    }

    #[test]
    fn render_without_sources_is_false() {
        let mut out = Vec::new();
        assert!(!render(None, None, 128, &mut out));
    }

    #[test]
    fn blend_raw_hits_the_endpoints_and_the_midpoint_without_the_wash() {
        let red = AmbientImage::prepare(64, 64, &solid(64, [255, 0, 0, 255])).expect("red");
        let blue = AmbientImage::prepare(64, 64, &solid(64, [0, 0, 255, 255])).expect("blue");
        let at_zero = blend_raw(&red, &blue, 0).expect("blends");
        assert_eq!(
            &at_zero.rgba[..4],
            &[255, 0, 0, 255],
            "t=0 is the base, unwashed"
        );
        let at_full = blend_raw(&red, &blue, 255).expect("blends");
        assert_eq!(&at_full.rgba[..4], &[0, 0, 255, 255], "t=255 is the next");
        let mid = blend_raw(&red, &blue, 128).expect("blends");
        assert!(
            (i32::from(mid.rgba[0]) - 127).abs() <= 1 && (i32::from(mid.rgba[2]) - 128).abs() <= 1,
            "the midpoint mixes before any wash: {:?}",
            &mid.rgba[..4]
        );
        let bad = AmbientImage {
            width: 8,
            height: 8,
            rgba: vec![0; 8 * 8 * 4],
        };
        assert!(
            blend_raw(&bad, &blue, 128).is_none(),
            "a malformed side rejects"
        );
    }

    #[test]
    fn sampled_prepare_produces_a_64_square_and_keeps_solid_colour() {
        let source = solid(8, [200, 40, 10, 255]);
        let image = AmbientImage::prepare_sampled(8, 8, &source).expect("prepares");
        assert_eq!((image.width, image.height), (AMBIENT_SIZE, AMBIENT_SIZE));
        assert_eq!(image.rgba.len(), (AMBIENT_SIZE * AMBIENT_SIZE * 4) as usize);
        assert_eq!(&image.rgba[..4], &[200, 40, 10, 255]);
        assert!(
            image
                .rgba
                .chunks_exact(4)
                .all(|pixel| pixel == [200, 40, 10, 255])
        );
    }

    #[test]
    fn sampled_prepare_covers_without_stretching() {
        // Same 2x1 red/blue source as the area-average path: the cover crop
        // is the centre square, so the left field stays red-dominant and the
        // right field blue-dominant (blur bleed aside).
        let source = [
            255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
        ];
        let image = AmbientImage::prepare_sampled(4, 1, &source).expect("prepares");
        let left = &image.rgba[(32 * 64 + 8) * 4..(32 * 64 + 8) * 4 + 3];
        let right = &image.rgba[(32 * 64 + 56) * 4..(32 * 64 + 56) * 4 + 3];
        assert!(
            left[0] > left[2],
            "the left field keeps the left colour: {left:?}"
        );
        assert!(
            right[2] > right[0],
            "the right field keeps the right colour: {right:?}"
        );
    }

    #[test]
    fn sampled_prepare_centre_samples_each_cell() {
        // 128x64: left half red, right half blue. Cover crop to the centre
        // 64x64 keeps x 32..96 of the source, so the sampled square is
        // exactly half red (left) and half blue (right) before blur bleed.
        let mut source = Vec::with_capacity(128 * 64 * 4);
        for y in 0..64 {
            for x in 0..128 {
                let _ = y;
                source.extend_from_slice(if x < 64 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let image = AmbientImage::prepare_sampled(128, 64, &source).expect("prepares");
        let at = |x: usize, y: usize| {
            let at = (y * 64 + x) * 4;
            [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
        };
        assert_eq!(at(2, 32), [255, 0, 0], "far left is pure red");
        assert_eq!(at(61, 32), [0, 0, 255], "far right is pure blue");
        // A region away from the centre crop (the outer thirds) contributes
        // nothing: the first and last columns match the centre halves.
        assert_eq!(at(0, 32)[0], 255);
        assert_eq!(at(63, 32)[2], 255);
    }

    #[test]
    fn sampled_prepare_rejects_bad_input_and_handles_hd_frames() {
        assert!(AmbientImage::prepare_sampled(0, 8, &[]).is_none());
        assert!(AmbientImage::prepare_sampled(8, 0, &[]).is_none());
        assert!(AmbientImage::prepare_sampled(8, 8, &[0u8; 12]).is_none());
        // A capped 1920x1080 worker frame: solid colour survives sampling.
        let frame = [30, 90, 200, 255].repeat(1920 * 1080);
        let image = AmbientImage::prepare_sampled(1920, 1080, &frame).expect("prepares");
        assert!(
            image
                .rgba
                .chunks_exact(4)
                .all(|pixel| pixel == [30, 90, 200, 255])
        );
    }
}
