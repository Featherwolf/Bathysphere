// SPDX-License-Identifier: GPL-2.0-or-later
//! GIF with the `gif` crate: the first frame, composited at its offset on a transparent canvas
//! of the logical screen size (as browsers show a GIF before it animates).
//!
//! Both the logical screen and the frame are checked against 4096×4096 before the frame's
//! LZW data is decoded, and the decoder's frame buffer is limited. Only the frame's palette
//! indices are decoded; the colours come from the local or global palette.

use std::io::Cursor;
use std::num::NonZeroU64;

use gif::{ColorOutput, DecodeOptions, MemoryLimit};

use super::color::Source;
use super::orient::Orientation;
use super::{check_size, Decoded, Failure, Layout, Pixels};

/// Decode the first frame of a GIF.
pub fn decode(input: Vec<u8>) -> Result<Decoded, Failure> {
    let err = |e: gif::DecodingError| Failure::error(format!("GIF: {e}"));
    let mut opts = DecodeOptions::new();
    opts.set_color_output(ColorOutput::Indexed);
    // One byte per pixel for the largest accepted frame.
    opts.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(4096 * 4096).expect("non-zero")));
    opts.check_frame_consistency(false);
    opts.allow_unknown_blocks(true);
    let mut d = opts.read_info(Cursor::new(&input[..])).map_err(err)?;
    let (sw, sh) = (u32::from(d.width()), u32::from(d.height()));
    let global = d.global_palette().map(<[u8]>::to_vec);
    let frame = d.next_frame_info().map_err(err)?.ok_or_else(|| Failure::error("GIF has no image"))?;
    let (left, top) = (u32::from(frame.left), u32::from(frame.top));
    let (fw, fh) = (u32::from(frame.width), u32::from(frame.height));
    let transparent = frame.transparent;
    let local = frame.palette.clone();
    check_size(fw, fh)?;
    // A zero logical screen means "use the frame"; otherwise the frame is clipped to it.
    let (cw, ch) = if sw == 0 || sh == 0 { (left + fw, top + fh) } else { (sw, sh) };
    check_size(cw, ch)?;
    let palette = local.or(global).ok_or_else(|| Failure::error("GIF frame has no colour table"))?;
    let mut indices = super::zeroed(fw as usize * fh as usize)?;
    d.read_into_buffer(&mut indices).map_err(err)?;
    drop(d);
    drop(input);
    let mut canvas = Pixels::new(cw, ch, Layout::Rgba)?;
    let colours = palette.len() / 3;
    for fy in 0..fh {
        let y = top + fy;
        if y >= ch {
            break;
        }
        for fx in 0..fw {
            let x = left + fx;
            if x >= cw {
                break;
            }
            let i = indices[(fy * fw + fx) as usize];
            if Some(i) == transparent || usize::from(i) >= colours {
                continue;
            }
            let p = usize::from(i) * 3;
            let o = ((y * cw + x) * 4) as usize;
            canvas.data[o..o + 3].copy_from_slice(&palette[p..p + 3]);
            canvas.data[o + 3] = 255;
        }
    }
    Ok(Decoded { pixels: canvas, color: Source::Srgb, orientation: Orientation::Normal })
}
