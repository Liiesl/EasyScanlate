//! GPU image byte-order helpers.
//!
//! GPUI's `RenderImage` documents its frame data as BGRA
//! (`gpui/src/assets.rs`: "A cached and processed image, in BGRA
//! format"), while the `image` crate decodes pages and rasters as
//! RGBA. Passing the RGBA bytes straight into a frame swaps red and
//! blue at draw time: the aurora backdrop turns from warm maroon into
//! navy and comic pages/thumbnails show inverted tints.
//!
//! Keep the swap at this one boundary so callers keep using RGBA
//! buffers everywhere else.

/// Swap the red and blue channels of an RGBA byte buffer in place.
pub(crate) fn swap_rb_in_place(bytes: &mut [u8]) {
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
}

/// Convert an RGBA byte buffer into the BGRA bytes `RenderImage`
/// expects.
pub(crate) fn rgba_to_bgra(mut bytes: Vec<u8>) -> Vec<u8> {
    swap_rb_in_place(&mut bytes);
    bytes
}

/// Convert BGRA bytes read back from a `RenderImage` into RGBA.
pub(crate) fn bgra_to_rgba(bytes: &[u8]) -> Vec<u8> {
    let mut rgba = bytes.to_vec();
    swap_rb_in_place(&mut rgba);
    rgba
}

/// Build the image frame buffer for `RenderImage::new` from an RGBA
/// page buffer, swapping the channels into BGRA.
pub(crate) fn image_from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<image::RgbaImage> {
    image::RgbaImage::from_raw(width, height, rgba_to_bgra(rgba))
}

#[cfg(test)]
mod tests {
    use super::{bgra_to_rgba, image_from_rgba, rgba_to_bgra, swap_rb_in_place};

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_only() {
        let rgba = vec![200, 30, 90, 255, 1, 2, 3, 4];
        assert_eq!(
            rgba_to_bgra(rgba.clone()),
            vec![90, 30, 200, 255, 3, 2, 1, 4]
        );
        assert_eq!(bgra_to_rgba(&rgba_to_bgra(rgba.clone())), rgba);
    }

    #[test]
    fn image_from_rgba_keeps_dimensions_and_swaps_channels() {
        let pixels = vec![200, 30, 90, 255, 10, 20, 30, 255];
        let image = image_from_rgba(2, 1, pixels).expect("dimensions match");
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.get_pixel(0, 0).0, [90, 30, 200, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [30, 20, 10, 255]);
    }

    #[test]
    fn swap_rb_in_place_ignores_a_trailing_partial_pixel() {
        let mut bytes = vec![1, 2, 3, 255, 9];
        swap_rb_in_place(&mut bytes);
        assert_eq!(bytes, vec![3, 2, 1, 255, 9]);
    }
}
