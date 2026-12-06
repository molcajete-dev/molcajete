//! Benchmark of taking RDP bitmap updates into the display on a 5K desktop:
//! the copy straight from IronRDP's image (`source_at` +
//! `Display::put_image`) against the previous `extract_rgba` +
//! `Display::put`, which copied every rectangle twice.
//!
//! Like `display::bench`, it is an ignored test; run it with optimisations:
//!
//! ```text
//! cargo test --release -p molcajete-daemon rdp::bench -- --ignored --nocapture --test-threads=1
//! ```

use std::time::{Duration, Instant};

use ironrdp_graphics::image_processing::PixelFormat;

use super::graphics::{Area, extract_rgba, source_at};
use crate::display::{Display, ImageFormats};
use crate::io::Output;

const WIDTH: u32 = 5120;
const HEIGHT: u32 = 2654;
const RUNS: usize = 15;

/// Rectangles the way servers send them: the whole screen in 64×64 tiles
/// (classic bitmap updates are at most 64 pixels on a side on the wire),
/// or scattered small changes (typing, menus, cursors in documents).
fn tiles() -> Vec<Area> {
    let mut areas = Vec::new();
    for y in (0..HEIGHT).step_by(64) {
        for x in (0..WIDTH).step_by(64) {
            areas.push(Area {
                x,
                y,
                width: 64.min(WIDTH - x),
                height: 64.min(HEIGHT - y),
            });
        }
    }
    areas
}

fn scattered() -> Vec<Area> {
    let mut seed = 0x5eed_1234_abcd_ef01u64;
    let mut next = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % u64::from(n)) as u32
    };
    (0..4000)
        .map(|_| {
            let width = 8 + next(248);
            let height = 8 + next(56);
            Area {
                x: next(WIDTH - width),
                y: next(HEIGHT - height),
                width,
                height,
            }
        })
        .collect()
}

/// A desktop of noise, so that no copy can be skipped.
fn image() -> Vec<u8> {
    let mut seed = 0x1234_5678_9abc_def1u64;
    (0..WIDTH as usize * HEIGHT as usize * 4)
        .map(|_| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 56) as u8
        })
        .collect()
}

fn run(name: &str, areas: &[Area], format: PixelFormat) {
    let data = image();
    let stride = WIDTH as usize * 4;
    let mut display = Display::new(ImageFormats::default(), true);
    display.resize(WIDTH, HEIGHT, &mut Output::text());
    let megapixels = areas
        .iter()
        .map(|a| f64::from(a.width) * f64::from(a.height))
        .sum::<f64>()
        / 1e6;

    let pass = |display: &mut Display, apply: &dyn Fn(&mut Display, Area)| {
        let started = Instant::now();
        for &area in areas {
            apply(display, area);
        }
        started.elapsed()
    };
    let old_copy = |display: &mut Display, area: Area| {
        let rgba = extract_rgba(&data, stride, format, area);
        display.put(area.x, area.y, area.width, area.height, &rgba);
    };
    let new_copy = |display: &mut Display, area: Area| {
        let source = source_at(&data, stride, format, area).expect("4 bytes per pixel");
        display.put_image(area.x, area.y, area.width, area.height, &source);
    };
    // Alternated, so that both see the same machine load.
    let (mut old, mut new): (Vec<Duration>, Vec<Duration>) = (0..RUNS)
        .map(|_| (pass(&mut display, &old_copy), pass(&mut display, &new_copy)))
        .unzip();
    let median = |runs: &mut Vec<Duration>| {
        runs.sort();
        runs[RUNS / 2].as_secs_f64() * 1000.0
    };
    let (old, new) = (median(&mut old), median(&mut new));

    let mut reference = Display::new(ImageFormats::default(), true);
    reference.resize(WIDTH, HEIGHT, &mut Output::text());
    pass(&mut reference, &old_copy);
    assert!(
        reference.framebuffer() == display.framebuffer(),
        "copies differ"
    );
    println!(
        "bench {name:<9} {format:<8} {:5} rects {megapixels:5.1} MP | extract+put {old:7.2} ms ({:5.2} ms/MP) | put_image {new:7.2} ms ({:5.2} ms/MP) | {:+.0}%",
        areas.len(),
        old / megapixels,
        new / megapixels,
        (new / old - 1.0) * 100.0,
        format = format!("{format:?}"),
    );
}

#[test]
#[ignore = "benchmark"]
fn bitmap_updates() {
    let (tiles, scattered) = (tiles(), scattered());
    // RgbA32 is what the session decodes into; BgrA32 takes the shuffle.
    for format in [PixelFormat::RgbA32, PixelFormat::BgrA32] {
        run("tiles", &tiles, format);
        run("scattered", &scattered, format);
    }
}

