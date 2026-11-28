// SPDX-License-Identifier: GPL-2.0-or-later
//! The decode/re-encode pipeline, run natively on every fixture (the same code media.wasm runs;
//! `tests/sandbox.rs` runs it in the real sandbox and checks the outputs are identical).

mod common;

use std::panic::{catch_unwind, AssertUnwindSafe};

use bathys_media::codec::{self, color::Applied, Failure, Kind, Layout};
use bathys_media::frame::{Format, Request, MAX_OUTPUT_BYTES};
use common::*;

#[test]
fn every_valid_fixture_is_reencoded_without_metadata() {
    for x in VALID {
        for request in [Request::Auto, Request::Png] {
            let out = codec::process(request, fixture(x.name)).unwrap_or_else(|f| panic!("{}: {f}", x.name));
            let want = if request == Request::Png || x.alpha { Format::Png } else { Format::Webp };
            assert_eq!(out.format, want, "{} {request:?}", x.name);
            assert_eq!((out.width, out.height), x.size, "{}", x.name);
            assert_eq!(check_structure(out.format, &out.bytes), x.size, "{}", x.name);
            assert_eq!(out.halvings, 0);
            let back = redecode(&out.bytes);
            assert_eq!((back.width, back.height), x.size);
            assert_eq!(back.layout.has_alpha(), x.alpha, "{}: alpha", x.name);
            if let Some((rx, ry)) = x.red_at {
                let px = rgb_at(&back, rx, ry);
                assert!(is_red(px), "{} {request:?}: marker at ({rx},{ry}) is {px:?}", x.name);
            }
        }
    }
}

#[test]
fn reports_what_was_done() {
    let r = |name: &str| codec::decode(fixture(name)).unwrap().1;
    assert_eq!(r("png_rgb.png").kind, Kind::Png);
    assert_eq!(r("jpeg_baseline.jpg").kind, Kind::Jpeg);
    assert_eq!(r("gif_static.gif").kind, Kind::Gif);
    assert_eq!(r("webp_lossy.webp").kind, Kind::Webp);
    assert_eq!(r("avif_rgb.avif").kind, Kind::Avif);
    let gps = r("jpeg_exif_gps.jpg");
    assert_eq!((gps.source_size, gps.orientation.exif()), ((64, 48), 6));
    assert_eq!(
        r("avif_exif.avif").orientation.exif(),
        6,
        "Pillow writes EXIF orientation 6 as irot 270 (anti-clockwise)"
    );
    // The sRGB profile in jpeg_exif_gps is recognised as sRGB and costs no pass.
    assert_eq!(gps.color, Applied::Identity("icc"));
    assert_eq!(r("png_p3.png").color, Applied::Converted("icc"));
    assert_eq!(r("jpeg_p3.jpg").color, Applied::Converted("icc"));
    assert_eq!(r("webp_p3.webp").color, Applied::Converted("icc"));
    assert_eq!(r("png_gamma1.png").color, Applied::Converted("gamma"));
    assert!(matches!(r("png_bad_icc.png").color, Applied::Ignored(_)));
    assert_eq!(r("png_gray_icc.png").color, Applied::Converted("icc"));
    // An opaque alpha channel is dropped; a real one is kept.
    assert!(!r("png_rgb.png").source_alpha && r("png_rgba.png").source_alpha);
}

#[test]
fn colour_profiles_are_applied_then_dropped() {
    // Display P3 orange (200, 120, 60) is roughly (215, 115, 45) in sRGB.
    for name in ["png_p3.png", "jpeg_p3.jpg", "webp_p3.webp"] {
        let (p, _) = codec::decode(fixture(name)).unwrap();
        let [r, g, b] = rgb_at(&p, 8, 8);
        assert!(r >= 208 && g <= 118 && b <= 52, "{name}: {r} {g} {b}");
    }
    // A broken profile is ignored: the pixels are shown as sRGB, unchanged.
    let (p, _) = codec::decode(fixture("png_bad_icc.png")).unwrap();
    assert_eq!(rgb_at(&p, 8, 8), [200, 120, 60]);
    // Linear (gamma 1.0) gray 64 is about 137 in sRGB.
    let (p, _) = codec::decode(fixture("png_gamma1.png")).unwrap();
    let v = rgb_at(&p, 1, 1)[0];
    assert!((130..=144).contains(&v), "{v}");
    // A gray profile with gamma 1.0 brightens too, and the result is RGB.
    let (p, _) = codec::decode(fixture("png_gray_icc.png")).unwrap();
    assert_eq!(p.layout, Layout::Rgb);
}

