//! Port of tests/app_pictures_tests.c, the cases that touch picture.rs alone. The image cache's cases run its
//! downloads through `store::async_try_run` and `store::dispatch`, and the conversation's through its screen: they are
//! ported with the store. TODO(port): app::store (the image_cache cases of app_pictures_tests.c).

use crate::picture::{PICTURE_MAX_PIXELS, picture_decode, picture_fit};

/// 4 × 2, RGBA: red, green, blue, white over half-transparent red, transparent, black, grey.
pub(crate) const PNG_4X2: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00,
    0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x7F, 0xA8, 0x7D, 0x63, 0x00, 0x00, 0x00, 0x1D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63,
    0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x0C, 0x19, 0xFE, 0x83, 0x01, 0x88, 0xD5, 0xC0, 0x00, 0x01, 0xFF, 0x1B, 0x1A, 0x1A, 0xFE, 0x03, 0x00,
    0x10, 0x2B, 0x0E, 0xF4, 0x17, 0x51, 0x7C, 0xCF, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[test]
fn pictures_decode_premultiplied_and_scaled_to_fit() {
    let d = picture_decode(PNG_4X2, 0, 0).expect("the PNG decodes");
    let p = &d.picture;
    assert_eq!((p.width, p.height, d.full_w, d.full_h), (4, 2, 4, 2));
    assert_ne!(p.key, 0);
    assert_eq!(p.pixels.len(), 4 * 2 * 4);
    // BGRA, premultiplied.
    assert_eq!(&p.pixels[0..4], &[0, 0, 255, 255]);
    assert_eq!(&p.pixels[4 * 4..5 * 4], &[0, 0, 128, 128]);
    assert_eq!(&p.pixels[5 * 4..6 * 4], &[0, 0, 0, 0]);
    assert_eq!(&p.pixels[7 * 4..8 * 4], &[128, 128, 128, 255]);

    let scaled = picture_decode(PNG_4X2, 2, 2).expect("the PNG decodes scaled");
    assert_eq!((scaled.picture.width, scaled.picture.height, scaled.full_w, scaled.full_h), (2, 1, 4, 2));
    assert_eq!(scaled.picture.pixels.len(), 2 * 4);
    assert!(scaled.picture.key != 0 && scaled.picture.key != p.key);

    assert!(picture_decode(b"<!doctype html><html></html>", 0, 0).is_none());
    assert!(picture_decode(&PNG_4X2[..40], 0, 0).is_none());
    assert!(picture_decode(&[], 0, 0).is_none());

    assert_eq!(picture_fit(1920, 1080, 480, 360), (480, 270));
    assert_eq!(picture_fit(100, 1000, 480, 360), (36, 360));
    assert_eq!(picture_fit(100, 50, 480, 360), (100, 50));
    assert_eq!(picture_fit(4000, 1, 400, 0), (400, 1));
}

#[test]
fn picture_fit_never_enlarges_and_keeps_a_pixel() {
    assert_eq!(picture_fit(10, 10, 0, 0), (10, 10));
    assert_eq!(picture_fit(10, 10, 100, 100), (10, 10));
    assert_eq!(picture_fit(1000, 1, 10, 0), (10, 1));
    assert_eq!(picture_fit(1, 1000, 0, 10), (1, 10));
    assert_eq!(picture_fit(3000, 2000, 0, 1000), (1500, 1000));
    assert_eq!(PICTURE_MAX_PIXELS, 32_000_000);
}

#[test]
fn pictures_decode_on_any_thread() {
    let keys: Vec<u64> = (0..4)
        .map(|_| std::thread::spawn(|| picture_decode(PNG_4X2, 0, 0).map(|d| d.picture.key)))
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap().expect("decodes on a worker"))
        .collect();
    for (i, a) in keys.iter().enumerate() {
        assert!(keys[i + 1..].iter().all(|b| b != a), "keys are unique");
    }
}