mod progressive_bench {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use ironrdp_core::encode_vec;
    use ironrdp_egfx::pdu::{
        CapabilitiesConfirmPdu, CapabilitiesV107Flags, CapabilitySet, Codec2Type, CreateSurfacePdu,
        EndFramePdu, GfxPdu, MapSurfaceToOutputPdu, PixelFormat as EgfxPixelFormat,
        ResetGraphicsPdu, StartFramePdu, Timestamp, WireToSurface2Pdu,
    };
    use ironrdp_graphics::progressive::{
        COEFFICIENTS_PER_COMPONENT, ProgressiveDecoder, TILE_DIM, TileExecutor, encode_first_pass,
        rgba_to_ycbcr,
    };
    use ironrdp_graphics::zgfx;
    use ironrdp_pdu::codecs::rfx::RfxRectangle;
    use ironrdp_pdu::codecs::rfx::progressive::{
        ComponentCodecQuant, ProgressiveBlock, ProgressiveCodecQuant, ProgressiveFrameBeginPdu,
        ProgressiveFrameEndPdu, ProgressiveRegion, ProgressiveSyncPdu, ProgressiveTile, TileFirst,
        encode_progressive_stream,
    };
    use rayon::ThreadPoolBuilder;

    use super::super::gfx::{PROGRESSIVE_PARALLEL_THRESHOLD, Pipeline, PoolTileExecutor};
    use crate::display::{Display, ImageFormats, set_encode_threads, shared_pool};
    use crate::io::Output;

    const PROG_WIDTH: u16 = 4064;
    const PROG_HEIGHT: u16 = 2636;
    const PARTIAL_TILES: usize = 857;
    const FULL_TILES: usize = 2688;
    const BENCH_RUNS: usize = 15;

    #[derive(Clone, Copy)]
    enum Content {
        Gradient,
        SparseUi,
        DenseText,
    }

