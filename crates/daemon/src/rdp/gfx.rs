//! Graphics over the graphics pipeline ([MS-RDPEGFX]): the server draws
//! into surfaces with its newer codecs (H.264 as AVC420 and AVC444,
//! progressive RemoteFX, ClearCodec) and says where each frame ends, instead
//! of sending bitmap updates as they come.
//!
//! Two operating modes share one ZGFX decompressor for the lifetime of the
//! dynamic virtual channel:
//!
//! - **Passthrough (`PipelineMode::Passthrough`)**: when the Guacamole client
//!   supports `video/x-molcajete-egfx-h264-v1` and the server selects AVC420 or
//!   AVC444/AVC444v2, H.264 Annex B access units and surface/cache commands are
//!   re-framed directly as `molcajete_protocol::egfx_stream` operations without
//!   decoding H.264 on the daemon. Non-H.264 commands mixed into the stream
//!   (ClearCodec, Planar, RemoteFX, Progressive, Uncompressed) are decoded on
//!   the daemon and emitted as `EgfxOp::BitmapZstd`.
//! - **Server decode (`PipelineMode::ServerDecode`)**: IronRDP's
//!   [`GraphicsPipelineClient`] decodes every codec into the server-side
//!   [`Display`] framebuffer (used when passthrough is disabled, the server
//!   negotiates non-AVC V8, a viewer joins, a session is recorded, or the
//!   browser client rejects/fails WebCodecs decode).
//!
//! Keeping a single top-level [`zgfx::Decompressor`] lets the channel switch
//! cleanly from passthrough to server decode mid-session via an MS-RDPEGFX
//! 3.3.5.19 protocol reset without losing ZGFX LZ77 dictionary state.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ironrdp_core::{Decode as _, ReadCursor, encode_vec, impl_as_any};
use ironrdp_dvc::{DvcClientProcessor, DvcMessage, DvcProcessor};
use ironrdp_egfx::client::{BitmapUpdate, GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::compositor::OutputUpdate;
use ironrdp_egfx::pdu::{
    Avc420BitmapStream, Avc444BitmapStream, CacheToSurfacePdu, CapabilitiesAdvertisePdu,
    CapabilitiesV8Flags, CapabilitiesV10Flags, CapabilitiesV81Flags, CapabilitiesV103Flags,
    CapabilitiesV104Flags, CapabilitiesV107Flags, CapabilitySet, Codec1Type, CreateSurfacePdu,
    Encoding, FrameAcknowledgePdu, GfxPdu, MapSurfaceToOutputPdu, MapSurfaceToScaledOutputPdu,
    PixelFormat, QueueDepth, ResetGraphicsPdu, SolidFillPdu, SurfaceToSurfacePdu,
    WireToSurface1Pdu, WireToSurface2Pdu, avc_to_annex_b, is_avc_format,
};
use ironrdp_graphics::clearcodec::ClearCodecDecoder;
use ironrdp_graphics::progressive::{ProgressiveDecoder, TILE_DIM, TileExecutor, TileJob};
use ironrdp_graphics::rdp6::BitmapStreamDecoder;
use ironrdp_graphics::rectangle_processing::Region as RfxRegion;
use ironrdp_graphics::rfx::{
    self, MessageDecoder as RfxMessageDecoder, TileDecoder as RfxTileDecoder,
};
use ironrdp_graphics::zgfx;
use ironrdp_pdu::PduResult;
use ironrdp_pdu::geometry::{ExclusiveRectangle, InclusiveRectangle};
use ironrdp_pdu::{decode_cursor, decode_err, pdu_other_err};
use metrics::{Counter, Histogram, counter, histogram};
use molcajete_protocol::egfx_stream::{Avc444Version, Avc444View, EgfxOp, Rect16, encode_op};
use rayon::prelude::*;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tracing::{debug, info, trace, warn};

use crate::display::encode::{Region, ZstdEncoder};
use crate::display::{Display, Rect as ScreenRect};
use crate::share::{Frame as SharedFrame, Setup, Shared};
use crate::video::PipelineDecoder;

/// Codecs of the pipeline, as metric labels and indexes into the counts.
const CODECS: [&str; 8] = [
    "avc420",
    "avc444",
    "progressive",
    "remotefx",
    "clearcodec",
    "planar",
    "uncompressed",
    "alpha",
];
const AVC420: usize = 0;
const AVC444: usize = 1;
const PROGRESSIVE: usize = 2;
const REMOTEFX: usize = 3;
const CLEARCODEC: usize = 4;
const PLANAR: usize = 5;
const UNCOMPRESSED: usize = 6;
const ALPHA: usize = 7;

/// Minimum number of tiles in a RemoteFX Progressive REGION before decoding
/// moves from the `rdp-gfx` thread onto the shared pool.
pub(crate) const PROGRESSIVE_PARALLEL_THRESHOLD: usize = 16;

/// Runs RemoteFX Progressive tile jobs on the shared rayon pool once a REGION
/// reaches [`Self::threshold`] tiles; smaller regions run inline on `rdp-gfx`.
pub(crate) struct PoolTileExecutor {
    pub(crate) pool: Arc<rayon::ThreadPool>,
    pub(crate) threshold: usize,
}

impl TileExecutor for PoolTileExecutor {
    fn run(&self, jobs: &mut [TileJob<'_>]) {
        if jobs.len() < self.threshold {
            for job in jobs {
                job.run();
            }
            return;
        }
        self.pool.install(|| {
            jobs.par_iter_mut().for_each(TileJob::run);
        });
    }
}

fn progressive_tile_executor() -> Option<Box<dyn TileExecutor>> {
    crate::display::shared_pool().map(|pool| {
        Box::new(PoolTileExecutor {
            pool,
            threshold: PROGRESSIVE_PARALLEL_THRESHOLD,
        }) as Box<dyn TileExecutor>
    })
}

fn new_progressive_decoder() -> ProgressiveDecoder {
    match progressive_tile_executor() {
        Some(executor) => ProgressiveDecoder::with_executor(executor),
        None => ProgressiveDecoder::new(),
    }
}

/// Upper bound matching `ironrdp_egfx::compositor` materializable output size.
const MAX_OUTPUT_DIM: u32 = 32_766;
/// Matches `ironrdp_egfx::client::MAX_RFX_CLIPPING_WORK`.
const MAX_RFX_CLIPPING_WORK: usize = 1 << 20;
const MAX_DECOMPRESSED_BUFFER_CAPACITY: usize = 64 * 1024;

fn codec_index(codec: Codec1Type) -> usize {
    match codec {
        Codec1Type::Avc420 => AVC420,
        Codec1Type::Avc444 | Codec1Type::Avc444v2 => AVC444,
        Codec1Type::RemoteFx => REMOTEFX,
        Codec1Type::ClearCodec => CLEARCODEC,
        Codec1Type::Planar => PLANAR,
        Codec1Type::Uncompressed => UNCOMPRESSED,
        Codec1Type::Alpha => ALPHA,
    }
}

/// The protocol version of a capability set, as it is written.
fn version(capabilities: &CapabilitySet) -> &'static str {
    match capabilities {
        CapabilitySet::V8 { .. } => "8",
        CapabilitySet::V8_1 { .. } => "8.1",
        CapabilitySet::V10 { .. } => "10",
        CapabilitySet::V10_1 => "10.1",
        CapabilitySet::V10_2 { .. } => "10.2",
        CapabilitySet::V10_3 { .. } => "10.3",
        CapabilitySet::V10_4 { .. } => "10.4",
        CapabilitySet::V10_5 { .. } => "10.5",
        CapabilitySet::V10_6 { .. } | CapabilitySet::V10_6Err { .. } => "10.6",
        CapabilitySet::V10_7 { .. } => "10.7",
        CapabilitySet::V12_1 { .. } => "12.1",
        CapabilitySet::V12_2 { .. } => "12.2",
    }
}

/// Full capability list advertised when EGFX passthrough is offered (matches
/// `GraphicsPipelineHandler::capabilities()` default).
fn default_passthrough_capabilities() -> Vec<CapabilitySet> {
    vec![
        CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_6 {
            flags: CapabilitiesV104Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_5 {
            flags: CapabilitiesV104Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_4 {
            flags: CapabilitiesV104Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_3 {
            flags: CapabilitiesV103Flags::empty(),
        },
        CapabilitySet::V10_2 {
            flags: CapabilitiesV10Flags::SMALL_CACHE,
        },
        CapabilitySet::V10_1,
        CapabilitySet::V10 {
            flags: CapabilitiesV10Flags::SMALL_CACHE,
        },
        CapabilitySet::V8_1 {
            flags: CapabilitiesV81Flags::AVC420_ENABLED | CapabilitiesV81Flags::SMALL_CACHE,
        },
        CapabilitySet::V8 {
            flags: CapabilitiesV8Flags::SMALL_CACHE,
        },
    ]
}

/// `(avc420, avc444)` support flags implied by a confirmed capability set.
fn cap_avc_support(cap: &CapabilitySet) -> (bool, bool) {
    match cap {
        CapabilitySet::V8 { .. } => (false, false),
        CapabilitySet::V8_1 { flags } => {
            (flags.contains(CapabilitiesV81Flags::AVC420_ENABLED), false)
        }
        CapabilitySet::V10 { flags } | CapabilitySet::V10_2 { flags } => {
            let enabled = !flags.contains(CapabilitiesV10Flags::AVC_DISABLED);
            (enabled, enabled)
        }
        CapabilitySet::V10_1 => (true, true),
        CapabilitySet::V10_3 { flags } => {
            let enabled = !flags.contains(CapabilitiesV103Flags::AVC_DISABLED);
            (enabled, enabled)
        }
        CapabilitySet::V10_4 { flags }
        | CapabilitySet::V10_5 { flags }
        | CapabilitySet::V10_6 { flags }
        | CapabilitySet::V10_6Err { flags } => {
            let enabled = !flags.contains(CapabilitiesV104Flags::AVC_DISABLED);
            (enabled, enabled)
        }
        CapabilitySet::V10_7 { flags } => {
            let enabled = !flags.contains(CapabilitiesV107Flags::AVC_DISABLED);
            (enabled, enabled)
        }
        CapabilitySet::V12_1 { .. } | CapabilitySet::V12_2 { .. } => (true, true),
    }
}

fn supports_protocol_reset(cap: &CapabilitySet) -> bool {
    matches!(
        cap,
        CapabilitySet::V10_3 { .. }
            | CapabilitySet::V10_4 { .. }
            | CapabilitySet::V10_5 { .. }
            | CapabilitySet::V10_6 { .. }
            | CapabilitySet::V10_6Err { .. }
            | CapabilitySet::V10_7 { .. }
            | CapabilitySet::V12_1 { .. }
            | CapabilitySet::V12_2 { .. }
    )
}

/// What the handler has seen since the channel last looked.
#[derive(Default)]
struct Tally {
    /// Frames the server ended.
    frames: u32,
    /// Decoded/relayed pixels per codec, over the whole session.
    pixels: [u64; CODECS.len()],
}

/// Counts pixels and completed frames into shared Prometheus metrics + tally.
struct PipelineMetrics {
    tally: Arc<Mutex<Tally>>,
    pixels: [Counter; CODECS.len()],
    frames: Counter,
    decode: Histogram,
    total_frames: u64,
    total_time: Duration,
    longest: Duration,
}

impl PipelineMetrics {
    fn new(tally: Arc<Mutex<Tally>>) -> Self {
        Self {
            tally,
            pixels: CODECS
                .map(|codec| counter!("molcajeted_rdp_gfx_pixels_total", "codec" => codec)),
            frames: counter!("molcajeted_rdp_gfx_frames_total"),
            decode: histogram!("molcajeted_rdp_gfx_frame_decode_seconds"),
            total_frames: 0,
            total_time: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    fn tally(&self) -> std::sync::MutexGuard<'_, Tally> {
        self.tally.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add_pixels(&self, codec_idx: usize, pixels: u64) {
        self.pixels[codec_idx].increment(pixels);
        self.tally().pixels[codec_idx] += pixels;
    }

    fn record_frames(&mut self, ended: u32, frame_time: Duration) {
        if ended == 0 {
            return;
        }
        let each = frame_time / ended;
        for _ in 0..ended {
            self.decode.record(each);
        }
        self.frames.increment(u64::from(ended));
        self.total_frames += u64::from(ended);
        self.total_time += each * ended;
        self.longest = self.longest.max(each);
    }
}

/// The client's handler for [`GraphicsPipelineClient`]. Pixels are not its
/// business (the client composes them and the channel takes the result); it
/// counts.
struct PipelineEvents {
    tally: Arc<Mutex<Tally>>,
    pixels: [Counter; CODECS.len()],
    /// The updates that follow are the tiles of a progressive RemoteFX
    /// command, which the client reports as uncompressed. An uncompressed
    /// command right behind a progressive one in the same frame is counted
    /// as progressive too; the client gives no way to tell them apart.
    progressive: bool,
}

impl PipelineEvents {
    fn tally(&self) -> std::sync::MutexGuard<'_, Tally> {
        self.tally.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GraphicsPipelineHandler for PipelineEvents {
    fn on_bitmap_updated(&mut self, update: &BitmapUpdate) {
        let mut codec = codec_index(update.codec_id);
        if codec != UNCOMPRESSED {
            self.progressive = false;
        } else if self.progressive {
            codec = PROGRESSIVE;
        }
        let pixels = u64::from(update.width) * u64::from(update.height);
        self.pixels[codec].increment(pixels);
        self.tally().pixels[codec] += pixels;
    }

    fn on_wire_to_surface2(&mut self, _pdu: &WireToSurface2Pdu) {
        self.progressive = true;
    }

    fn on_solid_fill(&mut self, _pdu: &SolidFillPdu) {
        self.progressive = false;
    }

    fn on_surface_to_surface(&mut self, _pdu: &SurfaceToSurfacePdu) {
        self.progressive = false;
    }

    fn on_cache_to_surface(&mut self, _pdu: &CacheToSurfacePdu) {
        self.progressive = false;
    }

    fn on_frame_complete(&mut self, _frame_id: u32) {
        self.progressive = false;
        self.tally().frames += 1;
    }
}

/// Frames the server-decode pipeline completed: what changed on the output, in order.
pub struct Frames {
    /// The server set a new output size (`ResetGraphics`).
    pub resized: Option<(u16, u16)>,
    updates: Vec<OutputUpdate>,
}

impl Frames {
    /// Writes the changed regions into the display. They are in output
    /// coordinates (the surface's position on the output is already
    /// applied) and RGBA, top row first.
    pub fn draw(&self, display: &mut Display) {
        if tracing::enabled!(tracing::Level::DEBUG) {
            self.trace_difference(display);
        }
        for update in &self.updates {
            let region = &update.region;
            display.put(
                u32::from(region.left),
                u32::from(region.top),
                u32::from(region.right.saturating_sub(region.left)),
                u32::from(region.bottom.saturating_sub(region.top)),
                &update.data,
            );
        }
    }

    /// Logs how much these frames change of what the display holds: a
    /// server that sends a picture it sent before shows as a frame that
    /// changes nothing.
    fn trace_difference(&self, display: &Display) {
        let (mut pixels, mut sampled, mut changed, mut sum) = (0u64, 0u64, 0u64, 0u64);
        for update in &self.updates {
            let region = &update.region;
            let (w, h) = (
                u32::from(region.right.saturating_sub(region.left)),
                u32::from(region.bottom.saturating_sub(region.top)),
            );
            let (s, c, d) = display.difference(
                u32::from(region.left),
                u32::from(region.top),
                w,
                h,
                &update.data,
                4,
            );
            pixels += u64::from(w) * u64::from(h);
            sampled += s;
            changed += c;
            sum += d;
        }
        debug!(
            regions = self.updates.len(),
            pixels,
            changed_share = changed as f64 / sampled.max(1) as f64,
            mean_diff = sum as f64 / sampled.max(1) as f64,
            "pipeline frame content"
        );
    }
}

/// One completed frame in H.264 passthrough mode.
pub struct PassthroughFrame {
    /// New desktop size if `ResetGraphics` occurred before this frame ended.
    pub resized: Option<(u16, u16)>,
    /// Framed `molcajete_protocol::egfx_stream` records ending with `EgfxOp::Commit`.
    pub ops: Vec<u8>,
    /// Server frame id from `EndFrame`.
    pub frame_id: u32,
}

/// Mode transitions observed by [`Pipeline`] that `active.rs` acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassthroughTransition {
    /// Capabilities (initial or after a protocol reset) confirmed AVC passthrough.
    Active,
    /// Channel entered or fell back to server-side `GraphicsPipelineClient` decode.
    ServerDecode {
        /// Whether the session should ask the RDP server for a full redraw
        /// (needed when falling back on pre-V10.3 capabilities without an
        /// in-channel protocol reset).
        needs_redraw: bool,
    },
    /// A return to passthrough was asked for and is under way: the channel
    /// advertised its capabilities again, and `Active` follows the server's
    /// confirmation.
    Returning,
    /// A return to passthrough was asked for while the channel was still
    /// negotiating or waiting for a confirmation: ask again later.
    Busy,
    /// A return to passthrough was asked for and the channel cannot make it:
    /// the negotiated capabilities carry no H.264 or no in-channel reset.
    Unavailable,
}

#[derive(Clone, Copy)]
enum SurfaceMapping {
    Output {
        origin_x: u32,
        origin_y: u32,
    },
    ScaledOutput {
        origin_x: u32,
        origin_y: u32,
        target_width: u32,
        target_height: u32,
    },
}

struct PassthroughSurface {
    width: u16,
    height: u16,
    pixel_format: PixelFormat,
    mapping: Option<SurfaceMapping>,
}

struct ServerDecodeState {
    client: GraphicsPipelineClient,
    /// Name of the H.264 decoder, if any.
    decoder_name: Option<&'static str>,
    /// Waiting for `CapabilitiesConfirm` after an in-channel protocol reset
    /// switched from passthrough to server decode.
    awaiting_reset_confirm: bool,
}

struct PassthroughState {
    negotiated_caps: CapabilitySet,
    resetting: bool,
    last_output_size: Option<(u32, u32)>,
    surfaces: BTreeMap<u16, PassthroughSurface>,
    total_frames_decoded: u32,
    pending_ops: Vec<u8>,
    pending_resize: Option<(u16, u16)>,
    completed_frames: Vec<PassthroughFrame>,
    pending_acks: Vec<DvcMessage>,
    dropped_updates: u64,
    // Non-H.264 decoders for mixed EGFX frames.
    clearcodec: Option<ClearCodecDecoder>,
    planar: BitmapStreamDecoder,
    progressive: ProgressiveDecoder,
    rfx_msg: RfxMessageDecoder,
    rfx_tile: RfxTileDecoder,
    zstd: Option<ZstdEncoder>,
    /// Decodes the same messages on the side for the users who joined the
    /// connection, while the owner's client keeps getting the server's own
    /// stream.
    sidecar: Option<SidecarHandle>,
}

impl PassthroughState {
    fn new(negotiated_caps: CapabilitySet) -> Self {
        Self {
            negotiated_caps,
            resetting: false,
            last_output_size: None,
            surfaces: BTreeMap::new(),
            total_frames_decoded: 0,
            pending_ops: Vec::new(),
            pending_resize: None,
            completed_frames: Vec::new(),
            pending_acks: Vec::new(),
            dropped_updates: 0,
            clearcodec: None,
            planar: BitmapStreamDecoder::default(),
            progressive: new_progressive_decoder(),
            rfx_msg: RfxMessageDecoder::new(),
            rfx_tile: RfxTileDecoder::new(),
            zstd: ZstdEncoder::new().ok(),
            sidecar: None,
        }
    }

    fn push_op(&mut self, op: &EgfxOp) {
        encode_op(&mut self.pending_ops, op);
    }

    fn emit_bitmap_zstd(&mut self, surface_id: u16, rect: Rect16, rgba: &[u8]) {
        emit_zstd_op(
            &mut self.zstd,
            &mut self.pending_ops,
            &mut self.dropped_updates,
            surface_id,
            rect,
            rgba,
        );
    }

    fn drop_update(
        &mut self,
        codec: impl std::fmt::Debug,
        surface_id: u16,
        err: &dyn std::fmt::Debug,
    ) {
        self.dropped_updates = self.dropped_updates.saturating_add(1);
        if self.dropped_updates == 1 || self.dropped_updates.is_multiple_of(64) {
            warn!(
                ?err,
                ?codec,
                surface_id,
                dropped_total = self.dropped_updates,
                "dropping undecodable non-H.264 EGFX command in passthrough"
            );
        }
    }

    fn handle_pdu(
        &mut self,
        pdu: GfxPdu,
        metrics: &mut PipelineMetrics,
        transition: &mut Option<PassthroughTransition>,
    ) -> PduResult<u32> {
        if self.resetting {
            if let GfxPdu::CapabilitiesConfirm(confirm) = pdu {
                if let Ok(Some(cap)) = confirm.0.parsed() {
                    let (avc420, avc444) = cap_avc_support(&cap);
                    self.negotiated_caps = cap;
                    self.resetting = false;
                    debug!(
                        version = version(&self.negotiated_caps),
                        avc420, avc444, "EGFX passthrough protocol reset confirmed"
                    );
                    *transition = Some(PassthroughTransition::Active);
                } else {
                    return Err(pdu_other_err!(
                        "invalid CapabilitiesConfirm after passthrough reset"
                    ));
                }
            }
            return Ok(0);
        }

        match pdu {
            GfxPdu::CapabilitiesConfirm(confirm) => {
                if let Ok(Some(cap)) = confirm.0.parsed() {
                    self.negotiated_caps = cap;
                }
                Ok(0)
            }
            GfxPdu::ResetGraphics(reset) => {
                if reset.width == 0
                    || reset.height == 0
                    || reset.width > MAX_OUTPUT_DIM
                    || reset.height > MAX_OUTPUT_DIM
                {
                    return Err(pdu_other_err!(
                        "reset graphics output dimensions exceed limits"
                    ));
                }
                self.surfaces.clear();
                self.pending_ops.clear();
                let (w, h) = (reset.width as u16, reset.height as u16);
                self.last_output_size = Some((reset.width, reset.height));
                self.pending_resize = Some((w, h));
                self.push_op(&EgfxOp::ResetGraphics {
                    width: w,
                    height: h,
                });
                Ok(0)
            }
            GfxPdu::CreateSurface(c) => {
                if c.width > 0 && c.height > 0 {
                    self.surfaces.insert(
                        c.surface_id,
                        PassthroughSurface {
                            width: c.width,
                            height: c.height,
                            pixel_format: c.pixel_format,
                            mapping: None,
                        },
                    );
                    self.push_op(&EgfxOp::CreateSurface {
                        surface_id: c.surface_id,
                        width: c.width,
                        height: c.height,
                    });
                }
                Ok(0)
            }
            GfxPdu::DeleteSurface(d) => {
                self.progressive.delete_surface(d.surface_id);
                if self.surfaces.remove(&d.surface_id).is_some() {
                    self.push_op(&EgfxOp::DeleteSurface {
                        surface_id: d.surface_id,
                    });
                }
                Ok(0)
            }
            GfxPdu::MapSurfaceToOutput(m) => {
                if let Some(surface) = self.surfaces.get_mut(&m.surface_id) {
                    surface.mapping = Some(SurfaceMapping::Output {
                        origin_x: m.output_origin_x,
                        origin_y: m.output_origin_y,
                    });
                }
                if let (Ok(ox), Ok(oy)) = (
                    u16::try_from(m.output_origin_x),
                    u16::try_from(m.output_origin_y),
                ) {
                    self.push_op(&EgfxOp::MapSurface {
                        surface_id: m.surface_id,
                        origin_x: ox,
                        origin_y: oy,
                        target_width: 0,
                        target_height: 0,
                    });
                }
                Ok(0)
            }
            GfxPdu::MapSurfaceToScaledOutput(m) => {
                if let Some(surface) = self.surfaces.get_mut(&m.surface_id) {
                    surface.mapping = Some(SurfaceMapping::ScaledOutput {
                        origin_x: m.output_origin_x,
                        origin_y: m.output_origin_y,
                        target_width: m.target_width,
                        target_height: m.target_height,
                    });
                }
                if let (Ok(ox), Ok(oy), Ok(tw), Ok(th)) = (
                    u16::try_from(m.output_origin_x),
                    u16::try_from(m.output_origin_y),
                    u16::try_from(m.target_width),
                    u16::try_from(m.target_height),
                ) {
                    self.push_op(&EgfxOp::MapSurface {
                        surface_id: m.surface_id,
                        origin_x: ox,
                        origin_y: oy,
                        target_width: tw,
                        target_height: th,
                    });
                }
                Ok(0)
            }
            GfxPdu::StartFrame(_) => {
                self.progressive.begin_frame();
                Ok(0)
            }
            GfxPdu::DeleteEncodingContext(d) => {
                self.progressive
                    .delete_context(d.surface_id, d.codec_context_id);
                Ok(0)
            }
            GfxPdu::SolidFill(fill) => {
                let rects: Vec<Rect16> = fill.rectangles.iter().map(rect16_from_ex).collect();
                self.push_op(&EgfxOp::SolidFill {
                    surface_id: fill.surface_id,
                    rgba: [
                        fill.fill_pixel.r,
                        fill.fill_pixel.g,
                        fill.fill_pixel.b,
                        0xFF,
                    ],
                    rects,
                });
                Ok(0)
            }
            GfxPdu::SurfaceToSurface(s) => {
                let dst_points = s.destination_points.iter().map(|p| (p.x, p.y)).collect();
                self.push_op(&EgfxOp::SurfaceToSurface {
                    src_surface_id: s.source_surface_id,
                    dst_surface_id: s.destination_surface_id,
                    src_rect: rect16_from_ex(&s.source_rectangle),
                    dst_points,
                });
                Ok(0)
            }
            GfxPdu::SurfaceToCache(c) => {
                self.push_op(&EgfxOp::SurfaceToCache {
                    surface_id: c.surface_id,
                    cache_slot: c.cache_slot,
                    src_rect: rect16_from_ex(&c.source_rectangle),
                });
                Ok(0)
            }
            GfxPdu::CacheToSurface(c) => {
                let dst_points = c.destination_points.iter().map(|p| (p.x, p.y)).collect();
                self.push_op(&EgfxOp::CacheToSurface {
                    cache_slot: c.cache_slot,
                    surface_id: c.surface_id,
                    dst_points,
                });
                Ok(0)
            }
            GfxPdu::EvictCacheEntry(e) => {
                self.push_op(&EgfxOp::EvictCache {
                    cache_slot: e.cache_slot,
                });
                Ok(0)
            }
            GfxPdu::WireToSurface1(wire) => {
                self.handle_wire_to_surface1(wire, metrics)?;
                Ok(0)
            }
            GfxPdu::WireToSurface2(wire) => {
                self.handle_wire_to_surface2(wire, metrics)?;
                Ok(0)
            }
            GfxPdu::EndFrame(end) => {
                self.progressive.end_frame();
                self.total_frames_decoded = self.total_frames_decoded.wrapping_add(1);
                metrics.tally().frames += 1;
                self.push_op(&EgfxOp::Commit);
                self.completed_frames.push(PassthroughFrame {
                    resized: self.pending_resize.take(),
                    ops: std::mem::take(&mut self.pending_ops),
                    frame_id: end.frame_id,
                });
                let ack = GfxPdu::FrameAcknowledge(FrameAcknowledgePdu {
                    queue_depth: QueueDepth::Unavailable,
                    frame_id: end.frame_id,
                    total_frames_decoded: self.total_frames_decoded,
                });
                self.pending_acks.push(Box::new(ack) as DvcMessage);
                Ok(1)
            }
            _ => Ok(0),
        }
    }

    fn handle_wire_to_surface1(
        &mut self,
        pdu: WireToSurface1Pdu,
        metrics: &PipelineMetrics,
    ) -> PduResult<()> {
        if !self.surfaces.contains_key(&pdu.surface_id) {
            return Err(pdu_other_err!("unknown surface in WireToSurface1"));
        }
        let rect = &pdu.destination_rectangle;
        if rect.left > rect.right || rect.top > rect.bottom {
            return Err(pdu_other_err!("invalid destination rectangle ordering"));
        }
        match pdu.codec_id {
            Codec1Type::Avc420 => {
                let mut cursor = ReadCursor::new(&pdu.bitmap_data);
                let stream = Avc420BitmapStream::decode(&mut cursor).map_err(|e| decode_err!(e))?;
                let mut rects: Vec<Rect16> = stream
                    .rectangles
                    .iter()
                    .filter(|r| r.left < r.right && r.top < r.bottom)
                    .map(rect16_from_ex)
                    .collect();
                if rects.is_empty() && rect.left < rect.right && rect.top < rect.bottom {
                    rects.push(rect16_from_ex(rect));
                }
                let pixels: u64 = rects.iter().map(rect_pixels).sum();
                metrics.add_pixels(AVC420, pixels);
                let data = ensure_annex_b(stream.data);
                let key = is_keyframe_annex_b(&data);
                self.push_op(&EgfxOp::Avc420 {
                    surface_id: pdu.surface_id,
                    key,
                    rects,
                    data,
                });
            }
            Codec1Type::Avc444 | Codec1Type::Avc444v2 => {
                let mut cursor = ReadCursor::new(&pdu.bitmap_data);
                let stream = Avc444BitmapStream::decode(&mut cursor).map_err(|e| decode_err!(e))?;
                let version = if pdu.codec_id == Codec1Type::Avc444 {
                    Avc444Version::V1
                } else {
                    Avc444Version::V2
                };
                let (main, auxiliary) = match stream.encoding {
                    Encoding::LUMA => (Some(&stream.stream1), None),
                    Encoding::CHROMA => (None, Some(&stream.stream1)),
                    _ => (Some(&stream.stream1), stream.stream2.as_ref()),
                };
                let mut pixels = 0u64;
                if let Some(sub) = main {
                    let rects = valid_rects(&sub.rectangles);
                    pixels += rects.iter().map(rect_pixels).sum::<u64>();
                    let data = ensure_annex_b(sub.data);
                    let key = is_keyframe_annex_b(&data);
                    self.push_op(&EgfxOp::Avc444 {
                        surface_id: pdu.surface_id,
                        version,
                        view: Avc444View::Main,
                        key,
                        rects,
                        data,
                    });
                }
                if let Some(sub) = auxiliary {
                    let rects = valid_rects(&sub.rectangles);
                    if main.is_none() {
                        pixels += rects.iter().map(rect_pixels).sum::<u64>();
                    }
                    let data = ensure_annex_b(sub.data);
                    let key = is_keyframe_annex_b(&data);
                    self.push_op(&EgfxOp::Avc444 {
                        surface_id: pdu.surface_id,
                        version,
                        view: Avc444View::Aux,
                        key,
                        rects,
                        data,
                    });
                }
                metrics.add_pixels(AVC444, pixels);
            }
            Codec1Type::Uncompressed => {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                let needed = usize::from(w) * usize::from(h) * 4;
                if pdu.bitmap_data.len() < needed {
                    self.drop_update(
                        pdu.codec_id,
                        pdu.surface_id,
                        &"truncated uncompressed bitmap",
                    );
                    return Ok(());
                }
                let rgba = convert_bgra_opaque_to_rgba(&pdu.bitmap_data[..needed]);
                metrics.add_pixels(UNCOMPRESSED, u64::from(w) * u64::from(h));
                self.emit_bitmap_zstd(pdu.surface_id, rect16_from_ex(rect), &rgba);
            }
            Codec1Type::ClearCodec => {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                match self
                    .clearcodec
                    .get_or_insert_with(ClearCodecDecoder::new)
                    .decode(&pdu.bitmap_data, w, h)
                {
                    Ok(bgra) => {
                        let rgba = convert_bgra_opaque_to_rgba(&bgra);
                        metrics.add_pixels(CLEARCODEC, u64::from(w) * u64::from(h));
                        self.emit_bitmap_zstd(pdu.surface_id, rect16_from_ex(rect), &rgba);
                    }
                    Err(err) => self.drop_update(pdu.codec_id, pdu.surface_id, &err),
                }
            }
            Codec1Type::Planar => {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                let mut rgb24 = Vec::new();
                match self.planar.decode_bitmap_stream_to_rgb24(
                    &pdu.bitmap_data,
                    &mut rgb24,
                    usize::from(w),
                    usize::from(h),
                ) {
                    Ok(()) => {
                        let rgba = convert_rgb24_to_rgba(&rgb24);
                        metrics.add_pixels(PLANAR, u64::from(w) * u64::from(h));
                        self.emit_bitmap_zstd(pdu.surface_id, rect16_from_ex(rect), &rgba);
                    }
                    Err(err) => self.drop_update(pdu.codec_id, pdu.surface_id, &err),
                }
            }
            Codec1Type::RemoteFx => {
                if let Err(err) =
                    self.decode_remotefx(pdu.surface_id, rect, &pdu.bitmap_data, metrics)
                {
                    self.drop_update(pdu.codec_id, pdu.surface_id, &err);
                }
            }
            Codec1Type::Alpha => {
                trace!(
                    surface_id = pdu.surface_id,
                    "ignoring Alpha command in passthrough"
                );
            }
        }
        Ok(())
    }

    fn decode_remotefx(
        &mut self,
        surface_id: u16,
        dest_rect: &ExclusiveRectangle,
        bitmap_data: &[u8],
        metrics: &PipelineMetrics,
    ) -> anyhow::Result<()> {
        let message = self.rfx_msg.parse(bitmap_data)?;
        let (surface_w, surface_h) = self
            .surfaces
            .get(&surface_id)
            .map(|s| (s.width, s.height))
            .unwrap_or((dest_rect.right, dest_rect.bottom));
        let bound_right = u32::from(dest_rect.right.min(surface_w));
        let bound_bottom = u32::from(dest_rect.bottom.min(surface_h));
        let clip = |left: u32, top: u32, width: u32, height: u32| {
            let right = left.saturating_add(width).min(bound_right);
            let bottom = top.saturating_add(height).min(bound_bottom);
            (left < right && top < bottom).then(|| InclusiveRectangle {
                left: left as u16,
                top: top as u16,
                right: (right - 1) as u16,
                bottom: (bottom - 1) as u16,
            })
        };
        let origin_x = u32::from(dest_rect.left);
        let origin_y = u32::from(dest_rect.top);
        let mut work = 0usize;
        let mut charge = |units: usize| -> anyhow::Result<()> {
            work = work.saturating_add(units);
            anyhow::ensure!(
                work <= MAX_RFX_CLIPPING_WORK,
                "RemoteFX region clipping overflow"
            );
            Ok(())
        };
        let mut regions = Vec::with_capacity(message.frames.len());
        for frame in &message.frames {
            let mut region = RfxRegion::new();
            let rectangles: Vec<InclusiveRectangle> = if frame.rectangles.is_empty() {
                clip(origin_x, origin_y, u32::MAX, u32::MAX)
                    .into_iter()
                    .collect()
            } else {
                frame
                    .rectangles
                    .iter()
                    .filter_map(|r| {
                        clip(
                            origin_x + u32::from(r.x),
                            origin_y + u32::from(r.y),
                            u32::from(r.width),
                            u32::from(r.height),
                        )
                    })
                    .collect()
            };
            for rectangle in rectangles {
                charge(region.rectangles.len().saturating_add(1))?;
                region.union_rectangle(rectangle);
            }
            charge(
                frame
                    .tile_set
                    .tiles
                    .len()
                    .saturating_mul(region.rectangles.len().max(1)),
            )?;
            regions.push(region);
        }

        let tile_size = u32::from(rfx::TILE_SIZE);
        for (frame, region) in message.frames.iter().zip(&regions) {
            let tile_set = &frame.tile_set;
            let mut seen = std::collections::BTreeSet::new();
            for tile in tile_set.tiles.iter().rev() {
                if !seen.insert((tile.x, tile.y)) {
                    continue;
                }
                let tile_left = origin_x + u32::from(tile.x) * tile_size;
                let tile_top = origin_y + u32::from(tile.y) * tile_size;
                let Some(tile_rect) = clip(tile_left, tile_top, tile_size, tile_size) else {
                    continue;
                };
                let visible = region.intersect_rectangle(&tile_rect).rectangles;
                if visible.is_empty() {
                    continue;
                }
                let pixels =
                    self.rfx_tile
                        .decode(tile, &tile_set.quants, tile_set.entropy_algorithm)?;
                for rectangle in visible {
                    let dst = Rect16 {
                        left: rectangle.left,
                        top: rectangle.top,
                        right: rectangle.right + 1,
                        bottom: rectangle.bottom + 1,
                    };
                    let local = ExclusiveRectangle {
                        left: (u32::from(dst.left) - tile_left) as u16,
                        top: (u32::from(dst.top) - tile_top) as u16,
                        right: (u32::from(dst.right) - tile_left) as u16,
                        bottom: (u32::from(dst.bottom) - tile_top) as u16,
                    };
                    let rgba = copy_rgba_region(pixels, tile_size, &local);
                    metrics.add_pixels(REMOTEFX, rect_pixels(&dst));
                    emit_zstd_op(
                        &mut self.zstd,
                        &mut self.pending_ops,
                        &mut self.dropped_updates,
                        surface_id,
                        dst,
                        &rgba,
                    );
                }
            }
        }
        Ok(())
    }

    fn handle_wire_to_surface2(
        &mut self,
        pdu: WireToSurface2Pdu,
        metrics: &PipelineMetrics,
    ) -> PduResult<()> {
        let Some(surface) = self.surfaces.get(&pdu.surface_id) else {
            return Err(pdu_other_err!("unknown surface in WireToSurface2"));
        };
        let (surface_width, surface_height) = (surface.width, surface.height);
        let tiles = match self.progressive.decode_bitmap(
            pdu.surface_id,
            pdu.codec_context_id,
            surface_width,
            surface_height,
            &pdu.bitmap_data,
        ) {
            Ok(tiles) => tiles,
            Err(err) => {
                self.drop_update(pdu.codec_id, pdu.surface_id, &err);
                return Ok(());
            }
        };
        for tile in tiles {
            let tile_left = tile.x_idx.saturating_mul(TILE_DIM);
            let tile_top = tile.y_idx.saturating_mul(TILE_DIM);
            let tile_width = surface_width.saturating_sub(tile_left).min(TILE_DIM);
            let tile_height = surface_height.saturating_sub(tile_top).min(TILE_DIM);
            if tile_width == 0 || tile_height == 0 {
                continue;
            }
            for dst_ex in tile.update_rectangles {
                let dst = rect16_from_ex(&dst_ex);
                if dst.left >= dst.right || dst.top >= dst.bottom {
                    continue;
                }
                let local = ExclusiveRectangle {
                    left: dst_ex.left - tile_left,
                    top: dst_ex.top - tile_top,
                    right: dst_ex.right - tile_left,
                    bottom: dst_ex.bottom - tile_top,
                };
                let data = copy_rgba_region(&tile.pixels, u32::from(TILE_DIM), &local);
                metrics.add_pixels(PROGRESSIVE, rect_pixels(&dst));
                self.emit_bitmap_zstd(pdu.surface_id, dst, &data);
            }
        }
        Ok(())
    }

    fn prepare_protocol_reset(&mut self) -> Option<Vec<DvcMessage>> {
        if self.resetting || !supports_protocol_reset(&self.negotiated_caps) {
            return None;
        }
        let advertise = GfxPdu::CapabilitiesAdvertise(CapabilitiesAdvertisePdu::from_typed(
            std::slice::from_ref(&self.negotiated_caps),
        ));
        self.resetting = true;
        self.surfaces.clear();
        self.pending_ops.clear();
        self.pending_resize = None;
        self.completed_frames.clear();
        self.pending_acks.clear();
        self.total_frames_decoded = 0;
        self.clearcodec = None;
        self.planar = BitmapStreamDecoder::default();
        self.progressive.clear();
        // The side decoder starts over with the server's new capabilities
        // as well.
        if let Some(sidecar) = &self.sidecar {
            let _ = sidecar.tx.try_send(SidecarMsg::Reset);
        }
        Some(vec![Box::new(advertise) as DvcMessage])
    }

    /// Hands the decompressed messages of the channel to the side decoder.
    /// Returns `false` when it cannot keep up or failed, in which case it is
    /// gone.
    fn feed_sidecar(&mut self, channel_id: u32, decompressed: &[u8]) -> bool {
        let Some(sidecar) = &self.sidecar else {
            return true;
        };
        let sent = !sidecar.failed.load(Ordering::Acquire)
            && sidecar
                .tx
                .try_send(SidecarMsg::Data {
                    channel_id,
                    decompressed: decompressed.to_vec(),
                })
                .is_ok();
        if !sent {
            warn!("the EGFX side decoder failed or fell behind; dropping it");
            self.sidecar = None;
        }
        sent
    }
}

/// Messages queued for the side decoder before it counts as fallen behind.
const SIDECAR_QUEUE: usize = 128;

enum SidecarMsg {
    /// A channel message after ZGFX decompression.
    Data {
        channel_id: u32,
        decompressed: Vec<u8>,
    },
    /// The channel starts a capability exchange again.
    Reset,
}

/// Keeps no count and no pixels: the pictures a side decoder makes are for
/// the users who joined, and what the channel counts it counts once, in
/// passthrough.
struct SidecarEvents;

impl GraphicsPipelineHandler for SidecarEvents {}

/// A thread that decodes every message of a passthrough channel with a
/// [`GraphicsPipelineClient`] of its own and gives the pictures to the
/// users who joined ([`Shared::publish_screen`]). Its replies go nowhere:
/// the server is answered by passthrough. Dropping the handle ends the
/// thread.
struct SidecarHandle {
    tx: mpsc::SyncSender<SidecarMsg>,
    failed: Arc<AtomicBool>,
}

impl SidecarHandle {
    /// `output_size`: the size of the output the channel has, for a server
    /// that confirms a protocol reset without sending it again.
    fn spawn(
        channel_id: u32,
        decoder: PipelineDecoder,
        share: Arc<Shared>,
        setup: Setup,
        output_size: Option<(u32, u32)>,
    ) -> Option<Self> {
        let mut client =
            GraphicsPipelineClient::new(Box::new(SidecarEvents), Some(decoder.decoder));
        if let Some(executor) = progressive_tile_executor() {
            client = client.with_progressive_tile_executor(executor);
        }
        let _ = client.start(channel_id);
        if let Some((width, height)) = output_size {
            prime_server_decode_reset_graphics(&mut client, channel_id, width, height);
        }
        let (tx, rx) = mpsc::sync_channel(SIDECAR_QUEUE);
        let failed = Arc::new(AtomicBool::new(false));
        let worker = {
            let failed = Arc::clone(&failed);
            let span = tracing::Span::current();
            move || {
                span.in_scope(|| sidecar_worker(client, &rx, &failed, &share, setup, output_size));
            }
        };
        match std::thread::Builder::new()
            .name("rdp-gfx-sidecar".into())
            .spawn(worker)
        {
            Ok(_) => Some(Self { tx, failed }),
            Err(err) => {
                warn!(error = %err, "cannot start the EGFX side decoder's thread");
                None
            }
        }
    }
}

/// The picture the side decoder keeps, as large as the server's output.
#[derive(Default)]
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    /// Takes the size of the output; what was drawn is lost with a new one.
    fn resize(&mut self, (width, height): (u32, u32)) {
        if width == 0 || height == 0 || width > MAX_OUTPUT_DIM || height > MAX_OUTPUT_DIM {
            return;
        }
        if (width, height) != (self.width, self.height) {
            (self.width, self.height) = (width, height);
            self.pixels = vec![0u8; width as usize * height as usize * 4];
        }
    }
}

/// The side decoder's thread.
fn sidecar_worker(
    mut client: GraphicsPipelineClient,
    messages: &mpsc::Receiver<SidecarMsg>,
    failed: &AtomicBool,
    share: &Shared,
    setup: Setup,
    output_size: Option<(u32, u32)>,
) {
    let mut canvas = Canvas::default();
    if let Some(size) = output_size {
        canvas.resize(size);
    }
    let mut dirty: Vec<ScreenRect> = Vec::new();
    let mut awaiting_confirm = true;
    for message in messages {
        let (channel_id, result) = match message {
            SidecarMsg::Reset => {
                // Clears what the client has; nothing is drawn until the
                // server confirms.
                let _ = client.request_protocol_reset();
                awaiting_confirm = true;
                continue;
            }
            SidecarMsg::Data {
                channel_id,
                decompressed,
            } => {
                let result = if awaiting_confirm {
                    forward_after_reset(
                        &mut client,
                        &mut awaiting_confirm,
                        channel_id,
                        &decompressed,
                    )
                } else {
                    client.process(channel_id, &zgfx::wrap_uncompressed(&decompressed))
                };
                (channel_id, result)
            }
        };
        if let Err(err) = result {
            warn!(error = %err, channel_id, "the EGFX side decoder failed");
            failed.store(true, Ordering::Release);
            return;
        }
        if let Some((w, h)) = client.take_output_reset() {
            canvas.resize((u32::from(w), u32::from(h)));
        }
        let updates = client.drain_output();
        if updates.is_empty() || canvas.width == 0 {
            continue;
        }
        let (width, height) = (canvas.width, canvas.height);
        dirty.clear();
        for update in &updates {
            let region = &update.region;
            if region.left >= region.right || region.top >= region.bottom {
                continue;
            }
            let (left, top) = (u32::from(region.left), u32::from(region.top));
            let right = u32::from(region.right).min(width);
            let bottom = u32::from(region.bottom).min(height);
            if left >= right || top >= bottom {
                continue;
            }
            let source_row = usize::from(region.right - region.left) * 4;
            let row = (right - left) as usize * 4;
            for y in top..bottom {
                let from = (y - top) as usize * source_row;
                let to = (y as usize * width as usize + left as usize) * 4;
                if let Some(source) = update.data.get(from..from + row) {
                    canvas.pixels[to..to + row].copy_from_slice(source);
                }
            }
            dirty.push(ScreenRect::new(left, top, right - left, bottom - top));
        }
        if !dirty.is_empty() && share.has_viewers() {
            share.publish_screen(
                setup,
                SharedFrame {
                    width,
                    height,
                    pixels: &canvas.pixels,
                },
                &dirty,
            );
        }
    }
}

/// Hands what follows a protocol reset to `client`: from the server's
/// confirmation on, and the output size it sends before it. A client that
/// is told to start over ignores everything else until then.
fn forward_after_reset(
    client: &mut GraphicsPipelineClient,
    awaiting_confirm: &mut bool,
    channel_id: u32,
    decompressed: &[u8],
) -> PduResult<Vec<DvcMessage>> {
    let mut cursor = ReadCursor::new(decompressed);
    while !cursor.is_empty() {
        let at = cursor.pos();
        let pdu: GfxPdu = decode_cursor(&mut cursor).map_err(|e| decode_err!(e))?;
        match pdu {
            GfxPdu::CapabilitiesConfirm(_) => {
                *awaiting_confirm = false;
                let wrapped = zgfx::wrap_uncompressed(&decompressed[at..]);
                return client.process(channel_id, &wrapped);
            }
            GfxPdu::ResetGraphics(reset)
                if reset.width > 0
                    && reset.height > 0
                    && reset.width <= MAX_OUTPUT_DIM
                    && reset.height <= MAX_OUTPUT_DIM =>
            {
                if let Ok(bytes) = encode_pdus(&[GfxPdu::ResetGraphics(reset)]) {
                    let _ = client.process(channel_id, &zgfx::wrap_uncompressed(&bytes));
                }
            }
            _ => {}
        }
    }
    Ok(Vec::new())
}

enum PipelineMode {
    /// Passthrough offered; waiting for `CapabilitiesConfirm` from server.
    Negotiating,
    Passthrough(Box<PassthroughState>),
    ServerDecode(Box<ServerDecodeState>),
}

/// The pipeline's client with its bookkeeping: what the worker thread runs for
/// every message of the channel.
pub(super) struct Pipeline {
    mode: PipelineMode,
    /// Shared ZGFX decompressor across the whole channel lifetime.
    decompressor: zgfx::Decompressor,
    decompressed: Vec<u8>,
    /// Local H.264 decoder held until `ServerDecode` starts (if needed).
    local_decoder: Option<PipelineDecoder>,
    tally: Arc<Mutex<Tally>>,
    metrics: PipelineMetrics,
    /// The negotiated capabilities were logged.
    announced: bool,
    /// Mode transition waiting to be surfaced in the next `Decoded`.
    pending_transition: Option<PassthroughTransition>,
    /// Time spent on the messages of the frame under way.
    frame_time: Duration,
}

impl Pipeline {
    fn new(decoder: Option<PipelineDecoder>, passthrough: bool) -> Self {
        let tally = Arc::new(Mutex::new(Tally::default()));
        let metrics = PipelineMetrics::new(Arc::clone(&tally));
        if passthrough {
            Self {
                mode: PipelineMode::Negotiating,
                decompressor: zgfx::Decompressor::new(),
                decompressed: Vec::new(),
                local_decoder: decoder,
                tally,
                metrics,
                announced: false,
                pending_transition: None,
                frame_time: Duration::ZERO,
            }
        } else {
            let server_decode = build_server_decode(decoder, &tally, false);
            Self {
                mode: PipelineMode::ServerDecode(Box::new(server_decode)),
                decompressor: zgfx::Decompressor::new(),
                decompressed: Vec::new(),
                local_decoder: None,
                tally,
                metrics,
                announced: false,
                pending_transition: None,
                frame_time: Duration::ZERO,
            }
        }
    }

    fn channel_name(&self) -> &str {
        ironrdp_egfx::CHANNEL_NAME
    }

    #[cfg(test)]
    pub(super) fn new_server_decode_with_executor(executor: Option<Box<dyn TileExecutor>>) -> Self {
        let tally = Arc::new(Mutex::new(Tally::default()));
        let metrics = PipelineMetrics::new(Arc::clone(&tally));
        let events = PipelineEvents {
            tally: Arc::clone(&tally),
            pixels: CODECS
                .map(|codec| counter!("molcajeted_rdp_gfx_pixels_total", "codec" => codec)),
            progressive: false,
        };
        let mut client = GraphicsPipelineClient::new(Box::new(events), None);
        if let Some(executor) = executor {
            client = client.with_progressive_tile_executor(executor);
        }
        Self {
            mode: PipelineMode::ServerDecode(Box::new(ServerDecodeState {
                client,
                decoder_name: None,
                awaiting_reset_confirm: false,
            })),
            decompressor: zgfx::Decompressor::new(),
            decompressed: Vec::new(),
            local_decoder: None,
            tally,
            metrics,
            announced: false,
            pending_transition: None,
            frame_time: Duration::ZERO,
        }
    }

    pub(super) fn start(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        match &mut self.mode {
            PipelineMode::Negotiating => {
                let caps = default_passthrough_capabilities();
                let pdu =
                    GfxPdu::CapabilitiesAdvertise(CapabilitiesAdvertisePdu::from_typed(&caps));
                debug!("Advertising EGFX passthrough capabilities (V10.7..V8)");
                Ok(vec![Box::new(pdu) as DvcMessage])
            }
            PipelineMode::Passthrough(_) => Ok(Vec::new()),
            PipelineMode::ServerDecode(state) => state.client.start(channel_id),
        }
    }

    fn close(&mut self, channel_id: u32) {
        match &mut self.mode {
            PipelineMode::ServerDecode(state) => state.client.close(channel_id),
            PipelineMode::Passthrough(state) => state.sidecar = None,
            PipelineMode::Negotiating => {}
        }
    }

    pub(super) fn process(
        &mut self,
        channel_id: u32,
        payload: &[u8],
    ) -> PduResult<Vec<DvcMessage>> {
        let started = Instant::now();
        self.decompressed.clear();
        self.decompressed
            .shrink_to(MAX_DECOMPRESSED_BUFFER_CAPACITY);
        self.decompressor
            .decompress(payload, &mut self.decompressed)
            .map_err(|e| decode_err!(e))?;

        let replies = match &mut self.mode {
            PipelineMode::Negotiating => self.process_negotiating(channel_id)?,
            PipelineMode::Passthrough(_) => self.process_passthrough(channel_id)?,
            PipelineMode::ServerDecode(_) => self.process_server_decode(channel_id)?,
        };

        self.frame_time += started.elapsed();
        self.announce();
        self.count_frames();
        Ok(replies)
    }

    fn process_negotiating(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        let pdus = decode_all_pdus(&self.decompressed)?;
        let Some(first) = pdus.first() else {
            return Ok(Vec::new());
        };
        let GfxPdu::CapabilitiesConfirm(confirm) = first else {
            // Unexpected PDU before CapabilitiesConfirm; ignore.
            return Ok(Vec::new());
        };
        let parsed = confirm.0.parsed().ok().flatten();
        if let Some(cap) = parsed
            && {
                let (avc420, avc444) = cap_avc_support(&cap);
                avc420 || avc444
            }
        {
            self.mode = PipelineMode::Passthrough(Box::new(PassthroughState::new(cap)));
            self.pending_transition = Some(PassthroughTransition::Active);
            self.announce();
            self.dispatch_passthrough_pdus(pdus.into_iter().skip(1))?;
            Ok(Vec::new())
        } else {
            // Server chose V8 or disabled AVC (or unknown version): hand off to
            // GraphicsPipelineClient on the same decompressed buffer.
            let mut server_decode =
                build_server_decode(self.local_decoder.take(), &self.tally, false);
            let _ = server_decode.client.start(channel_id)?;
            let wrapped = zgfx::wrap_uncompressed(&self.decompressed);
            let replies = server_decode.client.process(channel_id, &wrapped)?;
            self.mode = PipelineMode::ServerDecode(Box::new(server_decode));
            self.pending_transition = Some(PassthroughTransition::ServerDecode {
                needs_redraw: false,
            });
            Ok(replies)
        }
    }

    fn process_passthrough(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        if let PipelineMode::Passthrough(state) = &mut self.mode
            && !state.feed_sidecar(channel_id, &self.decompressed)
            && let Some((replies, transition)) = self.switch_to_server_decode(channel_id, None)
        {
            // The users who joined cannot be served on the side: the server
            // decodes for everyone, as before the side decoder.
            self.pending_transition = transition;
            return Ok(replies);
        }
        let pdus = decode_all_pdus(&self.decompressed)?;
        self.dispatch_passthrough_pdus(pdus.into_iter())?;
        Ok(Vec::new())
    }

    /// Starts decoding on the side for the users who joined while the owner
    /// stays in passthrough: a protocol reset gives the side decoder the
    /// stream from its start. A channel that cannot do it (no reset before
    /// V10.3, no H.264 decoder) goes to server-side decoding like before.
    fn start_sidecar(
        &mut self,
        channel_id: u32,
        share: Arc<Shared>,
        setup: Setup,
        fallback_output_size: Option<(u32, u32)>,
    ) -> Option<(Vec<DvcMessage>, Option<PassthroughTransition>)> {
        let decoder = crate::video::h264_decoder();
        self.start_sidecar_with(channel_id, share, setup, fallback_output_size, decoder)
    }

    fn start_sidecar_with(
        &mut self,
        channel_id: u32,
        share: Arc<Shared>,
        setup: Setup,
        fallback_output_size: Option<(u32, u32)>,
        decoder: Option<PipelineDecoder>,
    ) -> Option<(Vec<DvcMessage>, Option<PassthroughTransition>)> {
        let PipelineMode::Passthrough(state) = &mut self.mode else {
            return None;
        };
        if state.sidecar.is_some() {
            return None;
        }
        let output_size = state.last_output_size.or(fallback_output_size);
        let handle = if supports_protocol_reset(&state.negotiated_caps) {
            decoder.and_then(|decoder| {
                SidecarHandle::spawn(channel_id, decoder, share, setup, output_size)
            })
        } else {
            None
        };
        let Some(handle) = handle else {
            return self.switch_to_server_decode(channel_id, fallback_output_size);
        };
        state.sidecar = Some(handle);
        if state.resetting {
            // The reset under way serves the side decoder too.
            return None;
        }
        let replies = state.prepare_protocol_reset().unwrap_or_default();
        Some((replies, None))
    }

    /// Ends the side decoder.
    fn stop_sidecar(&mut self) {
        if let PipelineMode::Passthrough(state) = &mut self.mode {
            state.sidecar = None;
        }
    }

    fn dispatch_passthrough_pdus(&mut self, pdus: impl Iterator<Item = GfxPdu>) -> PduResult<()> {
        let PipelineMode::Passthrough(state) = &mut self.mode else {
            return Ok(());
        };
        for pdu in pdus {
            state.handle_pdu(pdu, &mut self.metrics, &mut self.pending_transition)?;
        }
        Ok(())
    }

    fn process_server_decode(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        let PipelineMode::ServerDecode(state) = &mut self.mode else {
            return Ok(Vec::new());
        };
        if !state.awaiting_reset_confirm {
            let wrapped = zgfx::wrap_uncompressed(&self.decompressed);
            return state.client.process(channel_id, &wrapped);
        }
        // Waiting for CapabilitiesConfirm after a Passthrough -> ServerDecode reset:
        // scan until CapabilitiesConfirm, forward it and trailing PDUs.
        forward_after_reset(
            &mut state.client,
            &mut state.awaiting_reset_confirm,
            channel_id,
            &self.decompressed,
        )
    }

    pub(super) fn take_frames(&mut self) -> Option<Frames> {
        let PipelineMode::ServerDecode(state) = &mut self.mode else {
            return None;
        };
        let frames = Frames {
            resized: state.client.take_output_reset(),
            updates: state.client.drain_output(),
        };
        (frames.resized.is_some() || !frames.updates.is_empty()).then_some(frames)
    }

    fn take_passthrough(&mut self) -> (Vec<PassthroughFrame>, Vec<DvcMessage>) {
        let PipelineMode::Passthrough(state) = &mut self.mode else {
            return (Vec::new(), Vec::new());
        };
        (
            std::mem::take(&mut state.completed_frames),
            std::mem::take(&mut state.pending_acks),
        )
    }

    fn take_transition(&mut self) -> Option<PassthroughTransition> {
        self.pending_transition.take()
    }

    fn request_protocol_reset(
        &mut self,
        channel_id: u32,
    ) -> Option<(Vec<DvcMessage>, Option<PassthroughTransition>)> {
        match &mut self.mode {
            // Already asked for: the confirmation starts the stream anew.
            PipelineMode::Passthrough(state) if state.resetting => None,
            PipelineMode::Passthrough(state) => {
                if let Some(replies) = state.prepare_protocol_reset() {
                    Some((replies, None))
                } else {
                    // Older negotiated version (V8.1 / V10.0-10.2) lacks in-channel reset;
                    // switch to ServerDecode so the session falls back cleanly.
                    self.switch_to_server_decode(channel_id, None)
                }
            }
            PipelineMode::ServerDecode(state) => state
                .client
                .request_protocol_reset()
                .map(|pdu| (vec![Box::new(pdu) as DvcMessage], None)),
            PipelineMode::Negotiating => None,
        }
    }

    fn switch_to_server_decode(
        &mut self,
        channel_id: u32,
        fallback_output_size: Option<(u32, u32)>,
    ) -> Option<(Vec<DvcMessage>, Option<PassthroughTransition>)> {
        match &mut self.mode {
            PipelineMode::ServerDecode(_) => None,
            PipelineMode::Negotiating => {
                let mut server_decode =
                    build_server_decode(self.local_decoder.take(), &self.tally, false);
                let _ = server_decode.client.start(channel_id);
                self.mode = PipelineMode::ServerDecode(Box::new(server_decode));
                Some((
                    Vec::new(),
                    Some(PassthroughTransition::ServerDecode {
                        needs_redraw: false,
                    }),
                ))
            }
            PipelineMode::Passthrough(state) => {
                let negotiated = state.negotiated_caps.clone();
                let output_size = state.last_output_size.or(fallback_output_size);
                let reset_capable = supports_protocol_reset(&negotiated);
                let mut server_decode =
                    build_server_decode(self.local_decoder.take(), &self.tally, reset_capable);
                let advertise = server_decode.client.start(channel_id).unwrap_or_default();
                if reset_capable {
                    if let Some((width, height)) = output_size {
                        prime_server_decode_reset_graphics(
                            &mut server_decode.client,
                            channel_id,
                            width,
                            height,
                        );
                    }
                    self.announced = false;
                    self.mode = PipelineMode::ServerDecode(Box::new(server_decode));
                    Some((
                        advertise,
                        Some(PassthroughTransition::ServerDecode {
                            needs_redraw: false,
                        }),
                    ))
                } else {
                    // Without V10.3+ protocol reset we prime the client locally
                    // with the negotiated caps, output size, and existing surfaces,
                    // then let the session ask the server for a full redraw.
                    let mut prime = vec![GfxPdu::CapabilitiesConfirm(
                        ironrdp_egfx::pdu::CapabilitiesConfirmPdu::from_typed(&negotiated),
                    )];
                    if let Some((width, height)) = output_size {
                        prime.push(GfxPdu::ResetGraphics(ResetGraphicsPdu {
                            width,
                            height,
                            monitors: Vec::new(),
                        }));
                    }
                    for (&surface_id, surface) in &state.surfaces {
                        prime.push(GfxPdu::CreateSurface(CreateSurfacePdu {
                            surface_id,
                            width: surface.width,
                            height: surface.height,
                            pixel_format: surface.pixel_format,
                        }));
                        match surface.mapping {
                            Some(SurfaceMapping::Output { origin_x, origin_y }) => {
                                prime.push(GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                                    surface_id,
                                    output_origin_x: origin_x,
                                    output_origin_y: origin_y,
                                }));
                            }
                            Some(SurfaceMapping::ScaledOutput {
                                origin_x,
                                origin_y,
                                target_width,
                                target_height,
                            }) => {
                                prime.push(GfxPdu::MapSurfaceToScaledOutput(
                                    MapSurfaceToScaledOutputPdu {
                                        surface_id,
                                        output_origin_x: origin_x,
                                        output_origin_y: origin_y,
                                        target_width,
                                        target_height,
                                    },
                                ));
                            }
                            None => {}
                        }
                    }
                    if let Ok(bytes) = encode_pdus(&prime) {
                        let _ = server_decode
                            .client
                            .process(channel_id, &zgfx::wrap_uncompressed(&bytes));
                        let _ = server_decode.client.take_output_reset();
                    }
                    self.announced = false;
                    self.mode = PipelineMode::ServerDecode(Box::new(server_decode));
                    Some((
                        Vec::new(),
                        Some(PassthroughTransition::ServerDecode { needs_redraw: true }),
                    ))
                }
            }
        }
    }

    /// Takes the channel from server-side decoding back to passthrough with an
    /// in-channel protocol reset ([MS-RDPEGFX] 3.3.5.19): the capabilities the
    /// server confirmed are advertised again (`Returning`), and its
    /// confirmation starts passthrough (`Active`) with new surfaces and a
    /// whole frame. A channel that is not decoding yet answers `Busy`, one
    /// whose capabilities do not allow it `Unavailable`.
    fn switch_to_passthrough(&mut self) -> (Vec<DvcMessage>, PassthroughTransition) {
        let busy = (Vec::new(), PassthroughTransition::Busy);
        let unavailable = (Vec::new(), PassthroughTransition::Unavailable);
        let PipelineMode::ServerDecode(state) = &self.mode else {
            return busy;
        };
        if state.awaiting_reset_confirm || !state.client.is_active() {
            return busy;
        }
        let Some(caps) = state.client.negotiated_capabilities().cloned() else {
            return unavailable;
        };
        let (avc420, avc444) = cap_avc_support(&caps);
        if !(avc420 || avc444) {
            return unavailable;
        }
        let had_decoder = state.decoder_name.is_some();
        let mut passthrough = PassthroughState::new(caps);
        let Some(advertise) = passthrough.prepare_protocol_reset() else {
            return unavailable;
        };
        // The decoder went into the client that is dropped here: a later
        // fallback to server-side decoding needs one of its own.
        if had_decoder && self.local_decoder.is_none() {
            self.local_decoder = crate::video::h264_decoder();
        }
        self.announced = false;
        self.mode = PipelineMode::Passthrough(Box::new(passthrough));
        (advertise, PassthroughTransition::Returning)
    }

    fn announce(&mut self) {
        if self.announced {
            return;
        }
        match &self.mode {
            PipelineMode::Negotiating => {}
            PipelineMode::Passthrough(state) => {
                if state.resetting {
                    // The server has not confirmed the capabilities yet.
                    return;
                }
                self.announced = true;
                let codecs = cap_avc_support(&state.negotiated_caps);
                info!(
                    version = version(&state.negotiated_caps),
                    avc420 = codecs.0,
                    avc444 = codecs.1,
                    passthrough = true,
                    "RDP graphics pipeline in use"
                );
            }
            PipelineMode::ServerDecode(state) => {
                if !state.client.is_active() {
                    return;
                }
                self.announced = true;
                let codecs = state.client.codec_capabilities();
                info!(
                    version = state
                        .client
                        .negotiated_capabilities()
                        .map_or("unknown", version),
                    avc420 = codecs.avc420,
                    avc444 = codecs.avc444,
                    h264_decoder = state.decoder_name.unwrap_or("none"),
                    passthrough = false,
                    "RDP graphics pipeline in use"
                );
            }
        }
    }

    fn count_frames(&mut self) {
        let ended = std::mem::take(
            &mut self
                .tally
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .frames,
        );
        if ended == 0 {
            return;
        }
        let elapsed = std::mem::take(&mut self.frame_time);
        self.metrics.record_frames(ended, elapsed);
    }

    #[cfg(test)]
    fn dropped_updates(&self) -> u64 {
        match &self.mode {
            PipelineMode::Negotiating => 0,
            PipelineMode::Passthrough(s) => s.dropped_updates,
            PipelineMode::ServerDecode(s) => s.client.dropped_updates(),
        }
    }
}

impl Drop for Pipeline {
    /// Logs the session's totals, like the display does for its own.
    fn drop(&mut self) {
        if self.metrics.total_frames == 0 {
            return;
        }
        let pixels = self
            .tally
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pixels;
        info!(
            frames = self.metrics.total_frames,
            decode_ms_avg =
                self.metrics.total_time.as_secs_f64() * 1000.0 / self.metrics.total_frames as f64,
            decode_ms_max = self.metrics.longest.as_secs_f64() * 1000.0,
            dropped_updates = match &self.mode {
                PipelineMode::Passthrough(s) => s.dropped_updates,
                PipelineMode::ServerDecode(s) => s.client.dropped_updates(),
                PipelineMode::Negotiating => 0,
            },
            avc420_pixels = pixels[AVC420],
            avc444_pixels = pixels[AVC444],
            progressive_pixels = pixels[PROGRESSIVE],
            remotefx_pixels = pixels[REMOTEFX],
            clearcodec_pixels = pixels[CLEARCODEC],
            planar_pixels = pixels[PLANAR],
            uncompressed_pixels = pixels[UNCOMPRESSED],
            alpha_pixels = pixels[ALPHA],
            "RDP graphics pipeline summary"
        );
    }
}

fn emit_zstd_op(
    zstd: &mut Option<ZstdEncoder>,
    pending_ops: &mut Vec<u8>,
    dropped_updates: &mut u64,
    surface_id: u16,
    rect: Rect16,
    rgba: &[u8],
) {
    if rect.left >= rect.right || rect.top >= rect.bottom {
        return;
    }
    let width = u32::from(rect.right - rect.left);
    let height = u32::from(rect.bottom - rect.top);
    let expected = width as usize * height as usize * 4;
    if rgba.len() < expected {
        return;
    }
    if zstd.is_none() {
        *zstd = ZstdEncoder::new().ok();
    }
    let Some(encoder) = zstd.as_mut() else {
        *dropped_updates = dropped_updates.saturating_add(1);
        return;
    };
    let region = Region {
        width,
        height,
        rgba: &rgba[..expected],
    };
    let Some(data) = encoder.encode_opaque_rgba(&region) else {
        *dropped_updates = dropped_updates.saturating_add(1);
        return;
    };
    encode_op(
        pending_ops,
        &EgfxOp::BitmapZstd {
            surface_id,
            rect,
            data,
        },
    );
}

fn prime_server_decode_reset_graphics(
    client: &mut GraphicsPipelineClient,
    channel_id: u32,
    width: u32,
    height: u32,
) {
    if width == 0 || height == 0 || width > MAX_OUTPUT_DIM || height > MAX_OUTPUT_DIM {
        return;
    }
    let reset = [GfxPdu::ResetGraphics(ResetGraphicsPdu {
        width,
        height,
        monitors: Vec::new(),
    })];
    if let Ok(bytes) = encode_pdus(&reset) {
        let _ = client.process(channel_id, &zgfx::wrap_uncompressed(&bytes));
        // Priming restores the existing output extent; it is not a server resize.
        let _ = client.take_output_reset();
    }
}

fn build_server_decode(
    decoder: Option<PipelineDecoder>,
    tally: &Arc<Mutex<Tally>>,
    awaiting_reset_confirm: bool,
) -> ServerDecodeState {
    let events = PipelineEvents {
        tally: Arc::clone(tally),
        pixels: CODECS.map(|codec| counter!("molcajeted_rdp_gfx_pixels_total", "codec" => codec)),
        progressive: false,
    };
    let (decoder_name, decoder) = match decoder {
        Some(PipelineDecoder { name, decoder }) => (Some(name), Some(decoder)),
        None => (None, None),
    };
    let mut client = GraphicsPipelineClient::new(Box::new(events), decoder);
    if let Some(executor) = progressive_tile_executor() {
        client = client.with_progressive_tile_executor(executor);
    }
    ServerDecodeState {
        client,
        decoder_name,
        awaiting_reset_confirm,
    }
}

fn decode_all_pdus(bytes: &[u8]) -> PduResult<Vec<GfxPdu>> {
    let mut pdus = Vec::new();
    let mut cursor = ReadCursor::new(bytes);
    while !cursor.is_empty() {
        let pdu: GfxPdu = decode_cursor(&mut cursor).map_err(|e| decode_err!(e))?;
        pdus.push(pdu);
    }
    Ok(pdus)
}

fn encode_pdus(pdus: &[GfxPdu]) -> PduResult<Vec<u8>> {
    let mut out = Vec::new();
    for pdu in pdus {
        out.extend(encode_vec(pdu).map_err(|e| decode_err!(e))?);
    }
    Ok(out)
}

fn rect16_from_ex(r: &ExclusiveRectangle) -> Rect16 {
    Rect16 {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn valid_rects(rects: &[ExclusiveRectangle]) -> Vec<Rect16> {
    rects
        .iter()
        .filter(|r| r.left < r.right && r.top < r.bottom)
        .map(rect16_from_ex)
        .collect()
}

fn rect_pixels(r: &Rect16) -> u64 {
    u64::from(r.right.saturating_sub(r.left)) * u64::from(r.bottom.saturating_sub(r.top))
}

fn ensure_annex_b(data: &[u8]) -> Vec<u8> {
    if is_avc_format(data) {
        avc_to_annex_b(data)
    } else {
        data.to_vec()
    }
}

fn is_keyframe_annex_b(data: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < data.len() {
        let nal_start = if i + 4 <= data.len() && data[i..i + 4] == [0, 0, 0, 1] {
            Some(i + 4)
        } else if data[i..i + 3] == [0, 0, 1] {
            Some(i + 3)
        } else {
            None
        };
        if let Some(pos) = nal_start {
            if let Some(&hdr) = data.get(pos) {
                let nal_type = hdr & 0x1F;
                if nal_type == 5 || nal_type == 7 {
                    return true;
                }
            }
            i = pos;
        } else {
            i += 1;
        }
    }
    false
}

fn convert_bgra_opaque_to_rgba(src: &[u8]) -> Vec<u8> {
    let mut dst = Vec::with_capacity(src.len());
    for p in src.chunks_exact(4) {
        dst.extend_from_slice(&[p[2], p[1], p[0], 0xFF]);
    }
    dst
}

fn convert_rgb24_to_rgba(src: &[u8]) -> Vec<u8> {
    let mut dst = Vec::with_capacity(src.len() / 3 * 4);
    for p in src.chunks_exact(3) {
        dst.extend_from_slice(&[p[0], p[1], p[2], 0xFF]);
    }
    dst
}

fn copy_rgba_region(frame_data: &[u8], frame_width: u32, region: &ExclusiveRectangle) -> Vec<u8> {
    let src_stride = frame_width as usize * 4;
    let region_w = usize::from(region.right - region.left);
    let region_h = usize::from(region.bottom - region.top);
    let row_bytes = region_w * 4;
    let left_off = usize::from(region.left) * 4;
    let mut out = Vec::with_capacity(row_bytes * region_h);
    for row in 0..region_h {
        let src_start = (usize::from(region.top) + row) * src_stride + left_off;
        if let Some(slice) = frame_data.get(src_start..src_start + row_bytes) {
            out.extend_from_slice(slice);
        } else {
            break;
        }
    }
    out
}

/// What the decoding thread made of one message or control command, for the
/// session to act on.
pub struct Decoded {
    /// The channel the replies go to.
    pub channel_id: u32,
    /// Immediate replies for the server (capability ads, reset requests, or
    /// `GraphicsPipelineClient` replies in server-decode mode).
    pub replies: Result<Vec<DvcMessage>, String>,
    /// `FrameAcknowledge` replies for completed passthrough frames, kept
    /// separate so the session can hold them back for backpressure.
    pub frame_acks: Vec<DvcMessage>,
    /// Completed frames in server-decode mode.
    pub frames: Option<Frames>,
    /// Completed frames in H.264 passthrough mode.
    pub passthrough: Vec<PassthroughFrame>,
    /// Mode transition triggered while handling this item, if any.
    pub transition: Option<PassthroughTransition>,
    /// When the thread was done with the message.
    pub decoded_at: Instant,
}

/// A message of the channel, for the decoding thread.
struct Job {
    channel_id: u32,
    payload: Vec<u8>,
    /// When the session handed it over.
    received: Instant,
}

enum Command {
    Message(Job),
    ResetProtocol {
        channel_id: u32,
    },
    SwitchToServerDecode {
        channel_id: u32,
        fallback_output_size: Option<(u32, u32)>,
    },
    SwitchToPassthrough {
        channel_id: u32,
    },
    StartSidecar {
        channel_id: u32,
        share: Arc<Shared>,
        setup: Setup,
        fallback_output_size: Option<(u32, u32)>,
    },
    StopSidecar,
}

/// The graphics pipeline's dynamic channel.
///
/// The server may close the channel and open it again, each time as a new
/// one of these with a thread of its own.
pub struct GraphicsChannel {
    name: String,
    pipeline: Arc<Mutex<Pipeline>>,
    /// Channel ID assigned by `start()`, for control commands.
    channel_id: Option<u32>,
    /// Commands for the worker thread, which ends when this is dropped.
    jobs: mpsc::Sender<Command>,
    /// What the thread made of them, until the session takes it.
    decoded: Option<UnboundedReceiver<Decoded>>,
    /// The server closed the channel: what is still queued is void.
    closed: Arc<AtomicBool>,
}

impl GraphicsChannel {
    pub fn new(decoder: Option<PipelineDecoder>, passthrough: Arc<AtomicBool>) -> Self {
        let pipeline = Pipeline::new(decoder, passthrough.load(Ordering::Acquire));
        let name = pipeline.channel_name().to_owned();
        let pipeline = Arc::new(Mutex::new(pipeline));
        let closed = Arc::new(AtomicBool::new(false));
        let (jobs, queue) = mpsc::channel();
        let (results, decoded) = unbounded_channel();
        let worker = {
            let (pipeline, closed) = (Arc::clone(&pipeline), Arc::clone(&closed));
            // What the thread logs belongs to the connection it works for.
            let span = tracing::Span::current();
            move || span.in_scope(|| decode_messages(&queue, &pipeline, &closed, &results))
        };
        if let Err(err) = std::thread::Builder::new()
            .name("rdp-gfx".into())
            .spawn(worker)
        {
            // Without the thread no message is answered and the server
            // stops sending; the session then ends on its own timeouts.
            warn!(error = %err, "cannot start the graphics pipeline's decoding thread");
        }
        Self {
            name,
            pipeline,
            channel_id: None,
            jobs,
            decoded: Some(decoded),
            closed,
        }
    }

    /// What the decoding thread produces, for the session to receive. Given
    /// out once.
    pub fn take_decoded(&mut self) -> Option<UnboundedReceiver<Decoded>> {
        self.decoded.take()
    }

    /// Requests an MS-RDPEGFX 3.3.5.19 in-channel protocol reset (e.g., on
    /// client refresh or attach). If the negotiated capability version does not
    /// support resets, falls back to server decode.
    pub fn request_protocol_reset(&self) {
        if let Some(channel_id) = self.channel_id {
            let _ = self.jobs.send(Command::ResetProtocol { channel_id });
        }
    }

    /// Switches the channel out of passthrough into [`GraphicsPipelineClient`]
    /// server-side decoding.
    pub fn switch_to_server_decode(&self, fallback_output_size: Option<(u32, u32)>) {
        if let Some(channel_id) = self.channel_id {
            let _ = self.jobs.send(Command::SwitchToServerDecode {
                channel_id,
                fallback_output_size,
            });
        }
    }

    /// Asks a channel that decodes on the server side to go back to
    /// passthrough. The answer comes as a transition: `Returning` and, once
    /// the server has confirmed, `Active`; `Busy` or `Unavailable` otherwise.
    pub fn switch_to_passthrough(&self) {
        if let Some(channel_id) = self.channel_id {
            let _ = self.jobs.send(Command::SwitchToPassthrough { channel_id });
        }
    }

    /// Has the channel decode on the side for the users who joined
    /// `share`'s connection while the owner's client keeps the server's own
    /// stream. The channel asks the server for a protocol reset, so that the
    /// side decoder sees the stream from its start; the answer comes as the
    /// replies of a [`Decoded`] and, if the channel cannot do it, as a
    /// transition to server-side decoding.
    pub fn start_sidecar(
        &self,
        share: Arc<Shared>,
        setup: Setup,
        fallback_output_size: Option<(u32, u32)>,
    ) {
        if let Some(channel_id) = self.channel_id {
            let _ = self.jobs.send(Command::StartSidecar {
                channel_id,
                share,
                setup,
                fallback_output_size,
            });
        }
    }

    /// Ends the side decoder. The owner's stream goes on undisturbed.
    pub fn stop_sidecar(&self) {
        let _ = self.jobs.send(Command::StopSidecar);
    }

    fn pipeline(&self) -> std::sync::MutexGuard<'_, Pipeline> {
        self.pipeline.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn ms(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 10_000.0).round() / 10.0
}

/// The worker thread: runs the pipeline for every message or control command,
/// in order, until the channel is dropped or the session no longer listens.
fn decode_messages(
    queue: &mpsc::Receiver<Command>,
    pipeline: &Mutex<Pipeline>,
    closed: &AtomicBool,
    results: &UnboundedSender<Decoded>,
) {
    // The messages since the last frame was handed over, for the log: when
    // the first one arrived, how many and how large, and the time spent on
    // them.
    let mut first_received = None;
    let (mut messages, mut bytes, mut busy) = (0u32, 0usize, Duration::ZERO);
    for cmd in queue {
        if closed.load(Ordering::Acquire) {
            continue;
        }
        let decoded = match cmd {
            Command::ResetProtocol { channel_id } => {
                let mut pipeline = pipeline.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((replies, transition)) = pipeline.request_protocol_reset(channel_id)
                else {
                    continue;
                };
                Decoded {
                    channel_id,
                    replies: Ok(replies),
                    frame_acks: Vec::new(),
                    frames: None,
                    passthrough: Vec::new(),
                    transition,
                    decoded_at: Instant::now(),
                }
            }
            Command::SwitchToServerDecode {
                channel_id,
                fallback_output_size,
            } => {
                let mut pipeline = pipeline.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((replies, transition)) =
                    pipeline.switch_to_server_decode(channel_id, fallback_output_size)
                else {
                    continue;
                };
                Decoded {
                    channel_id,
                    replies: Ok(replies),
                    frame_acks: Vec::new(),
                    frames: None,
                    passthrough: Vec::new(),
                    transition,
                    decoded_at: Instant::now(),
                }
            }
            Command::SwitchToPassthrough { channel_id } => {
                let mut pipeline = pipeline.lock().unwrap_or_else(PoisonError::into_inner);
                let (replies, transition) = pipeline.switch_to_passthrough();
                Decoded {
                    channel_id,
                    replies: Ok(replies),
                    frame_acks: Vec::new(),
                    frames: None,
                    passthrough: Vec::new(),
                    transition: Some(transition),
                    decoded_at: Instant::now(),
                }
            }
            Command::StartSidecar {
                channel_id,
                share,
                setup,
                fallback_output_size,
            } => {
                let mut pipeline = pipeline.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((replies, transition)) =
                    pipeline.start_sidecar(channel_id, share, setup, fallback_output_size)
                else {
                    continue;
                };
                Decoded {
                    channel_id,
                    replies: Ok(replies),
                    frame_acks: Vec::new(),
                    frames: None,
                    passthrough: Vec::new(),
                    transition,
                    decoded_at: Instant::now(),
                }
            }
            Command::StopSidecar => {
                pipeline
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .stop_sidecar();
                continue;
            }
            Command::Message(Job {
                channel_id,
                payload,
                received,
            }) => {
                let started = Instant::now();
                let mut pipeline = pipeline.lock().unwrap_or_else(PoisonError::into_inner);
                let replies = pipeline
                    .process(channel_id, &payload)
                    .map_err(|err| format!("{err:#}"));
                let frames = pipeline.take_frames();
                let (passthrough, frame_acks) = pipeline.take_passthrough();
                let transition = pipeline.take_transition();
                drop(pipeline);
                let decoded_at = Instant::now();
                let first = *first_received.get_or_insert(received);
                messages += 1;
                bytes += payload.len();
                busy += decoded_at - started;
                if frames.is_some() || !passthrough.is_empty() {
                    debug!(
                        messages,
                        bytes,
                        // From the frame's first message to its last.
                        arrive_ms = ms(received - first),
                        // The last message waited this long for the thread.
                        queued_ms = ms(started.saturating_duration_since(received)),
                        decode_ms = ms(busy),
                        total_ms = ms(decoded_at - first),
                        "pipeline frame decoded"
                    );
                    first_received = None;
                    (messages, bytes, busy) = (0, 0, Duration::ZERO);
                }
                Decoded {
                    channel_id,
                    replies,
                    frame_acks,
                    frames,
                    passthrough,
                    transition,
                    decoded_at,
                }
            }
        };
        // A channel closed meanwhile takes no replies any more.
        if closed.load(Ordering::Acquire) {
            continue;
        }
        if results.send(decoded).is_err() {
            return;
        }
    }
}

impl_as_any!(GraphicsChannel);

impl DvcProcessor for GraphicsChannel {
    fn channel_name(&self) -> &str {
        &self.name
    }

    fn start(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        self.channel_id = Some(channel_id);
        self.pipeline().start(channel_id)
    }

    /// Queues the message for the worker thread. Its replies reach the
    /// server through [`Decoded`], not from here.
    fn process(&mut self, channel_id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        let job = Command::Message(Job {
            channel_id,
            payload: payload.to_vec(),
            received: Instant::now(),
        });
        // The thread only ends early when the session is gone.
        let _ = self.jobs.send(job);
        Ok(Vec::new())
    }

    fn close(&mut self, channel_id: u32) {
        self.closed.store(true, Ordering::Release);
        self.pipeline().close(channel_id);
    }
}

impl DvcClientProcessor for GraphicsChannel {}

#[cfg(test)]
mod tests {
    use ironrdp_core::{ReadCursor, encode_vec};
    use ironrdp_egfx::pdu::{
        Avc420Region, CacheToSurfacePdu, CapabilitiesConfirmPdu, CapabilitiesV8Flags,
        CapabilitiesV107Flags, Color, EndFramePdu, GfxPdu, Point, ResetGraphicsPdu, StartFramePdu,
        SurfaceToCachePdu, Timestamp, WireToSurface1Pdu, encode_avc420_bitmap_stream,
    };
    use ironrdp_graphics::zgfx;
    use ironrdp_pdu::geometry::ExclusiveRectangle;
    use molcajete_protocol::egfx_stream::EgfxStreamReader;

    use super::*;
    use crate::display::ImageFormats;
    use crate::io::Output;

    const CHANNEL: u32 = 7;
    const SURFACE: u16 = 3;

    /// Sends the server's commands as one channel message and returns the
    /// client's replies.
    fn send(channel: &mut Pipeline, pdus: &[GfxPdu]) -> Vec<GfxPdu> {
        let bytes: Vec<u8> = pdus
            .iter()
            .flat_map(|pdu| encode_vec(pdu).expect("encode"))
            .collect();
        let replies = channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");
        decode(replies)
    }

    fn decode(messages: Vec<DvcMessage>) -> Vec<GfxPdu> {
        messages
            .iter()
            .map(|message| {
                let bytes = encode_vec(message.as_ref()).expect("encode");
                GfxPdu::decode(&mut ReadCursor::new(&bytes)).expect("decode")
            })
            .collect()
    }

    fn rect(left: u16, top: u16, right: u16, bottom: u16) -> ExclusiveRectangle {
        ExclusiveRectangle {
            left,
            top,
            right,
            bottom,
        }
    }

    /// A channel past the capability exchange, with an output of
    /// `width`×`height` and a `surface.0`×`surface.1` surface mapped at
    /// `origin`.
    fn channel_with_surface(
        decoder: Option<PipelineDecoder>,
        (width, height): (u32, u32),
        surface: (u16, u16),
        origin: (u32, u32),
    ) -> Pipeline {
        let mut channel = Pipeline::new(decoder, false);
        channel.start(CHANNEL).expect("start");
        let confirmed = CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SMALL_CACHE,
        };
        send(
            &mut channel,
            &[
                GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
                GfxPdu::ResetGraphics(ResetGraphicsPdu {
                    width,
                    height,
                    monitors: Vec::new(),
                }),
                GfxPdu::CreateSurface(CreateSurfacePdu {
                    surface_id: SURFACE,
                    width: surface.0,
                    height: surface.1,
                    pixel_format: PixelFormat::XRgb,
                }),
                GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                    surface_id: SURFACE,
                    output_origin_x: origin.0,
                    output_origin_y: origin.1,
                }),
            ],
        );
        channel
    }

    fn start_frame(frame_id: u32) -> GfxPdu {
        GfxPdu::StartFrame(StartFramePdu {
            timestamp: Timestamp {
                milliseconds: 0,
                seconds: 0,
                minutes: 0,
                hours: 0,
            },
            frame_id,
        })
    }

    /// An uncompressed command painting `area` of the surface in one colour.
    fn paint(area: ExclusiveRectangle, [r, g, b]: [u8; 3]) -> GfxPdu {
        let pixels = usize::from(area.right - area.left) * usize::from(area.bottom - area.top);
        GfxPdu::WireToSurface1(WireToSurface1Pdu {
            surface_id: SURFACE,
            codec_id: Codec1Type::Uncompressed,
            pixel_format: PixelFormat::XRgb,
            destination_rectangle: area,
            // On the wire a pixel is B, G, R, X.
            bitmap_data: [b, g, r, 0].repeat(pixels),
        })
    }

    fn display(width: u32, height: u32) -> Display {
        let mut display = Display::new(ImageFormats::default(), true);
        display.resize(width, height, &mut Output::text());
        display
    }

    fn pixel(display: &Display, x: u32, y: u32) -> [u8; 3] {
        let offset = ((y * display.width() + x) * 4) as usize;
        let px = &display.framebuffer()[offset..offset + 3];
        [px[0], px[1], px[2]]
    }

    fn advertised(channel: &mut Pipeline) -> Vec<CapabilitySet> {
        let replies = decode(channel.start(CHANNEL).expect("start"));
        let [GfxPdu::CapabilitiesAdvertise(advertise)] = replies.as_slice() else {
            panic!("expected a capability advertisement, got {replies:?}");
        };
        advertise
            .0
            .iter()
            .map(|raw| raw.parsed().expect("parse").expect("known version"))
            .collect()
    }

    /// The channel's messages are decoded on its thread: `process` answers
    /// nothing itself, and the replies and frames arrive for the session in
    /// the order of the messages.
    #[test]
    fn the_channel_decodes_on_its_own_thread() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(false)));
        assert_eq!(channel.channel_name(), ironrdp_egfx::CHANNEL_NAME);
        let mut decoded = channel.take_decoded().expect("results");
        assert!(channel.take_decoded().is_none(), "given out once");
        channel.start(CHANNEL).expect("start");
        let confirmed = CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SMALL_CACHE,
        };
        let messages: [&[GfxPdu]; 3] = [
            &[
                GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
                GfxPdu::ResetGraphics(ResetGraphicsPdu {
                    width: 64,
                    height: 64,
                    monitors: Vec::new(),
                }),
                GfxPdu::CreateSurface(CreateSurfacePdu {
                    surface_id: SURFACE,
                    width: 64,
                    height: 64,
                    pixel_format: PixelFormat::XRgb,
                }),
                GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                    surface_id: SURFACE,
                    output_origin_x: 0,
                    output_origin_y: 0,
                }),
            ],
            &[start_frame(1), paint(rect(0, 0, 8, 8), [200, 10, 20])],
            &[GfxPdu::EndFrame(EndFramePdu { frame_id: 1 })],
        ];
        for pdus in messages {
            let bytes: Vec<u8> = pdus
                .iter()
                .flat_map(|pdu| encode_vec(pdu).expect("encode"))
                .collect();
            let replies = channel
                .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
                .expect("process");
            assert!(replies.is_empty(), "replies come from the thread");
        }
        let mut display = display(64, 64);
        let mut acknowledged = Vec::new();
        for _ in 0..messages.len() {
            let result = decoded.blocking_recv().expect("a result per message");
            assert_eq!(result.channel_id, CHANNEL);
            for reply in decode(result.replies.expect("replies")) {
                if let GfxPdu::FrameAcknowledge(ack) = reply {
                    acknowledged.push(ack.frame_id);
                }
            }
            if let Some(frames) = result.frames {
                // Nothing of the frame before the server ended it. (The
                // output size comes on its own, with the first message.)
                if !frames.updates.is_empty() {
                    assert_eq!(acknowledged, [1]);
                }
                frames.draw(&mut display);
            }
        }
        assert_eq!(acknowledged, [1]);
        assert_eq!(pixel(&display, 4, 4), [200, 10, 20]);
        // The thread ends with the channel, and the session is told.
        drop(channel);
        assert!(decoded.blocking_recv().is_none());
    }

    #[test]
    fn without_a_decoder_no_h264_is_advertised() {
        let mut channel = Pipeline::new(None, false);
        assert_eq!(channel.channel_name(), ironrdp_egfx::CHANNEL_NAME);
        assert_eq!(
            advertised(&mut channel),
            [CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE
            }]
        );
    }

    #[test]
    fn passthrough_advertises_v10_7_without_local_decoder() {
        let mut channel = Pipeline::new(None, true);
        let sets = advertised(&mut channel);
        assert_eq!(sets.first().map(version), Some("10.7"));
        assert!(sets.iter().any(|set| version(set) == "8.1"));
        assert_eq!(sets.last().map(version), Some("8"));
    }

    #[test]
    fn passthrough_emits_avc444v2_and_surface_ops_and_separates_frame_ack() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        let ads = decode(channel.start(CHANNEL).expect("start"));
        assert!(matches!(ads.as_slice(), [GfxPdu::CapabilitiesAdvertise(_)]));

        let main_au = [0u8, 0, 0, 1, 0x67, 0x64, 0x00, 0x20, 0, 0, 0, 1, 0x65, 0x88];
        let aux_au = [0u8, 0, 0, 1, 0x41, 0x9A];
        let avc444 = Avc444BitmapStream {
            encoding: Encoding::LUMA_AND_CHROMA,
            stream1: Avc420BitmapStream {
                rectangles: vec![rect(0, 0, 16, 16)],
                quant_qual_vals: vec![ironrdp_egfx::pdu::QuantQuality {
                    quantization_parameter: 22,
                    progressive: false,
                    quality: 100,
                }],
                data: &main_au,
            },
            stream2: Some(Avc420BitmapStream {
                rectangles: vec![rect(0, 0, 16, 16)],
                quant_qual_vals: vec![ironrdp_egfx::pdu::QuantQuality {
                    quantization_parameter: 24,
                    progressive: false,
                    quality: 90,
                }],
                data: &aux_au,
            }),
        };
        let avc444_bytes = encode_vec(&avc444).expect("encode avc444");

        let pdus = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                &CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                },
            )),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            GfxPdu::WireToSurface1(WireToSurface1Pdu {
                surface_id: SURFACE,
                codec_id: Codec1Type::Avc444v2,
                pixel_format: PixelFormat::XRgb,
                destination_rectangle: rect(0, 0, 16, 16),
                bitmap_data: avc444_bytes,
            }),
            GfxPdu::SolidFill(SolidFillPdu {
                surface_id: SURFACE,
                fill_pixel: Color {
                    b: 30,
                    g: 20,
                    r: 10,
                    xa: 255,
                },
                rectangles: vec![rect(16, 0, 24, 8)],
            }),
            GfxPdu::SurfaceToCache(SurfaceToCachePdu {
                surface_id: SURFACE,
                cache_key: 1,
                cache_slot: 2,
                source_rectangle: rect(0, 0, 16, 16),
            }),
            GfxPdu::CacheToSurface(CacheToSurfacePdu {
                cache_slot: 2,
                surface_id: SURFACE,
                destination_points: vec![Point { x: 32, y: 0 }],
            }),
            paint(rect(48, 0, 52, 4), [200, 150, 100]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");

        let res = decoded.blocking_recv().expect("decoded");
        assert!(res.replies.expect("replies").is_empty());
        assert_eq!(res.transition, Some(PassthroughTransition::Active));
        let acks = decode(res.frame_acks);
        assert!(matches!(
            acks.as_slice(),
            [GfxPdu::FrameAcknowledge(a)] if a.frame_id == 1 && a.total_frames_decoded == 1
        ));
        assert!(res.frames.is_none());
        assert_eq!(res.passthrough.len(), 1);
        let pf = &res.passthrough[0];
        assert_eq!(pf.resized, Some((64, 48)));

        let mut reader = EgfxStreamReader::default();
        reader.push(&pf.ops);
        let mut ops = Vec::new();
        while let Some(op) = reader.next_op().expect("parse ops") {
            ops.push(op);
        }
        assert!(reader.is_empty());
        assert!(matches!(
            ops[0],
            EgfxOp::ResetGraphics {
                width: 64,
                height: 48
            }
        ));
        assert!(matches!(
            ops[1],
            EgfxOp::CreateSurface {
                surface_id: SURFACE,
                width: 64,
                height: 48
            }
        ));
        assert!(matches!(
            ops[2],
            EgfxOp::MapSurface {
                surface_id: SURFACE,
                ..
            }
        ));
        assert!(matches!(
            ops[3],
            EgfxOp::Avc444 {
                surface_id: SURFACE,
                version: Avc444Version::V2,
                view: Avc444View::Main,
                key: true,
                ..
            }
        ));
        assert!(matches!(
            ops[4],
            EgfxOp::Avc444 {
                surface_id: SURFACE,
                version: Avc444Version::V2,
                view: Avc444View::Aux,
                key: false,
                ..
            }
        ));
        assert!(matches!(
            ops[5],
            EgfxOp::SolidFill {
                rgba: [10, 20, 30, 255],
                ..
            }
        ));
        assert!(matches!(
            ops[6],
            EgfxOp::SurfaceToCache { cache_slot: 2, .. }
        ));
        assert!(matches!(
            ops[7],
            EgfxOp::CacheToSurface { cache_slot: 2, .. }
        ));
        assert!(matches!(
            ops[8],
            EgfxOp::BitmapZstd {
                surface_id: SURFACE,
                ..
            }
        ));
        assert_eq!(ops[9], EgfxOp::Commit);
    }

    #[test]
    fn passthrough_falls_back_to_server_decode_when_server_picks_v8() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        let pdus = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE,
            })),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            paint(rect(2, 2, 6, 6), [10, 200, 30]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");

        let res = decoded.blocking_recv().expect("decoded");
        assert_eq!(
            res.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );
        assert!(res.passthrough.is_empty());
        let mut disp = display(64, 48);
        res.frames.expect("server decoded frames").draw(&mut disp);
        assert_eq!(pixel(&disp, 4, 4), [10, 200, 30]);
    }

    /// A client that lost its decoder and one that attaches may both ask for
    /// a reset before the server has confirmed the first.
    #[test]
    fn a_second_reset_request_waits_for_the_first_one() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");
        let confirm = zgfx::wrap_uncompressed(
            &encode_vec(&GfxPdu::CapabilitiesConfirm(
                CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                }),
            ))
            .unwrap(),
        );
        channel.process(CHANNEL, &confirm).expect("process");
        let first = decoded.blocking_recv().expect("confirmed");
        assert_eq!(first.transition, Some(PassthroughTransition::Active));

        channel.request_protocol_reset();
        channel.request_protocol_reset();
        let reset = decoded.blocking_recv().expect("reset");
        assert_eq!(reset.transition, None);
        assert!(matches!(
            decode(reset.replies.expect("advertise")).as_slice(),
            [GfxPdu::CapabilitiesAdvertise(_)]
        ));

        // The next thing to happen is the confirmation, not a switch to
        // decoding on the server side.
        channel.process(CHANNEL, &confirm).expect("process");
        let second = decoded.blocking_recv().expect("confirmed again");
        assert_eq!(second.transition, Some(PassthroughTransition::Active));
    }

    #[test]
    fn passthrough_switches_to_server_decode_preserving_zgfx_stream() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        let mut compressor = zgfx::Compressor::new();
        let wrap_pdus = |comp: &mut zgfx::Compressor, pdus: &[GfxPdu]| -> Vec<u8> {
            let raw: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
            zgfx::compress_and_wrap_egfx(&raw, comp, zgfx::CompressionMode::Always)
                .expect("zgfx compress")
        };

        let init = wrap_pdus(
            &mut compressor,
            &[
                GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                    &CapabilitySet::V10_7 {
                        flags: CapabilitiesV107Flags::SMALL_CACHE,
                    },
                )),
                GfxPdu::ResetGraphics(ResetGraphicsPdu {
                    width: 64,
                    height: 48,
                    monitors: Vec::new(),
                }),
                GfxPdu::CreateSurface(CreateSurfacePdu {
                    surface_id: SURFACE,
                    width: 64,
                    height: 48,
                    pixel_format: PixelFormat::XRgb,
                }),
                GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                    surface_id: SURFACE,
                    output_origin_x: 0,
                    output_origin_y: 0,
                }),
                start_frame(1),
                paint(rect(0, 0, 8, 8), [1, 2, 3]),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        channel.process(CHANNEL, &init).expect("process");
        let r1 = decoded.blocking_recv().expect("r1");
        assert_eq!(r1.transition, Some(PassthroughTransition::Active));

        // Switch to server decode mid-stream.
        channel.switch_to_server_decode(None);
        let sw = decoded.blocking_recv().expect("switch");
        assert_eq!(
            sw.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );
        assert!(matches!(
            decode(sw.replies.expect("advertise")).as_slice(),
            [GfxPdu::CapabilitiesAdvertise(_)]
        ));

        // In-flight frame prior to CapabilitiesConfirm must keep ZGFX in sync and be ignored.
        let inflight = wrap_pdus(
            &mut compressor,
            &[
                start_frame(2),
                paint(rect(0, 0, 8, 8), [9, 9, 9]),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 2 }),
            ],
        );
        channel.process(CHANNEL, &inflight).expect("inflight");
        let r_inflight = decoded.blocking_recv().expect("inflight res");
        assert!(r_inflight.frames.is_none());

        // Now server confirms V8 and draws after reset.
        let post_confirm = wrap_pdus(
            &mut compressor,
            &[
                GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                    &CapabilitySet::V8 {
                        flags: CapabilitiesV8Flags::SMALL_CACHE,
                    },
                )),
                GfxPdu::ResetGraphics(ResetGraphicsPdu {
                    width: 64,
                    height: 48,
                    monitors: Vec::new(),
                }),
                GfxPdu::CreateSurface(CreateSurfacePdu {
                    surface_id: SURFACE,
                    width: 64,
                    height: 48,
                    pixel_format: PixelFormat::XRgb,
                }),
                GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                    surface_id: SURFACE,
                    output_origin_x: 0,
                    output_origin_y: 0,
                }),
                start_frame(1),
                paint(rect(4, 4, 12, 12), [44, 55, 66]),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        channel.process(CHANNEL, &post_confirm).expect("post");
        let r_post = decoded.blocking_recv().expect("post res");
        let mut disp = display(64, 48);
        r_post.frames.expect("frames").draw(&mut disp);
        assert_eq!(pixel(&disp, 8, 8), [44, 55, 66]);
    }

    #[test]
    fn passthrough_switches_to_server_decode_without_post_reset_graphics() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        let init = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                &CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                },
            )),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            paint(rect(0, 0, 8, 8), [1, 2, 3]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let bytes: Vec<u8> = init.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");
        let r1 = decoded.blocking_recv().expect("r1");
        assert_eq!(r1.transition, Some(PassthroughTransition::Active));

        channel.switch_to_server_decode(None);
        let sw = decoded.blocking_recv().expect("switch");
        assert_eq!(
            sw.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );

        // Server confirms V10.7 and recreates surfaces without resending ResetGraphics.
        let post_confirm = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                &CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                },
            )),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            paint(rect(4, 4, 12, 12), [77, 88, 99]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let post_bytes: Vec<u8> = post_confirm
            .iter()
            .flat_map(|p| encode_vec(p).unwrap())
            .collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&post_bytes))
            .expect("post");
        let r_post = decoded.blocking_recv().expect("post res");
        let frames = r_post.frames.expect("frames");
        assert_eq!(frames.resized, None);
        let mut disp = display(64, 48);
        frames.draw(&mut disp);
        assert_eq!(pixel(&disp, 8, 8), [77, 88, 99]);
    }

    /// The server's confirmation with the output, a mapped surface and one
    /// painted frame, as one channel message.
    fn confirmed_frame(frame_id: u32, with_reset_graphics: bool, color: [u8; 3]) -> Vec<u8> {
        let mut pdus = vec![GfxPdu::CapabilitiesConfirm(
            CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::SMALL_CACHE,
            }),
        )];
        if with_reset_graphics {
            pdus.push(GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }));
        }
        pdus.extend([
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(frame_id),
            paint(rect(0, 0, 8, 8), color),
            GfxPdu::EndFrame(EndFramePdu { frame_id }),
        ]);
        let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        zgfx::wrap_uncompressed(&bytes)
    }

    #[test]
    fn server_decode_goes_back_to_passthrough_with_a_protocol_reset() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        channel
            .process(CHANNEL, &confirmed_frame(1, true, [1, 2, 3]))
            .expect("process");
        let first = decoded.blocking_recv().expect("first");
        assert_eq!(first.transition, Some(PassthroughTransition::Active));

        // A viewer joins: the channel decodes on the server side.
        channel.switch_to_server_decode(None);
        let fallback = decoded.blocking_recv().expect("fallback");
        assert_eq!(
            fallback.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );
        channel
            .process(CHANNEL, &confirmed_frame(1, false, [77, 88, 99]))
            .expect("server decode");
        let drawn = decoded.blocking_recv().expect("drawn");
        assert!(drawn.frames.is_some());
        assert!(drawn.passthrough.is_empty());

        // The viewer has left: the confirmed capabilities are advertised
        // again, and nothing changes until the server confirms them.
        channel.switch_to_passthrough();
        let asked = decoded.blocking_recv().expect("asked");
        assert_eq!(asked.transition, Some(PassthroughTransition::Returning));
        let advertised = decode(asked.replies.expect("replies"));
        let [GfxPdu::CapabilitiesAdvertise(advertise)] = advertised.as_slice() else {
            panic!("expected one CapabilitiesAdvertise, got {advertised:?}");
        };
        assert_eq!(advertise.0.len(), 1);
        assert!(matches!(
            advertise.0[0].parsed(),
            Ok(Some(CapabilitySet::V10_7 { .. }))
        ));

        // The server confirms without a ResetGraphics of its own and sends
        // the surfaces and a whole frame, which now pass through.
        channel
            .process(CHANNEL, &confirmed_frame(1, false, [9, 8, 7]))
            .expect("passthrough again");
        let back = decoded.blocking_recv().expect("back");
        assert_eq!(back.transition, Some(PassthroughTransition::Active));
        assert!(back.frames.is_none());
        assert_eq!(back.passthrough.len(), 1);
        assert_eq!(back.frame_acks.len(), 1);

        // And a viewer who joins again gets server-side decoding once more.
        channel.switch_to_server_decode(Some((64, 48)));
        let again = decoded.blocking_recv().expect("again");
        assert_eq!(
            again.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );
        channel
            .process(CHANNEL, &confirmed_frame(1, false, [50, 60, 70]))
            .expect("server decode again");
        let frames = decoded
            .blocking_recv()
            .expect("frames again")
            .frames
            .expect("frames");
        let mut disp = display(64, 48);
        frames.draw(&mut disp);
        assert_eq!(pixel(&disp, 4, 4), [50, 60, 70]);
    }

    #[test]
    fn a_channel_without_h264_cannot_go_back_to_passthrough() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        // The server picked version 8: no H.264, so server-side decoding.
        let pdus = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE,
            })),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }),
        ];
        let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");
        let first = decoded.blocking_recv().expect("first");
        assert_eq!(
            first.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );

        channel.switch_to_passthrough();
        let answer = decoded.blocking_recv().expect("answer");
        assert_eq!(answer.transition, Some(PassthroughTransition::Unavailable));
        assert!(answer.replies.expect("replies").is_empty());
    }

    #[test]
    fn a_channel_that_is_still_negotiating_asks_to_be_asked_again() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        channel.switch_to_passthrough();
        let answer = decoded.blocking_recv().expect("answer");
        assert_eq!(answer.transition, Some(PassthroughTransition::Busy));
        assert!(answer.replies.expect("replies").is_empty());

        // The negotiation it was in the middle of goes on undisturbed.
        channel
            .process(CHANNEL, &confirmed_frame(1, true, [1, 2, 3]))
            .expect("process");
        let first = decoded.blocking_recv().expect("first");
        assert_eq!(first.transition, Some(PassthroughTransition::Active));
        assert_eq!(first.passthrough.len(), 1);
    }

    #[test]
    fn passthrough_switches_to_server_decode_using_fallback_output_size() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        // Server confirms V10.7 before sending ResetGraphics.
        let init = [GfxPdu::CapabilitiesConfirm(
            CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::SMALL_CACHE,
            }),
        )];
        let bytes: Vec<u8> = init.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");
        let r1 = decoded.blocking_recv().expect("r1");
        assert_eq!(r1.transition, Some(PassthroughTransition::Active));

        channel.switch_to_server_decode(Some((64, 48)));
        let sw = decoded.blocking_recv().expect("switch");
        assert_eq!(
            sw.transition,
            Some(PassthroughTransition::ServerDecode {
                needs_redraw: false
            })
        );

        let post_confirm = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE,
            })),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            paint(rect(2, 2, 10, 10), [11, 22, 33]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let post_bytes: Vec<u8> = post_confirm
            .iter()
            .flat_map(|p| encode_vec(p).unwrap())
            .collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&post_bytes))
            .expect("post");
        let r_post = decoded.blocking_recv().expect("post res");
        let frames = r_post.frames.expect("frames");
        assert_eq!(frames.resized, None);
        let mut disp = display(64, 48);
        frames.draw(&mut disp);
        assert_eq!(pixel(&disp, 6, 6), [11, 22, 33]);
    }

    #[test]
    fn passthrough_pre_v10_3_fallback_preserves_surfaces_and_requests_redraw() {
        let mut channel = GraphicsChannel::new(None, Arc::new(AtomicBool::new(true)));
        let mut decoded = channel.take_decoded().expect("results");
        channel.start(CHANNEL).expect("start");

        let init = [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                &CapabilitySet::V10_2 {
                    flags: CapabilitiesV10Flags::SMALL_CACHE,
                },
            )),
            GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 64,
                height: 48,
                monitors: Vec::new(),
            }),
            GfxPdu::CreateSurface(CreateSurfacePdu {
                surface_id: SURFACE,
                width: 64,
                height: 48,
                pixel_format: PixelFormat::XRgb,
            }),
            GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                surface_id: SURFACE,
                output_origin_x: 0,
                output_origin_y: 0,
            }),
            start_frame(1),
            paint(rect(0, 0, 8, 8), [1, 2, 3]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
        ];
        let bytes: Vec<u8> = init.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
            .expect("process");
        let r1 = decoded.blocking_recv().expect("r1");
        assert_eq!(r1.transition, Some(PassthroughTransition::Active));

        channel.switch_to_server_decode(None);
        let sw = decoded.blocking_recv().expect("switch");
        assert_eq!(
            sw.transition,
            Some(PassthroughTransition::ServerDecode { needs_redraw: true })
        );
        assert!(sw.replies.expect("no protocol reset").is_empty());

        // Server redraws onto the existing surface without protocol reset.
        let redraw = [
            start_frame(2),
            paint(rect(4, 4, 12, 12), [55, 66, 77]),
            GfxPdu::EndFrame(EndFramePdu { frame_id: 2 }),
        ];
        let redraw_bytes: Vec<u8> = redraw.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        channel
            .process(CHANNEL, &zgfx::wrap_uncompressed(&redraw_bytes))
            .expect("redraw");
        let r_redraw = decoded.blocking_recv().expect("redraw res");
        let frames = r_redraw.frames.expect("frames");
        assert_eq!(frames.resized, None);
        let mut disp = display(64, 48);
        frames.draw(&mut disp);
        assert_eq!(pixel(&disp, 8, 8), [55, 66, 77]);
    }

    #[test]
    fn with_a_decoder_every_version_is_advertised() {
        let Some(decoder) = crate::video::h264_decoder() else {
            return;
        };
        let mut channel = Pipeline::new(Some(decoder), false);
        let sets = advertised(&mut channel);
        // The server takes the newest it knows; all of 10.x imply AVC444.
        assert_eq!(sets.first().map(version), Some("10.7"));
        assert!(sets.iter().any(|set| version(set) == "8.1"));
        assert_eq!(sets.last().map(version), Some("8"));
    }

    #[test]
    fn a_frame_reaches_the_display_where_its_surface_is_mapped() {
        let mut channel = channel_with_surface(None, (64, 48), (16, 8), (20, 10));
        let mut display = display(64, 48);
        // The size the display already has is reported, nothing drawn yet.
        let reset = channel.take_frames().expect("reset");
        assert_eq!(reset.resized, Some((64, 48)));
        reset.draw(&mut display);

        let replies = send(
            &mut channel,
            &[start_frame(1), paint(rect(4, 2, 8, 4), [200, 100, 50])],
        );
        // Nothing is acknowledged or shown before the frame ends.
        assert!(replies.is_empty());
        assert!(channel.take_frames().is_none());

        let replies = send(
            &mut channel,
            &[GfxPdu::EndFrame(EndFramePdu { frame_id: 1 })],
        );
        let [GfxPdu::FrameAcknowledge(ack)] = replies.as_slice() else {
            panic!("expected an acknowledgement, got {replies:?}");
        };
        assert_eq!((ack.frame_id, ack.total_frames_decoded), (1, 1));

        let frames = channel.take_frames().expect("a frame");
        assert_eq!(frames.resized, None);
        frames.draw(&mut display);
        // Surface (4, 2) is output (24, 12).
        assert_eq!(pixel(&display, 24, 12), [200, 100, 50]);
        assert_eq!(pixel(&display, 27, 13), [200, 100, 50]);
        for (x, y) in [(23, 12), (28, 12), (24, 11), (24, 14), (4, 2)] {
            assert_eq!(pixel(&display, x, y), [0, 0, 0], "({x}, {y})");
        }
        // Taken once.
        assert!(channel.take_frames().is_none());
        assert_eq!(channel.metrics.total_frames, 1);
    }

    #[test]
    fn fills_copies_and_the_cache_are_composed_before_the_display() {
        let mut channel = channel_with_surface(None, (64, 48), (32, 16), (8, 4));
        let mut display = display(64, 48);
        let red = Color {
            b: 0,
            g: 0,
            r: 255,
            xa: 0xFF,
        };
        send(
            &mut channel,
            &[
                start_frame(1),
                GfxPdu::SolidFill(SolidFillPdu {
                    surface_id: SURFACE,
                    fill_pixel: red,
                    rectangles: vec![rect(0, 0, 4, 4)],
                }),
                // The red square again at (8, 0), copied within the surface.
                GfxPdu::SurfaceToSurface(SurfaceToSurfacePdu {
                    source_surface_id: SURFACE,
                    destination_surface_id: SURFACE,
                    source_rectangle: rect(0, 0, 4, 4),
                    destination_points: vec![Point { x: 8, y: 0 }],
                }),
                // And once more at (16, 8), through the bitmap cache.
                GfxPdu::SurfaceToCache(SurfaceToCachePdu {
                    surface_id: SURFACE,
                    cache_key: 42,
                    cache_slot: 1,
                    source_rectangle: rect(0, 0, 4, 4),
                }),
                GfxPdu::CacheToSurface(CacheToSurfacePdu {
                    cache_slot: 1,
                    surface_id: SURFACE,
                    destination_points: vec![Point { x: 16, y: 8 }],
                }),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        channel.take_frames().expect("a frame").draw(&mut display);
        for (x, y) in [(8, 4), (11, 7), (16, 4), (19, 7), (24, 12), (27, 15)] {
            assert_eq!(pixel(&display, x, y), [255, 0, 0], "({x}, {y})");
        }
        for (x, y) in [(12, 4), (20, 4), (8, 8), (28, 12), (0, 0)] {
            assert_eq!(pixel(&display, x, y), [0, 0, 0], "({x}, {y})");
        }
    }

    #[test]
    fn a_surface_that_is_not_on_the_output_shows_nothing() {
        let mut channel = channel_with_surface(None, (64, 48), (16, 8), (0, 0));
        // The mapped surface appears with the first frame, empty as it is.
        send(
            &mut channel,
            &[
                start_frame(1),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        let mut display = display(64, 48);
        display.fill(0, 0, 64, 48, [7, 7, 7, 255]);
        channel.take_frames().expect("mapping").draw(&mut display);
        assert_eq!(pixel(&display, 15, 7), [0, 0, 0]);
        assert_eq!(pixel(&display, 16, 7), [7, 7, 7]);

        send(
            &mut channel,
            &[
                GfxPdu::CreateSurface(CreateSurfacePdu {
                    surface_id: SURFACE + 1,
                    width: 16,
                    height: 8,
                    pixel_format: PixelFormat::XRgb,
                }),
                start_frame(2),
                GfxPdu::SolidFill(SolidFillPdu {
                    surface_id: SURFACE + 1,
                    fill_pixel: Color {
                        b: 9,
                        g: 9,
                        r: 9,
                        xa: 0xFF,
                    },
                    rectangles: vec![rect(0, 0, 16, 8)],
                }),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 2 }),
            ],
        );
        assert!(channel.take_frames().is_none());
        assert_eq!(channel.metrics.total_frames, 2);
    }

    #[test]
    fn a_new_output_size_is_reported_once() {
        let mut channel = channel_with_surface(None, (64, 48), (16, 8), (0, 0));
        channel.take_frames();
        send(
            &mut channel,
            &[GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 128,
                height: 96,
                monitors: Vec::new(),
            })],
        );
        let frames = channel.take_frames().expect("the new size");
        assert_eq!(frames.resized, Some((128, 96)));
        assert!(channel.take_frames().is_none());
    }

    #[test]
    fn pixels_are_counted_by_codec() {
        let mut channel = channel_with_surface(None, (64, 48), (16, 8), (0, 0));
        send(
            &mut channel,
            &[
                start_frame(1),
                paint(rect(0, 0, 4, 2), [1, 2, 3]),
                paint(rect(0, 0, 2, 2), [4, 5, 6]),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        let tally = channel.tally.lock().unwrap();
        assert_eq!(tally.pixels[UNCOMPRESSED], 12);
        assert_eq!(tally.pixels.iter().sum::<u64>(), 12);
    }

    /// An H.264 encoder to make a test stream with, matching the decoder
    /// [`crate::video::h264_decoder`] returns in this build.
    fn h264_encoder(width: u32, height: u32) -> Option<Box<dyn crate::video::VideoEncoder>> {
        use crate::video::{Backend, EncoderConfig, VideoCodec};
        #[cfg(target_os = "macos")]
        let backend = Some(Backend::VideoToolbox(VideoCodec::H264));
        #[cfg(all(not(target_os = "macos"), feature = "openh264"))]
        let backend = Some(Backend::OpenH264);
        #[cfg(all(not(target_os = "macos"), not(feature = "openh264")))]
        let backend: Option<Backend> = None;
        let config = EncoderConfig {
            codec: VideoCodec::H264,
            width,
            height,
            fps: 30,
            bitrate_kbps: 4000,
        };
        Some(backend?.create(&config).expect("H.264 encoder"))
    }

    #[test]
    fn an_avc420_frame_is_decoded_into_the_display() {
        const WIDTH: u16 = 320;
        const HEIGHT: u16 = 240;
        const ORIGIN: (u32, u32) = (32, 16);
        let (Some(decoder), Some(mut encoder)) = (
            crate::video::h264_decoder(),
            h264_encoder(u32::from(WIDTH), u32::from(HEIGHT)),
        ) else {
            return;
        };
        // A grey ramp from left to right.
        let grey = |x: u32| (40 + x / 2) as u8;
        let rgba: Vec<u8> = (0..u32::from(WIDTH) * u32::from(HEIGHT))
            .flat_map(|i| {
                let level = grey(i % u32::from(WIDTH));
                [level, level, level, 255]
            })
            .collect();
        let access_unit = encoder.encode(&rgba, true).expect("encode").data;

        let mut channel = channel_with_surface(Some(decoder), (400, 300), (WIDTH, HEIGHT), ORIGIN);
        let mut display = display(400, 300);
        // Only the right half of the picture is declared as changed.
        let changed = Avc420Region::new(WIDTH / 2, 0, WIDTH, HEIGHT, 22, 100);
        send(
            &mut channel,
            &[
                start_frame(1),
                GfxPdu::WireToSurface1(WireToSurface1Pdu {
                    surface_id: SURFACE,
                    codec_id: Codec1Type::Avc420,
                    pixel_format: PixelFormat::XRgb,
                    destination_rectangle: rect(WIDTH / 2, 0, WIDTH, HEIGHT),
                    bitmap_data: encode_avc420_bitmap_stream(&[changed], &access_unit),
                }),
                GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
            ],
        );
        channel.take_frames().expect("a frame").draw(&mut display);

        // The encoders write limited range and the pipeline reads full
        // range, as its servers send it: a grey level comes back as its
        // limited-range code.
        let expected = |x: u32| 16.0 + f64::from(grey(x)) * 219.0 / 255.0;
        for x in (u32::from(WIDTH) / 2 + 8..u32::from(WIDTH) - 8).step_by(24) {
            let [r, g, b] = pixel(&display, ORIGIN.0 + x, ORIGIN.1 + 100);
            for channel in [r, g, b] {
                let off = (f64::from(channel) - expected(x)).abs();
                assert!(off < 6.0, "x {x}: {channel} instead of {:.0}", expected(x));
            }
        }
        // The left half was not in the changed region.
        assert_eq!(pixel(&display, ORIGIN.0 + 80, ORIGIN.1 + 100), [0, 0, 0]);
        assert_eq!(
            channel.tally.lock().unwrap().pixels[AVC420],
            u64::from(WIDTH / 2) * u64::from(HEIGHT)
        );
        assert_eq!(channel.dropped_updates(), 0);
    }

    fn synthetic_progressive_pdu(
        tiles_wide: u16,
        tiles_high: u16,
        tile_count: usize,
        flags: u8,
        include_context: bool,
    ) -> GfxPdu {
        use ironrdp_egfx::pdu::{Codec2Type, WireToSurface2Pdu};
        use ironrdp_graphics::progressive::{COEFFICIENTS_PER_COMPONENT, encode_first_pass};
        use ironrdp_pdu::codecs::rfx::RfxRectangle;
        use ironrdp_pdu::codecs::rfx::progressive::{
            ComponentCodecQuant, ProgressiveBlock, ProgressiveCodecQuant, ProgressiveContextPdu,
            ProgressiveFrameBeginPdu, ProgressiveFrameEndPdu, ProgressiveRegion,
            ProgressiveSyncPdu, ProgressiveTile, TileSimple, encode_progressive_stream,
        };

        let base_quant = ComponentCodecQuant::LOSSLESS;
        let prog_quant = ComponentCodecQuant::LOSSLESS;
        let mut encoded_tiles = Vec::with_capacity(tile_count);
        for idx in 0..tile_count {
            let tx = (idx % usize::from(tiles_wide)) as u16;
            let ty = (idx / usize::from(tiles_wide)) as u16;
            let val = ((idx * 17 + 23) % 90) as i16 - 45;
            let mut comps = [[val; COEFFICIENTS_PER_COMPONENT]; 3];
            let mut y_buf = vec![0u8; 8192];
            let mut cb_buf = vec![0u8; 8192];
            let mut cr_buf = vec![0u8; 8192];
            let y_len =
                encode_first_pass(&mut comps[0], &mut y_buf, &base_quant, &prog_quant, true)
                    .expect("encode Y");
            let cb_len =
                encode_first_pass(&mut comps[1], &mut cb_buf, &base_quant, &prog_quant, true)
                    .expect("encode Cb");
            let cr_len =
                encode_first_pass(&mut comps[2], &mut cr_buf, &base_quant, &prog_quant, true)
                    .expect("encode Cr");
            y_buf.truncate(y_len);
            cb_buf.truncate(cb_len);
            cr_buf.truncate(cr_len);
            encoded_tiles.push((tx, ty, y_buf, cb_buf, cr_buf));
        }

        let tiles: Vec<ProgressiveTile<'_>> = encoded_tiles
            .iter()
            .map(|(tx, ty, y_data, cb_data, cr_data)| {
                ProgressiveTile::Simple(TileSimple {
                    quant_idx_y: 0,
                    quant_idx_cb: 0,
                    quant_idx_cr: 0,
                    x_idx: *tx,
                    y_idx: *ty,
                    flags,
                    y_data,
                    cb_data,
                    cr_data,
                    tail_data: &[],
                })
            })
            .collect();

        let mut blocks = vec![ProgressiveBlock::Sync(ProgressiveSyncPdu)];
        if include_context {
            blocks.push(ProgressiveBlock::Context(ProgressiveContextPdu {
                context_id: 0,
                tile_size: 0x0040,
                flags: 0,
            }));
        }
        blocks.extend([
            ProgressiveBlock::FrameBegin(ProgressiveFrameBeginPdu {
                frame_index: 0,
                region_count: 1,
            }),
            ProgressiveBlock::Region(ProgressiveRegion {
                tile_size: 0x40,
                rects: vec![RfxRectangle {
                    x: 0,
                    y: 0,
                    width: tiles_wide * TILE_DIM,
                    height: tiles_high * TILE_DIM,
                }],
                quant_vals: vec![base_quant],
                quant_prog_vals: Vec::<ProgressiveCodecQuant>::new(),
                flags: 1, // RFX_DWT_REDUCE_EXTRAPOLATE
                tiles,
            }),
            ProgressiveBlock::FrameEnd(ProgressiveFrameEndPdu),
        ]);

        let bitmap_data = encode_progressive_stream(&blocks).expect("encode progressive stream");
        GfxPdu::WireToSurface2(WireToSurface2Pdu {
            surface_id: SURFACE,
            codec_id: Codec2Type::RemoteFxProgressive,
            codec_context_id: 7,
            pixel_format: PixelFormat::XRgb,
            bitmap_data,
        })
    }

    #[test]
    fn pool_progressive_executor_matches_inline_and_survives_reset() {
        let pool = Arc::new(
            rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .expect("build test pool"),
        );

        let w = 4 * u32::from(TILE_DIM);
        let h = 4 * u32::from(TILE_DIM);

        for tile_count in [2usize, 16usize] {
            let pdu1 = synthetic_progressive_pdu(4, 4, tile_count, 0, true);
            let pdu2 = synthetic_progressive_pdu(
                4,
                4,
                tile_count,
                ironrdp_pdu::codecs::rfx::progressive::TILE_FLAG_DIFFERENCE,
                false,
            );

            // ServerDecode parity: inline vs PoolTileExecutor
            let mut seq_channel = channel_with_surface(None, (w, h), (w as u16, h as u16), (0, 0));
            let mut par_channel = channel_with_surface(None, (w, h), (w as u16, h as u16), (0, 0));
            if let PipelineMode::ServerDecode(state) = &mut seq_channel.mode {
                state.client = GraphicsPipelineClient::new(
                    Box::new(PipelineEvents {
                        tally: Arc::clone(&seq_channel.tally),
                        pixels: CODECS
                            .map(|c| counter!("molcajeted_rdp_gfx_pixels_total", "codec" => c)),
                        progressive: false,
                    }),
                    None,
                );
                let _ = state.client.start(CHANNEL);
                let confirmed = CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                };
                send(
                    &mut seq_channel,
                    &[
                        GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
                        GfxPdu::ResetGraphics(ResetGraphicsPdu {
                            width: w,
                            height: h,
                            monitors: Vec::new(),
                        }),
                        GfxPdu::CreateSurface(CreateSurfacePdu {
                            surface_id: SURFACE,
                            width: w as u16,
                            height: h as u16,
                            pixel_format: PixelFormat::XRgb,
                        }),
                        GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                            surface_id: SURFACE,
                            output_origin_x: 0,
                            output_origin_y: 0,
                        }),
                    ],
                );
            }
            if let PipelineMode::ServerDecode(state) = &mut par_channel.mode {
                state.client = GraphicsPipelineClient::new(
                    Box::new(PipelineEvents {
                        tally: Arc::clone(&par_channel.tally),
                        pixels: CODECS
                            .map(|c| counter!("molcajeted_rdp_gfx_pixels_total", "codec" => c)),
                        progressive: false,
                    }),
                    None,
                )
                .with_progressive_tile_executor(Box::new(PoolTileExecutor {
                    pool: Arc::clone(&pool),
                    threshold: PROGRESSIVE_PARALLEL_THRESHOLD,
                }));
                let _ = state.client.start(CHANNEL);
                let confirmed = CapabilitySet::V10_7 {
                    flags: CapabilitiesV107Flags::SMALL_CACHE,
                };
                send(
                    &mut par_channel,
                    &[
                        GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
                        GfxPdu::ResetGraphics(ResetGraphicsPdu {
                            width: w,
                            height: h,
                            monitors: Vec::new(),
                        }),
                        GfxPdu::CreateSurface(CreateSurfacePdu {
                            surface_id: SURFACE,
                            width: w as u16,
                            height: h as u16,
                            pixel_format: PixelFormat::XRgb,
                        }),
                        GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
                            surface_id: SURFACE,
                            output_origin_x: 0,
                            output_origin_y: 0,
                        }),
                    ],
                );
            }
            let _ = seq_channel.take_frames();
            let _ = par_channel.take_frames();

            let mut seq_disp = display(w, h);
            let mut par_disp = display(w, h);
            for (fid, pdu) in [(1, pdu1.clone()), (2, pdu2.clone())] {
                send(
                    &mut seq_channel,
                    &[
                        start_frame(fid),
                        pdu.clone(),
                        GfxPdu::EndFrame(EndFramePdu { frame_id: fid }),
                    ],
                );
                send(
                    &mut par_channel,
                    &[
                        start_frame(fid),
                        pdu,
                        GfxPdu::EndFrame(EndFramePdu { frame_id: fid }),
                    ],
                );
                seq_channel
                    .take_frames()
                    .expect("seq frame")
                    .draw(&mut seq_disp);
                par_channel
                    .take_frames()
                    .expect("par frame")
                    .draw(&mut par_disp);
                assert_eq!(seq_disp.framebuffer(), par_disp.framebuffer());
            }

            // Passthrough parity + protocol reset survival
            let confirmed = CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::SMALL_CACHE,
            };
            let mut pt_seq = PassthroughState::new(confirmed.clone());
            pt_seq.progressive = ProgressiveDecoder::new();
            let mut pt_par = PassthroughState::new(confirmed.clone());
            pt_par.progressive = ProgressiveDecoder::with_executor(Box::new(PoolTileExecutor {
                pool: Arc::clone(&pool),
                threshold: PROGRESSIVE_PARALLEL_THRESHOLD,
            }));

            let setup = |pt: &mut PassthroughState| {
                let mut m = PipelineMetrics::new(Arc::new(Mutex::new(Tally::default())));
                let mut t = None;
                for pdu in [
                    GfxPdu::CreateSurface(CreateSurfacePdu {
                        surface_id: SURFACE,
                        width: w as u16,
                        height: h as u16,
                        pixel_format: PixelFormat::XRgb,
                    }),
                    GfxPdu::StartFrame(StartFramePdu {
                        timestamp: Timestamp {
                            milliseconds: 0,
                            seconds: 0,
                            minutes: 0,
                            hours: 0,
                        },
                        frame_id: 1,
                    }),
                    pdu1.clone(),
                    GfxPdu::EndFrame(EndFramePdu { frame_id: 1 }),
                ] {
                    pt.handle_pdu(pdu, &mut m, &mut t).expect("pt pdu");
                }
                std::mem::take(&mut pt.completed_frames)
            };
            let f_seq = setup(&mut pt_seq);
            let f_par = setup(&mut pt_par);
            assert_eq!(f_seq.len(), f_par.len());
            assert_eq!(f_seq[0].ops, f_par[0].ops);

            // Protocol reset clears progressive state while preserving executor.
            let _ = pt_par.prepare_protocol_reset().expect("reset");
            let mut m = PipelineMetrics::new(Arc::new(Mutex::new(Tally::default())));
            let mut t = None;
            pt_par
                .handle_pdu(
                    GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
                    &mut m,
                    &mut t,
                )
                .expect("confirm");
            let f_par_after = setup(&mut pt_par);
            assert_eq!(f_seq[0].ops, f_par_after[0].ops);
        }
    }

    #[test]
    fn encode_threads_one_leaves_progressive_decoder_inline() {
        // Test the helper logic directly via set_encode_threads guarded cleanly.
        let prev_pool = crate::display::shared_pool().is_some();
        crate::display::set_encode_threads(1);
        assert!(progressive_tile_executor().is_none());
        crate::display::set_encode_threads(0);
        if prev_pool {
            assert!(progressive_tile_executor().is_some());
        }
    }

    // --- Decoding on the side for the users who joined ---

    /// Decodes nothing: the tests paint with uncompressed commands.
    struct NoH264;

    impl ironrdp_egfx::decode::H264Decoder for NoH264 {
        fn decode(
            &mut self,
            _data: &[u8],
        ) -> ironrdp_egfx::decode::DecoderResult<ironrdp_egfx::decode::DecodedFrame> {
            Err(ironrdp_egfx::decode::DecoderError::msg("no H.264 in tests"))
        }
    }

    fn no_h264() -> Option<PipelineDecoder> {
        Some(PipelineDecoder {
            name: "none",
            decoder: Box::new(NoH264),
        })
    }

    fn shared_setup() -> Setup {
        Setup {
            pacing: crate::display::Pacing::DESKTOP,
            lossless: true,
            video: false,
        }
    }

    /// A passthrough channel that has shown its first frame.
    fn passthrough_pipeline() -> Pipeline {
        let mut channel = Pipeline::new(None, true);
        channel.start(CHANNEL).expect("start");
        channel
            .process(CHANNEL, &confirmed_frame(1, true, [1, 2, 3]))
            .expect("process");
        assert_eq!(channel.take_passthrough().0.len(), 1);
        assert_eq!(
            channel.take_transition(),
            Some(PassthroughTransition::Active)
        );
        channel
    }

    /// One frame of an uncompressed picture, as a channel message.
    fn plain_frame(frame_id: u32, color: [u8; 3]) -> Vec<u8> {
        let pdus = [
            start_frame(frame_id),
            paint(rect(0, 0, 8, 8), color),
            GfxPdu::EndFrame(EndFramePdu { frame_id }),
        ];
        let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
        zgfx::wrap_uncompressed(&bytes)
    }

    /// Waits for the side decoder's thread to have given the shared screen
    /// this pixel.
    fn wait_for_shared_pixel(shared: &Shared, (x, y): (u32, u32), expected: [u8; 3]) {
        for _ in 0..500 {
            let (width, _, pixels) = shared.screen_for_test();
            if width > 0 {
                let at = ((y * width + x) * 4) as usize;
                if pixels[at..at + 3] == expected {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the shared screen never showed {expected:?} at ({x}, {y})");
    }

    fn only_advertisement(replies: Vec<DvcMessage>) {
        let replies = decode(replies);
        assert!(
            matches!(replies.as_slice(), [GfxPdu::CapabilitiesAdvertise(_)]),
            "{replies:?}"
        );
    }

    #[tokio::test]
    async fn passthrough_sidecar_decodes_for_viewers_while_keeping_passthrough_active() {
        let owner = crate::share::Owner::register("$gfx-sidecar-decodes", "rdp", &[]);
        owner
            .run(async {
                let shared = crate::share::current().expect("owner's connection");
                let _viewer = shared.join_for_test();
                let mut channel = passthrough_pipeline();

                let (replies, transition) = channel
                    .start_sidecar_with(
                        CHANNEL,
                        shared.clone(),
                        shared_setup(),
                        Some((64, 48)),
                        no_h264(),
                    )
                    .expect("started");
                assert_eq!(transition, None);
                only_advertisement(replies);

                // The server confirms without an output size of its own: the
                // side decoder has the one it was given.
                channel
                    .process(CHANNEL, &confirmed_frame(2, false, [9, 8, 7]))
                    .expect("process");
                let (frames, acks) = channel.take_passthrough();
                assert_eq!((frames.len(), acks.len()), (1, 1));
                assert_eq!(
                    channel.take_transition(),
                    Some(PassthroughTransition::Active)
                );
                wait_for_shared_pixel(&shared, (4, 4), [9, 8, 7]);
                let (width, height, _) = shared.screen_for_test();
                assert_eq!((width, height), (64, 48));

                // Ending it leaves the owner's stream as it is: no reset, no
                // transition.
                channel.stop_sidecar();
                channel
                    .process(CHANNEL, &plain_frame(3, [5, 5, 5]))
                    .expect("process");
                assert_eq!(channel.take_passthrough().0.len(), 1);
                assert_eq!(channel.take_transition(), None);
                assert!(matches!(channel.mode, PipelineMode::Passthrough(_)));
            })
            .await;
    }

    #[tokio::test]
    async fn passthrough_sidecar_falls_back_without_protocol_reset_or_decoder() {
        let owner = crate::share::Owner::register("$gfx-sidecar-fallback", "rdp", &[]);
        owner
            .run(async {
                let shared = crate::share::current().expect("owner's connection");

                // No H.264 decoder to decode with.
                let mut channel = passthrough_pipeline();
                let (replies, transition) = channel
                    .start_sidecar_with(
                        CHANNEL,
                        shared.clone(),
                        shared_setup(),
                        Some((64, 48)),
                        None,
                    )
                    .expect("falls back");
                only_advertisement(replies);
                assert_eq!(
                    transition,
                    Some(PassthroughTransition::ServerDecode {
                        needs_redraw: false
                    })
                );
                assert!(matches!(channel.mode, PipelineMode::ServerDecode(_)));

                // A server whose version has no protocol reset.
                let mut channel = Pipeline::new(None, true);
                channel.start(CHANNEL).expect("start");
                let pdus = [
                    GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(
                        &CapabilitySet::V10_2 {
                            flags: CapabilitiesV10Flags::SMALL_CACHE,
                        },
                    )),
                    GfxPdu::ResetGraphics(ResetGraphicsPdu {
                        width: 64,
                        height: 48,
                        monitors: Vec::new(),
                    }),
                    GfxPdu::CreateSurface(CreateSurfacePdu {
                        surface_id: SURFACE,
                        width: 64,
                        height: 48,
                        pixel_format: PixelFormat::XRgb,
                    }),
                ];
                let bytes: Vec<u8> = pdus.iter().flat_map(|p| encode_vec(p).unwrap()).collect();
                channel
                    .process(CHANNEL, &zgfx::wrap_uncompressed(&bytes))
                    .expect("process");
                assert_eq!(
                    channel.take_transition(),
                    Some(PassthroughTransition::Active)
                );
                let (_, transition) = channel
                    .start_sidecar_with(CHANNEL, shared, shared_setup(), Some((64, 48)), no_h264())
                    .expect("falls back");
                assert_eq!(
                    transition,
                    Some(PassthroughTransition::ServerDecode { needs_redraw: true })
                );
            })
            .await;
    }

    #[tokio::test]
    async fn passthrough_sidecar_resyncs_on_protocol_reset() {
        let owner = crate::share::Owner::register("$gfx-sidecar-reset", "rdp", &[]);
        owner
            .run(async {
                let shared = crate::share::current().expect("owner's connection");
                let _viewer = shared.join_for_test();
                let mut channel = passthrough_pipeline();
                channel
                    .start_sidecar_with(
                        CHANNEL,
                        shared.clone(),
                        shared_setup(),
                        Some((64, 48)),
                        no_h264(),
                    )
                    .expect("started");
                channel
                    .process(CHANNEL, &confirmed_frame(2, false, [9, 8, 7]))
                    .expect("process");
                wait_for_shared_pixel(&shared, (4, 4), [9, 8, 7]);
                assert_eq!(channel.take_passthrough().0.len(), 1);
                channel.take_transition();

                // The owner's client asks for everything again: the side
                // decoder starts over with it.
                let (replies, transition) =
                    channel.request_protocol_reset(CHANNEL).expect("a reset");
                assert_eq!(transition, None);
                only_advertisement(replies);
                channel
                    .process(CHANNEL, &confirmed_frame(3, true, [50, 60, 70]))
                    .expect("process");
                assert_eq!(channel.take_passthrough().0.len(), 1);
                assert_eq!(
                    channel.take_transition(),
                    Some(PassthroughTransition::Active)
                );
                wait_for_shared_pixel(&shared, (4, 4), [50, 60, 70]);
            })
            .await;
    }

    #[tokio::test]
    async fn passthrough_sidecar_falls_back_on_sidecar_failure() {
        let owner = crate::share::Owner::register("$gfx-sidecar-failure", "rdp", &[]);
        owner
            .run(async {
                let shared = crate::share::current().expect("owner's connection");
                let _viewer = shared.join_for_test();
                let mut channel = passthrough_pipeline();
                channel
                    .start_sidecar_with(CHANNEL, shared, shared_setup(), Some((64, 48)), no_h264())
                    .expect("started");
                let PipelineMode::Passthrough(state) = &channel.mode else {
                    panic!("passthrough");
                };
                state
                    .sidecar
                    .as_ref()
                    .expect("a side decoder")
                    .failed
                    .store(true, Ordering::Release);

                // The next message finds it failed: the server decodes for
                // everyone from there.
                let replies = channel
                    .process(CHANNEL, &plain_frame(2, [1, 1, 1]))
                    .expect("process");
                only_advertisement(replies);
                assert_eq!(
                    channel.take_transition(),
                    Some(PassthroughTransition::ServerDecode {
                        needs_redraw: false
                    })
                );
                assert!(matches!(channel.mode, PipelineMode::ServerDecode(_)));
            })
            .await;
    }
}
