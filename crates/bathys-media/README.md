<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-media

The media worker of SPEC §5.1. hostd never decodes a plugin-supplied image itself (remote, `asset:`
and `data:` sources, icons, posters, artwork; §6.4). It hands the bytes to a sandbox of the same kind
as a plugin's, running `bathys-sandbox --media` with **media.wasm**, and gets back a PNG or a lossy
WebP that carries nothing but pixels.

The crate has three parts:

| Part | Feature | Target | What |
|---|---|---|---|
| `frame` | always | any | The §5.1 media framing, shared by everything below. No dependencies. |
| `codec` + bin `bathys-media` | `codec` (default) | wasm32-wasip1 (shipping), native (tests) | The decode/re-encode pipeline. The binary built for wasm32-wasip1 is media.wasm. |
| `client` | `client` (default) | native only | `MediaWorker`, the host side hostd links. |

hostd depends on it with `default-features = false, features = ["client"]`, which pulls in only
`bathys-sandbox` (itself with `default-features = false`) and `thiserror`. No decoder is linked into
hostd.

## Framing (§5.1)

hostd writes one frame per image to the worker's stdin and reads exactly one result per frame, in
order, from its stdout. Both are binary with fixed little-endian headers (images do not fit the
1 MiB JSON lines of §5.2).

Request frame:

| Offset | Size | Field |
|---|---|---|
| 0 | u8 | request: `0` = PNG if the image has alpha, else WebP; `1` = PNG |
| 1 | u32 LE | length `n`, at most 10 MiB |
| 5 | `n` | the image bytes. Their type is sniffed from the bytes, never from a name or MIME type. |

Result:

| Offset | Size | Field |
|---|---|---|
| 0 | u8 | status: `0` ok, `1` refused, `2` error |
| 1 | u8 | format: `0` PNG, `1` WebP |
| 2 | u16 LE | width |
| 4 | u16 LE | height |
| 6 | u32 LE | length `m`, at most 6 MiB (`0` unless ok) |
| 10 | `m` | the encoded image |

A refused or failed result is `[status, 0, 0, 0, 0, 0, 0, 0, 0, 0]`. A frame over 10 MiB, an unknown
request byte or input that ends inside a frame ends the worker; the client never sends one.

## Who does what

- **bathys-sandbox `--media`** (not this crate) reads the frames. It creates a fresh Store and
  instance of the precompiled media.wasm for every frame (new linear memory, capped at 192 MiB), gives
  it the whole frame as its stdin, and lets it use at most 2 s of CPU time on its wasm thread (and at
  most 10 s of wall time) from the end of the frame. A trap, a timeout, a
  non-zero exit or a malformed result becomes a status-2 result plus a `BATHYS-ERROR media …`
  stderr line, and the worker takes the next frame.
- **media.wasm** (`src/main.rs`) is a WASI command. It reads one frame, runs the pipeline, writes
  one result and exits 0. Refusals and decode errors are normal results. A panic or a failed
  allocation aborts the instance (wasm32-wasip1 is `panic=abort`); the sandbox reports that as
  status 2.
- **`MediaWorker`** (`src/client.rs`) starts the worker on demand and sends one image at a time.
  It enforces a host-side deadline, checks every result, replaces a dead or misbehaving worker, and
  stops the worker after 60 s idle (§2).

### Failure model

The design decision is that one bad image never kills the worker: every image gets a fresh
instance. Catching panics inside wasm is impossible (`panic=abort`) and not needed. An instance that
aborts costs one image. The long-lived process is bathys-sandbox, which never runs decoder code
natively. The client restarts the worker in these cases:

| Event | Client result | Worker |
|---|---|---|
| status 1 / 2 | `Refused` / `Failed(Some(BATHYS-ERROR text))` | kept |
| no result within the deadline (default 15 s, from when the frame is queued; the sandbox's own bound is 2 s of CPU time and 10 s of wall time) | `Timeout` | killed, next request starts a fresh one |
| result header or encoded bytes fail the checks below | `Protocol` | killed |
| worker died (OOM kill at `MemoryMax`, SIGSYS, crash) | `Crashed`; if it died before taking the frame, retried once on a fresh worker | replaced |
| 5 such losses within 10 minutes | `Unavailable(retry_in)` for 60 s | not restarted |
| input over 10 MiB | `InputTooLarge`, nothing sent | untouched |

The client trusts nothing it receives. It checks every result header the way bathys-sandbox does. It
also checks every encoded image's structure before returning it: a PNG must have IHDR first with the
announced size, 8-bit gray/RGB(A), no interlace, then only IDAT chunks, then IEND, every chunk with a
correct CRC and nothing after IEND (exactly what the encoder writes; a worker that a hostile image
took over can therefore not hand renderers an iCCP, zTXt or vendor chunk to parse); a WebP must be a
simple `VP8 ` file with consistent RIFF and chunk sizes and the announced key-frame size. A worker
whose output fails these checks is treated as compromised and replaced. Waiting for frame bytes is
not wasm time, so a frame that arrives slowly still gets its full budget (`tests/worker.rs`).

## Pipeline (`codec::process`)

1. **Sniff**: PNG, JPEG, GIF, WebP (`RIFF…WEBP`) or AVIF (`ftyp` with the `avif` or `avis` brand).
   Anything else is refused: HTML, SVG, BMP, TIFF, HEIC, ZIP, and so on.
2. **Size check before any pixel buffer exists.** Each decoder reads only its headers and refuses a
   side over 4096 or a size of zero (IHDR; JPEG SOF; GIF logical screen and frame; WebP VP8/VP8L/VP8X;
   AVIF `ispe`, and rav1d's own `frame_size_limit`). Decompression-bomb guards:
   - PNG: text chunks are skipped unparsed (no zTXt/iTXt inflation). The png crate's own allocations
     (iCCP, eXIf, rows) are capped at 24 MiB, so a 64 MiB iCCP inflate bomb is refused. 16-bit,
     palette, low-bit and tRNS images are normalised to 8 bits while decoding, with no 16-bit buffer.
   - JPEG: at most 100 progressive scans. Arithmetic-coded and lossless JPEGs are refused. The
     estimated coefficient memory (`w × h × components × 2` for progressive) must fit 112 MiB.
   - GIF: the frame buffer is limited to 4096 × 4096 indices, and only the first frame is decoded.
   - WebP: image-webp's memory limit is 96 MiB.
   - Every buffer this crate allocates is reserved fallibly, so an allocation that cannot be met is a
     status-2 error, not an abort.
3. **First frame only**: the APNG default image, the first GIF frame composited on a transparent
   canvas of the logical screen size, the first frame of an animated WebP, the AVIF primary item
   (with its alpha item, straight or premultiplied).
4. **Colour to sRGB** with qcms (Firefox's CMS), in precedence order:
   - an ICC profile (JPEG APP2, PNG iCCP, WebP ICCP, AVIF `colr`/`prof`);
   - H.273 code points (PNG cICP, AVIF `nclx` or the AV1 sequence header);
   - PNG gAMA with or without cHRM.

   A profile equivalent to sRGB (every probe colour within one step) costs no pass. An unusable one is
   ignored and the pixels are shown as sRGB, as browsers do. Unusable means unreadable, a device link
   or abstract class, a colour space that does not match the samples, a CMYK profile on a CMYK JPEG,
   or reserved code points (qcms would panic on those). Gray images with a non-trivial profile become
   RGB.
5. **Orientation**: EXIF Orientation (JPEG APP1, PNG eXIf, WebP EXIF) and AVIF `irot` then `imir`
   are applied to the pixels. Nothing else in the EXIF block is parsed.
6. A fully opaque alpha channel is dropped.
7. **Encode**:
   - PNG (`codec::encode::png`) is written here from pixels: signature, IHDR, IDAT (fdeflate,
     per-row Sub/Up/Paeth), IEND. No other chunk exists in the output.
   - Lossy WebP at quality 90 uses libwebp's encoder (C, compiled to wasm with the WASI clang
     toolchain). It only ever sees pixels this program produced and writes a simple `VP8 ` file
     without VP8X, ICCP, EXIF or XMP. It uses method 2 up to 4 MP and method 0 above, so 4096×4096
     photos fit the 2 s budget. `partition_limit` 50 lets libwebp trade quality to keep huge, noisy
     images inside the 512 KiB first partition; an overflow that still happens counts as "too
     large" and leads to halving.

   Both encoders stop as soon as the output passes 6 MiB.
8. **Halving**: while the output is over 6 MiB, both sides are halved with a 2×2 box filter
   (alpha-weighted, odd sides round up) and the image encoded again. After 3 halvings it is refused
   (§5.1).

Output format: PNG when hostd asks for PNG (`steam.artwork.set` does) or when the image has
(non-opaque) alpha, else lossy WebP.

### Decoders and their limits

All decoders are pure Rust and run only inside the wasm instance.

| Input | Decoder | Not supported (refused or error) |
|---|---|---|
| PNG / APNG | `png` 0.18 | none known; APNG gives its default image |
| JPEG | `zune-jpeg` 0.5 | arithmetic coding, lossless (SOF3/SOF11). CMYK/YCCK is converted by zune-jpeg without its ICC profile. |
| GIF | `gif` 0.14 | none; the first frame only |
| WebP | `image-webp` 0.2 | a lossless image exactly 16384 wide: image-webp reads it as 0 wide (an upstream off-by-one); it is over 4096 anyway |
| AVIF | `mp4parse` 0.17 (Firefox's container parser) + `rav1d` 1.1 (Rust port of dav1d) | grid (tiled) images, items with essential unsupported properties, track-only sequences; YCgCo, BT.2020-CL, SMPTE 2085, chroma-derived and ICtCp matrices. HDR (PQ, HLG) is converted by qcms without tone mapping. Chroma is upsampled by replication. |

GIF is not in §5.1's input list. It is accepted here (first frame), see "Spec notes" below.

## hostd usage

```rust
use bathys_media::client::{MediaConfig, MediaWorker};
use bathys_media::frame::Request;

let mut cfg = MediaConfig::new(paths.exec(), paths.media_wasm(), empty_dir, isolation);
cfg.cache_dir = Some(precompile_cache); // the 0700 cache hostd already uses for runtime.wasm
cfg.spawn = spawn_options.clone();      // one SpawnOptions for all sandboxes (scope refusal memory)
cfg.on_stderr = Some(Arc::new(|line| tracing::debug!(target: "media", "{line}")));
let media = MediaWorker::new(cfg)?;     // starts nothing yet

// From a blocking thread (spawn_blocking): one image at a time, callers queue on a mutex.
match media.request(&bytes, Request::Auto) {
    Ok(img) => cache.put(img.format.mime(), img.bytes),   // PNG or WebP, ≤ 6 MiB, checked
    Err(_) => draw_placeholder(),                          // every error means "placeholder"
}
let health = media.status(); // running, pid, isolation report, starts, crashes, timeouts, served, …
```

`status()` never waits for a request in progress; it then returns the previous snapshot with
`busy` set. `request_with_timeout` overrides the deadline per call. When media.wasm is not
precompiled, the first request on a fresh worker gets an extra `compile_allowance` (60 s), because
the worker compiles the module itself (3 s with the release exec). The worker stops after 60 s idle and starts
again on the next request. The cold start (spawn plus loading the precompiled module) costs about
140 ms; dropping the `MediaWorker` stops it.

## Building

```sh
# media.wasm (ship as $prefix/share/bathysphere/media.wasm). --release (opt-level 3) is about 25 %
# faster than --profile release-wasm (opt-level s), and the 2 s budget is per image.
cargo build -p bathys-media --target wasm32-wasip1 --release
# -> target/wasm32-wasip1/release/bathys-media.wasm (2.7 MB; release-wasm: 2.1 MB)
```

libwebp's C sources are compiled with the WASI clang toolchain from `.cargo/config.toml` (`[env]`
`CC_wasm32_wasip1` and friends, shared with rquickjs).

## Tests

```sh
cargo build -p bathys-sandbox                                     # the exec (debug)
cargo build -p bathys-media --target wasm32-wasip1 --release      # media.wasm
cargo test -p bathys-media                                        # everything below
# Shipping numbers: the static musl exec
cargo build -p bathys-sandbox --release --target x86_64-unknown-linux-musl
BATHYS_SANDBOX_EXEC=$PWD/target/x86_64-unknown-linux-musl/release/bathys-sandbox \
  cargo test -p bathys-media --test measure -- --nocapture --test-threads 1
```

`BATHYS_SANDBOX_EXEC` and `BATHYS_MEDIA_WASM` override the exec and module paths. The worker tests
need bwrap (Full) and/or Landlock (NoBwrap) and run every case in each available mode; with
`BATHYS_TEST_REQUIRE_SANDBOX=1`, as in CI, a mode that cannot run fails them. They use no
cgroup scope (`NoScope`), because CI containers have no user systemd.

| Suite | What it covers |
|---|---|
| unit (`src/`) | Framing; sniffing; EXIF orientation parser; the 8 orientations and their composition; colour sources (sRGB no-ops, P3 → sRGB, gamma, broken and reserved descriptions ignored, HDR accepted); halving; PNG chunk set and cap; WebP simple format and cap; AVIF YUV matrices and premultiplied alpha; client result checks and config validation. |
| `tests/codec.rs` (native) | All 37 valid fixtures, auto and PNG requests: format, size, alpha, marker pixel, output structure. Reports what was done. ICC/cICP/gAMA conversion. EXIF GPS and all metadata stripped. Polyglot payloads dropped. Impostors refused. Bombs refused before decoding (PNG 100000², JPEG 60000², GIF 65535², WebP 10000², AVIF ispe 20000², over 10 MiB). In-limit bombs bounded (4096² inflate bomb, iCCP inflate bomb). Halving and refusal. About 1,000 truncated and bit-flipped variants never panic (AVIF excluded, see below). 1080p and 4096² JPEG round trips. |
| `tests/worker.rs` (real sandbox) | Every fixture byte-identical to the native pipeline, or within ±2 where qcms's SSE paths round differently. Bombs refused and the worker survives. 869 fuzzed images per mode, AVIF included (7 rav1d aborts contained as status 2, no state crossing images, slowest under 4 s). Worst-case 4096² images within `MemoryMax`. Timeouts, kills, idle stops, crash-loop pause. A misbehaving stand-in module (runaway, trap, malformed and fake "ok" results) is not trusted. |
| `tests/measure.rs` | Throughput and peak RSS per image class; cold start with and without the precompile cache; the fixed cost per image. |

Fixtures are 64×48 images (and one 1080p AVIF) made by `tests/fixtures/generate.py` (Pillow and
ffmpeg). Every metadata field carries the marker `BATHYS-SECRET`; the tests assert it never reaches an
output. Attack files (bombs, lying headers) are built in `tests/common/mod.rs`.

## Measurements

Measured on this machine (4 vCPU container, Linux 6.18, Landlock ABI 7) with the static musl release
exec, media.wasm built with `--release`, no cgroup scope. Each class had a fresh worker, and
"peak RSS" is the exec's VmHWM.

| Input | Output | First (incl. start) | Median | Images/s | Peak RSS |
|---|---|---|---|---|---|
| JPEG 640×360 | WebP | 171 ms | 26 ms | 38 | 11 MiB |
| JPEG 1920×1080 | WebP | 388 ms | 251 ms | 4.0 | 20 MiB |
| JPEG 1920×1080 progressive | WebP | 404 ms | 256 ms | 3.9 | 23 MiB |
| WebP 1920×1080 lossy | WebP | 475 ms | 316 ms | 3.2 | 21 MiB |
| PNG 1920×1080 RGBA | PNG | 291 ms | 145 ms | 6.9 | 33 MiB |
| AVIF 1920×1080 | WebP | 439 ms | 260 ms | 3.8 | 20 MiB |
| JPEG 3840×2160 | WebP | 732 ms | 604 ms | 1.7 | 51 MiB |
| JPEG 4096×4096 progressive | WebP | 1396 ms | 1223 ms | 0.8 | 111 MiB |
| PNG 4096×4096 RGBA (UI-like) | PNG | 707 ms | 580 ms | 1.7 | 75 MiB |

NoBwrap gives the same numbers within ±5 %. Other measurements:

- The fixed cost of a fresh instance is about 0.15 ms per image: a 1×1 PNG costs 0.16 ms, a refused
  junk frame 0.12 ms.
- Cold start: precompiling media.wasm takes 130 ms once the cache is warm (3 s when it is not); the
  first image with the precompiled module comes back in 141 ms, against 2.95 s when the sandbox has
  to compile media.wasm itself.
- Worst cases in one worker:

  | Image | Time |
  |---|---|
  | JPEG 4096² 4:4:4 progressive | 1.65 s |
  | JPEG 4096² 4:4:4 baseline | 1.34 s |
  | 4096² PNG inflate bomb | 0.38 s |
  | GIF 4096² | 0.73 s |
  | WebP 4096² | 1.54 s |

  Peak RSS over all of them was 161 MiB, against a `MemoryMax` of 256 MiB.
- The debug exec (the test default) is about 50 ms slower per image (an unoptimised wasmtime runtime).

Without wasm SIMD, lossy WebP encoding dominates: about 75 % of a 1080p JPEG → WebP. Natively with
SSE2, the same image takes 91 ms.

## Spec notes

- The task asked for an optional max box (downsizing to the size the renderer needs). The §5.1
  framing has no field for it, and bathys-sandbox kills the worker on any request byte other than 0
  or 1, so the client cannot offer it. A max box (for example u16 max width and height in the frame)
  would let JPEG decode at 1/2, 1/4 or 1/8 scale. That makes large sources several times faster and
  smaller, and most images are drawn at thumbnail or hero size (§6.2).
- The 2 s budget counts the wasm thread's CPU time (D-MEDIA-BUDGET), with a 10 s wall-clock
  backstop, because each sandbox's scope has `CPUQuota=50%`: on a throttled device a 1.2 s image
  (4096² JPEG here) needs about 2.4 s of wall time, which a wall-clock budget turned into a timeout.
- §5.1 lists PNG, JPEG, WebP and AVIF as inputs. GIF (the first frame) is accepted too, because
  Steam news and BBCode content is full of GIFs. hostd can refuse GIF before sending if the spec
  keeps it out.

## Dependencies

| Crate | Licence |
|---|---|
| `png` | MIT/Apache-2.0 |
| `gif` | MIT/Apache-2.0 |
| `zune-jpeg` | MIT/Apache-2.0/Zlib |
| `image-webp` | MIT/Apache-2.0 |
| `mp4parse` | MPL-2.0 |
| `rav1d` | BSD-2-Clause |
| `qcms` | MIT |
| `fdeflate` | MIT/Apache-2.0 |
| `crc32fast` | MIT/Apache-2.0 |
| `libwebp-sys` (vendored libwebp 1.6.0, BSD-3-Clause) | MIT |

MPL-2.0 is GPL-compatible through its secondary-licence clause.

Upstream bugs found by the fuzz tests (both contained):

- **rav1d 1.1.0** panics in `decode.rs` `on_error` (it unwraps a missing frame header) on some
  corrupt AV1 streams. The panic happens inside an `extern "C"` function, so it aborts. In media.wasm
  that aborts one instance (status 2); natively it would abort the process, which is why the native
  fuzz test leaves AVIF out.
- **qcms 0.3** panics on reserved or unspecified H.273 code points; the pipeline never passes them.