    impl Content {
        fn name(self) -> &'static str {
            match self {
                Self::Gradient => "gradient",
                Self::SparseUi => "sparse_ui",
                Self::DenseText => "dense_text",
            }
        }
    }

    fn pixel_for(content: Content, x: usize, y: usize) -> [u8; 3] {
        match content {
            Content::Gradient => [
                (x * 255 / usize::from(PROG_WIDTH)) as u8,
                (y * 255 / usize::from(PROG_HEIGHT)) as u8,
                ((x + y) * 255 / (usize::from(PROG_WIDTH) + usize::from(PROG_HEIGHT))) as u8,
            ],
            Content::DenseText => {
                let line = y / 13;
                let row = y % 13;
                let cell = x / 7;
                let col = x % 7;
                if row >= 9 || col >= 6 {
                    [0xFF, 0xFF, 0xFF]
                } else {
                    let h = (cell.wrapping_mul(2_654_435_761)
                        ^ line.wrapping_mul(40_503)
                        ^ row.wrapping_mul(2_246_822_519))
                        >> 7;
                    if h & 1 != 0 || (h & 6) == 6 {
                        [0x11, 0x11, 0x11]
                    } else {
                        [0xFF, 0xFF, 0xFF]
                    }
                }
            }
            Content::SparseUi => {
                if (60..760).contains(&x) && (50..550).contains(&y) {
                    let lx = x - 60;
                    let ly = y - 50;
                    if ly < 32 {
                        [0x1F, 0x5F, 0x9F]
                    } else if ly < 280 {
                        pixel_for(Content::DenseText, lx, ly)
                    } else {
                        [0xF4, 0xF4, 0xF4]
                    }
                } else {
                    let v = 0x30
                        + (x + y) * 0x20 / (usize::from(PROG_WIDTH) + usize::from(PROG_HEIGHT));
                    [(v / 3) as u8, (v / 2) as u8, v as u8]
                }
            }
        }
    }

    fn build_progressive_bitmap(
        content: Content,
        tile_count: usize,
        use_reduce_extrapolate: bool,
    ) -> Vec<u8> {
        let w = usize::from(PROG_WIDTH);
        let h = usize::from(PROG_HEIGHT);
        let tiles_x = w.div_ceil(usize::from(TILE_DIM));

        let base_quant = ComponentCodecQuant {
            ll3: 6,
            hl3: 6,
            lh3: 6,
            hh3: 6,
            hl2: 6,
            lh2: 6,
            hh2: 6,
            hl1: 6,
            lh1: 6,
            hh1: 6,
        };
        let prog_quant = ComponentCodecQuant::LOSSLESS;

        let mut tile_rgba = [0u8; 64 * 64 * 4];
        let mut y_comp = [0i16; COEFFICIENTS_PER_COMPONENT];
        let mut cb_comp = [0i16; COEFFICIENTS_PER_COMPONENT];
        let mut cr_comp = [0i16; COEFFICIENTS_PER_COMPONENT];
        let mut encoded = Vec::with_capacity(tile_count);

        for idx in 0..tile_count {
            let tx = idx % tiles_x;
            let ty = idx / tiles_x;
            let x0 = tx * 64;
            let y0 = ty * 64;
            let cw = (w - x0).min(64);
            let ch = (h - y0).min(64);
            tile_rgba.fill(0);
            for row in 0..ch {
                for col in 0..cw {
                    let [r, g, b] = pixel_for(content, x0 + col, y0 + row);
                    let off = (row * 64 + col) * 4;
                    tile_rgba[off..off + 4].copy_from_slice(&[r, g, b, 0xFF]);
                }
            }
            rgba_to_ycbcr(&tile_rgba, &mut y_comp, &mut cb_comp, &mut cr_comp);

            let mut y_buf = vec![0u8; 8192];
            let mut cb_buf = vec![0u8; 8192];
            let mut cr_buf = vec![0u8; 8192];
            let y_len = encode_first_pass(
                &mut y_comp,
                &mut y_buf,
                &base_quant,
                &prog_quant,
                use_reduce_extrapolate,
            )
            .expect("encode Y");
            let cb_len = encode_first_pass(
                &mut cb_comp,
                &mut cb_buf,
                &base_quant,
                &prog_quant,
                use_reduce_extrapolate,
            )
            .expect("encode Cb");
            let cr_len = encode_first_pass(
                &mut cr_comp,
                &mut cr_buf,
                &base_quant,
                &prog_quant,
                use_reduce_extrapolate,
            )
            .expect("encode Cr");
            y_buf.truncate(y_len);
            cb_buf.truncate(cb_len);
            cr_buf.truncate(cr_len);
            encoded.push((tx as u16, ty as u16, y_buf, cb_buf, cr_buf));
        }

        let tiles: Vec<ProgressiveTile<'_>> = encoded
            .iter()
            .map(|(tx, ty, y_data, cb_data, cr_data)| {
                ProgressiveTile::First(TileFirst {
                    quant_idx_y: 0,
                    quant_idx_cb: 0,
                    quant_idx_cr: 0,
                    x_idx: *tx,
                    y_idx: *ty,
                    flags: 0,
                    quality: 0,
                    y_data,
                    cb_data,
                    cr_data,
                    tail_data: &[],
                })
            })
            .collect();

        encode_progressive_stream(&[
            ProgressiveBlock::Sync(ProgressiveSyncPdu),
            ProgressiveBlock::FrameBegin(ProgressiveFrameBeginPdu {
                frame_index: 0,
                region_count: 1,
            }),
            ProgressiveBlock::Region(ProgressiveRegion {
                tile_size: 0x40,
                rects: vec![RfxRectangle {
                    x: 0,
                    y: 0,
                    width: PROG_WIDTH,
                    height: PROG_HEIGHT,
                }],
                quant_vals: vec![base_quant],
                quant_prog_vals: vec![ProgressiveCodecQuant {
                    quality: 0,
                    y_quant: prog_quant,
                    cb_quant: prog_quant,
                    cr_quant: prog_quant,
                }],
                flags: u8::from(use_reduce_extrapolate),
                tiles,
            }),
            ProgressiveBlock::FrameEnd(ProgressiveFrameEndPdu),
        ])
        .expect("encode progressive stream")
    }

    fn wrap_frame_pdus(frame_id: u32, bitmap_data: Vec<u8>) -> Vec<u8> {
        let pdus = [
            GfxPdu::StartFrame(StartFramePdu {
                timestamp: Timestamp {
                    milliseconds: 0,
                    seconds: 0,
                    minutes: 0,
                    hours: 0,
                },
                frame_id,
            }),
            GfxPdu::WireToSurface2(WireToSurface2Pdu {
                surface_id: 1,
                codec_id: Codec2Type::RemoteFxProgressive,
                codec_context_id: 7,
                pixel_format: EgfxPixelFormat::XRgb,
                bitmap_data,
            }),
            GfxPdu::EndFrame(EndFramePdu { frame_id }),
        ];
        let raw: Vec<u8> = pdus
            .iter()
            .flat_map(|pdu| encode_vec(pdu).expect("encode pdu"))
            .collect();
        zgfx::wrap_uncompressed(&raw)
    }

    fn setup_pipeline(threads: usize) -> Pipeline {
        let executor: Option<Box<dyn TileExecutor>> = if threads <= 1 {
            None
        } else {
            let pool = Arc::new(
                ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .expect("pool"),
            );
            Some(Box::new(PoolTileExecutor {
                pool,
                threshold: PROGRESSIVE_PARALLEL_THRESHOLD,
            }))
        };
        let mut pipeline = Pipeline::new_server_decode_with_executor(executor);
        let _ = pipeline.start(1).expect("start");
        let setup = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                &CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                },
            )),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: u32::from(PROG_WIDTH),
                height: u32::from(PROG_HEIGHT),
                monitors: Vec::new(),
            }),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: 1,
                width: PROG_WIDTH,
                height: PROG_HEIGHT,
                pixel_format: EgfxPixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: 1,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
        ];
        let raw: Vec<u8> = setup
            .iter()
            .flat_map(|p| encode_vec(p).expect("encode setup"))
            .collect();
        let _ = pipeline
            .process(1, &zgfx::wrap_uncompressed(&raw))
            .expect("setup");
        let _ = pipeline.take_frames();
        pipeline
    }

    fn percentile(sorted: &[Duration], pct: f64) -> f64 {
        let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
        sorted[idx].as_secs_f64() * 1000.0
    }

    fn bench_pipeline() {
        println!(
            "\n=== molcajeted Pipeline::process (4064x2636 ServerDecode, threshold={PROGRESSIVE_PARALLEL_THRESHOLD}) ==="
        );
        let scenarios = [
            (PARTIAL_TILES, Content::Gradient, true),
            (PARTIAL_TILES, Content::SparseUi, true),
            (PARTIAL_TILES, Content::DenseText, true),
            (PARTIAL_TILES, Content::SparseUi, false),
            (FULL_TILES, Content::Gradient, true),
            (FULL_TILES, Content::SparseUi, true),
            (FULL_TILES, Content::DenseText, true),
        ];

        for (tile_count, content, reduce_extrapolate) in scenarios {
            let dwt = if reduce_extrapolate {
                "extrapolate"
            } else {
                "classic_dwt"
            };
            let payload = wrap_frame_pdus(
                1,
                build_progressive_bitmap(content, tile_count, reduce_extrapolate),
            );
            let mut baseline_ms = 0.0;
            for threads in [1usize, 2, 4, 8] {
                let mut pipeline = setup_pipeline(threads);
                let _ = pipeline.process(1, &payload).expect("warmup");
                let _ = pipeline.take_frames();
                let mut samples = Vec::with_capacity(BENCH_RUNS);
                for _ in 0..BENCH_RUNS {
                    let started = Instant::now();
                    let _ = pipeline.process(1, &payload).expect("decode");
                    let _ = pipeline.take_frames();
                    samples.push(started.elapsed());
                }
                samples.sort();
                let median_ms = percentile(&samples, 0.5);
                if threads == 1 {
                    baseline_ms = median_ms;
                }
                let us_per_tile = median_ms * 1000.0 / tile_count as f64;
                let max_fps = 1000.0 / median_ms;
                let speedup = baseline_ms / median_ms;
                println!(
                    "tiles={tile_count:4} {content:<10} {dwt:<11} threads={threads} | median={median_ms:6.2} ms | {us_per_tile:5.1} us/tile | {max_fps:5.1} fps | {speedup:4.2}x",
                    content = content.name(),
                );
            }
        }
    }

    fn bench_threshold_sweep() {
        println!("\n=== PoolTileExecutor threshold sweep (8 threads vs inline) ===");
        let pool = Arc::new(
            ThreadPoolBuilder::new()
                .num_threads(8)
                .build()
                .expect("pool"),
        );
        for content in [Content::SparseUi, Content::DenseText] {
            for tile_count in [1usize, 2, 4, 8, 16, 32, 64] {
                let stream = build_progressive_bitmap(content, tile_count, true);
                let mut inline_dec = ProgressiveDecoder::new();
                let mut pool_dec = ProgressiveDecoder::with_executor(Box::new(PoolTileExecutor {
                    pool: Arc::clone(&pool),
                    threshold: 1,
                }));

                let _ = inline_dec.decode_bitmap(1, 0, PROG_WIDTH, PROG_HEIGHT, &stream);
                let _ = pool_dec.decode_bitmap(1, 0, PROG_WIDTH, PROG_HEIGHT, &stream);

                let runs = 40;
                let mut inline_times = Vec::with_capacity(runs);
                let mut pool_times = Vec::with_capacity(runs);
                for _ in 0..runs {
                    let s1 = Instant::now();
                    let _ = inline_dec
                        .decode_bitmap(1, 0, PROG_WIDTH, PROG_HEIGHT, &stream)
                        .expect("inline");
                    inline_times.push(s1.elapsed());

                    let s2 = Instant::now();
                    let _ = pool_dec
                        .decode_bitmap(1, 0, PROG_WIDTH, PROG_HEIGHT, &stream)
                        .expect("pool");
                    pool_times.push(s2.elapsed());
                }
                inline_times.sort();
                pool_times.sort();
                let inline_us = percentile(&inline_times, 0.5) * 1000.0;
                let pool_us = percentile(&pool_times, 0.5) * 1000.0;
                println!(
                    "{content:<10} tiles={tile_count:2} | inline={inline_us:7.1} us | pool={pool_us:7.1} us | ratio={:.2}x",
                    inline_us / pool_us,
                    content = content.name(),
                );
            }
        }
    }

    fn bench_shared_pool_contention() {
        println!(
            "\n=== Shared pool contention (encode_threads=8): Display::flush + Progressive ==="
        );
        set_encode_threads(8);
        let pool = shared_pool().expect("shared 8-thread pool");
        let stream = build_progressive_bitmap(Content::SparseUi, PARTIAL_TILES, true);

        let w = u32::from(PROG_WIDTH);
        let h = u32::from(PROG_HEIGHT);
        let mut frame = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let [r, g, b] = pixel_for(Content::SparseUi, x, y);
                let off = (y * w as usize + x) * 4;
                frame[off..off + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }

        let measure_flush = || {
            let mut disp = Display::new(ImageFormats::default(), true);
            disp.resize(w, h, &mut Output::text());
            let mut samples = Vec::with_capacity(20);
            let mut local = frame.clone();
            for i in 0..20u8 {
                // Touch a 2048x1024 textured area so Display::flush splits it into
                // multiple >512 KiPx strips and exercises the shared rayon pool.
                for y in (100..1124).step_by(32) {
                    for x in (100..2148).step_by(32) {
                        let off = (y * w as usize + x) * 4;
                        local[off] = local[off].wrapping_add(i.wrapping_add(1));
                        local[off + 1] =
                            local[off + 1].wrapping_add(i.wrapping_mul(3).wrapping_add(1));
                    }
                }
                disp.put(0, 0, w, h, &local);
                let mut out = Output::text();
                let started = Instant::now();
                let _ = disp.flush(&mut out);
                samples.push(started.elapsed());
            }
            samples.sort();
            (percentile(&samples, 0.5), percentile(&samples, 0.95))
        };

        let (solo_p50, solo_p95) = measure_flush();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let bg_pool = Arc::clone(&pool);
        let bg_stream = stream.clone();
        let bg = std::thread::spawn(move || {
            let mut dec = ProgressiveDecoder::with_executor(Box::new(PoolTileExecutor {
                pool: bg_pool,
                threshold: PROGRESSIVE_PARALLEL_THRESHOLD,
            }));
            let mut times = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) {
                let s = Instant::now();
                let _ = dec
                    .decode_bitmap(1, 0, PROG_WIDTH, PROG_HEIGHT, &bg_stream)
                    .expect("bg decode");
                times.push(s.elapsed());
            }
            times
        });

        // Give the background progressive decoder a moment to enter steady state.
        std::thread::sleep(Duration::from_millis(50));
        let (contended_p50, contended_p95) = measure_flush();
        stop.store(true, Ordering::Relaxed);
        let mut bg_times = bg.join().expect("bg join");
        bg_times.sort();
        let dec_p50 = percentile(&bg_times, 0.5);
        let dec_p95 = percentile(&bg_times, 0.95);

        set_encode_threads(0);
        println!(
            "Display::flush solo:      p50={solo_p50:6.2} ms | p95={solo_p95:6.2} ms\n\
             Display::flush contended: p50={contended_p50:6.2} ms | p95={contended_p95:6.2} ms\n\
             Progressive 857-tile bg:  p50={dec_p50:6.2} ms | p95={dec_p95:6.2} ms ({} frames)",
            bg_times.len()
        );
    }

    pub(super) fn run_all() {
        bench_pipeline();
        bench_threshold_sweep();
        bench_shared_pool_contention();
    }
}

#[test]
#[ignore = "benchmark"]
fn progressive() {
    progressive_bench::run_all();
}