#[test]
fn exif_gps_and_every_metadata_field_are_stripped() {
    for name in ["jpeg_exif_gps.jpg", "png_metadata.png", "webp_exif.webp", "avif_exif.avif"] {
        let input = fixture(name);
        assert!(
            input.windows(SECRET.len()).any(|w| w == SECRET) || name.ends_with(".avif"),
            "{name} carries the marker"
        );
        for request in [Request::Auto, Request::Png] {
            let out = codec::process(request, input.clone()).unwrap();
            check_structure(out.format, &out.bytes);
            // GPS rationals 52/1, 31/1 as written by Pillow (both byte orders).
            for gps in [&[0, 0, 0, 52, 0, 0, 0, 1][..], &[52, 0, 0, 0, 1, 0, 0, 0]] {
                assert!(!out.bytes.windows(8).any(|w| w == gps), "{name}: GPS rational in output");
            }
        }
    }
}

#[test]
fn polyglots_lose_their_payloads() {
    for name in ["polyglot_gifar.gif", "polyglot_jpeg_html.jpg", "polyglot_png_zip.png", "png_metadata.png"] {
        let input = fixture(name);
        assert!(input.windows(SECRET.len()).any(|w| w == SECRET), "{name} carries a payload");
        let out = codec::process(Request::Auto, input).unwrap();
        check_structure(out.format, &out.bytes);
    }
}

#[test]
fn impostors_are_refused_by_sniffing() {
    for name in IMPOSTORS {
        match codec::process(Request::Auto, fixture(name)) {
            Err(Failure::Refused(m)) => assert!(m.contains("not a PNG"), "{name}: {m}"),
            other => panic!("{name}: {other:?}"),
        }
    }
    // A PNG signature in front of a JPEG is a broken PNG, not a JPEG.
    assert!(matches!(codec::process(Request::Auto, fixture("impostor_png_jpeg.png")), Err(Failure::Error(_))));
    for junk in [&b""[..], b"\0", b"GIF89a", b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff", b"RIFF\0\0\0\0WEBP"] {
        assert!(codec::process(Request::Auto, junk.to_vec()).is_err(), "{junk:?}");
    }
}

#[test]
fn decompression_bombs_are_refused_before_decoding() {
    let refused = |name: &str, input: Vec<u8>| match codec::process(Request::Auto, input) {
        Err(Failure::Refused(m)) => eprintln!("{name}: refused: {m}"),
        other => panic!("{name}: {other:?}"),
    };
    let bomb = png_bomb_huge();
    assert!(bomb.len() < 200, "a {} byte file", bomb.len());
    refused("png 100000x100000", bomb);
    refused("png 4097x1", png_file(4097, 1, 8, 0, &[], &zlib_stored(&[0; 4098])));
    refused("png 1x4097", png_file(1, 4097, 8, 0, &[], &zlib_stored(&[0; 2 * 4097])));
    refused("jpeg 60000x60000", jpeg_with_size(60000, 60000));
    refused("jpeg 4097x64", jpeg_with_size(4097, 64));
    refused("gif 65535x65535", gif_with_size(65535, 65535));
    // (image-webp reads a 16384-wide VP8L header as 0 wide: an error, also fine.)
    refused("webp 10000x10000", webp_with_size(10000, 10000));
    refused("webp 4097x10", webp_with_size(4097, 10));
    refused("avif ispe 20000x20000", avif_with_ispe(20000, 20000));
    // Over 10 MiB is refused before sniffing.
    refused("11 MiB", vec![0; 11 << 20]);
}

#[test]
fn bombs_within_the_limits_decode_in_bounded_memory() {
    // 320 KiB that inflates to 64 MiB of RGBA zeros: allowed (4096x4096), fully transparent.
    let bomb = png_bomb_4096();
    assert!(bomb.len() < 512 << 10, "{}", bomb.len());
    let out = codec::process(Request::Auto, bomb).unwrap();
    assert_eq!((out.format, out.width, out.height), (Format::Png, 4096, 4096));
    check_structure(out.format, &out.bytes);
    // The iCCP inflate bomb: the decoder's limit stops it; the image is refused or decoded
    // without the profile, never inflated.
    match codec::process(Request::Auto, png_iccp_bomb()) {
        Err(Failure::Refused(m)) => eprintln!("iCCP bomb refused: {m}"),
        Ok(o) => assert_eq!((o.width, o.height), (1, 1)),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn oversized_output_is_halved_then_refused() {
    // 2048x2048 RGBA noise is a ~16 MiB PNG: halved once to 1024x1024 (~4 MiB).
    let p = noise(2048, 2048, Layout::Rgba);
    let out = codec::encode_fitting(Request::Png, p).unwrap();
    assert_eq!((out.width, out.height, out.halvings), (1024, 1024, 1));
    assert!(out.bytes.len() <= MAX_OUTPUT_BYTES);
    check_structure(out.format, &out.bytes);
    // Odd sizes round up.
    let out = codec::encode_fitting(Request::Png, noise(2047, 1501, Layout::Rgba)).unwrap();
    assert_eq!((out.width, out.height, out.halvings), (1024, 751, 1));
    // 4096x4096 noise needs three halvings for PNG; WebP fits as is.
    let out = codec::encode_fitting(Request::Png, noise(4096, 4096, Layout::Rgb)).unwrap();
    assert_eq!((out.width, out.height, out.halvings), (1024, 1024, 2));
    let out = codec::encode_fitting(Request::Auto, noise(4096, 4096, Layout::Rgb)).unwrap();
    assert_eq!(out.format, Format::Webp);
    assert!(out.halvings <= 1, "{}", out.halvings);
}

#[test]
fn truncated_and_corrupted_files_never_panic() {
    // Every prefix length class and some bit flips of every fixture: the pipeline returns a
    // result (ok, refused or error) and never panics. In media.wasm a panic only costs the image
    // (it aborts the instance: status 2), but a panic here is a bug worth knowing about.
    //
    // AVIF is left out here: rav1d is called through its C ABI, which cannot unwind, and it
    // panics (aborting the process) on some corrupt AV1 streams (`decode.rs` `on_error` unwraps a
    // missing frame header). tests/sandbox.rs fuzzes AVIF in the real sandbox, where that abort
    // is a trap that costs one image.
    let mut outcomes = [0usize; 3];
    let mut panics = Vec::new();
    for x in VALID.iter().filter(|x| !x.name.ends_with(".avif")) {
        let input = fixture(x.name);
        for (i, c) in damaged(&input, 24).into_iter().enumerate() {
            match catch_unwind(AssertUnwindSafe(|| codec::process(Request::Auto, c))) {
                Ok(Ok(o)) => {
                    check_structure(o.format, &o.bytes);
                    outcomes[0] += 1;
                }
                Ok(Err(Failure::Refused(_))) => outcomes[1] += 1,
                Ok(Err(Failure::Error(_))) => outcomes[2] += 1,
                Err(_) => panics.push(format!("{} case {i}", x.name)),
            }
        }
    }
    eprintln!("ok {} refused {} error {}", outcomes[0], outcomes[1], outcomes[2]);
    assert!(panics.is_empty(), "panics: {panics:?}");
    assert!(outcomes[2] > 100, "most damaged files are errors");
}

#[test]
fn truncated_pngs_are_errors() {
    let input = fixture("png_rgb.png");
    for cut in [8, 20, 33, 60, input.len() / 2, input.len() - 13] {
        assert!(matches!(codec::process(Request::Auto, input[..cut].to_vec()), Err(Failure::Error(_))), "cut {cut}");
    }
}

#[test]
fn large_images_round_trip() {
    let p = photo(1920, 1080);
    for progressive in [false, true] {
        let j = jpeg(&p, 90, progressive);
        let out = codec::process(Request::Auto, j).unwrap();
        assert_eq!((out.format, out.width, out.height), (Format::Webp, 1920, 1080));
        check_structure(out.format, &out.bytes);
        let back = redecode(&out.bytes);
        let (a, b) = (rgb_at(&back, 960, 540), rgb_at(&p, 960, 540));
        assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 12), "{a:?} vs {b:?}");
    }
    let j = jpeg(&photo(4096, 4096), 85, true);
    let out = codec::process(Request::Auto, j).unwrap();
    assert_eq!((out.width, out.height), (4096, 4096));
}
