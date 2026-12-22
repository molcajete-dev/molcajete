//! Client-side MS-RDPEGFX H.264 passthrough decoding (`video/x-molcajete-egfx-h264-v1`).
//!
//! Server-encoded AVC420 and AVC444/AVC444v2 access units are decoded by a
//! single WebCodecs `VideoDecoder`, copied as raw YUV 4:2:0 planes via
//! `VideoFrame.copyTo()`, and handed to [`crate::display::Display`] so
//! WebGL2 shaders perform exact MS-RDPEGFX color conversion and AVC444 view
//! combination on the GPU.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use molcajete_protocol::egfx_stream::{Avc444Version, Avc444View, EgfxOp, Rect16};

type BufferPool = Rc<RefCell<BufferPoolInner>>;

#[derive(Default)]
struct BufferPoolInner {
    buffers: Vec<js_sys::Uint8Array>,
    closed: Cell<bool>,
}

/// Pooled JS `Uint8Array` holding raw `VideoFrame.copyTo()` bytes without
/// copying them into WASM linear memory. Returned to the pool when dropped.
pub struct PooledYuvBuffer {
    buf: Option<js_sys::Uint8Array>,
    len: usize,
    pool: BufferPool,
}

impl std::fmt::Debug for PooledYuvBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledYuvBuffer")
            .field("len", &self.len)
            .finish()
    }
}

impl Drop for PooledYuvBuffer {
    fn drop(&mut self) {
        if let Some(buf) = self.buf.take() {
            let mut inner = self.pool.borrow_mut();
            if !inner.closed.get() && inner.buffers.len() < 6 {
                inner.buffers.push(buf);
            }
        }
    }
}

/// Layout of raw decoded YUV 4:2:0 planes copied from a `VideoFrame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YuvFormat {
    Nv12,
    I420,
}

/// Raw YUV 4:2:0 planes copied out of WebCodecs without RGB conversion or
/// range clamping.
#[derive(Debug)]
pub struct YuvPlanes {
    pub format: YuvFormat,
    pub coded_width: u32,
    pub coded_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub y_offset: usize,
    pub y_stride: usize,
    pub u_offset: usize,
    pub u_stride: usize,
    pub v_offset: usize,
    pub v_stride: usize,
    data: PooledYuvBuffer,
}

impl YuvPlanes {
    pub fn slice(&self, offset: usize, len: usize) -> Option<js_sys::Uint8Array> {
        let end = offset.checked_add(len)?;
        if end > self.data.len {
            return None;
        }
        let buf = self.data.buf.as_ref()?;
        Some(buf.subarray(offset as u32, end as u32))
    }

    pub fn byte_len(&self) -> usize {
        self.data.len
    }
}

/// Queued EGFX operations executed in display order.
pub enum EgfxDisplayOp {
    ResetGraphics {
        width: u16,
        height: u16,
    },
    CreateSurface {
        surface_id: u16,
        width: u16,
        height: u16,
    },
    DeleteSurface {
        surface_id: u16,
    },
    MapSurface {
        surface_id: u16,
        origin_x: u16,
        origin_y: u16,
        target_width: u16,
        target_height: u16,
    },
    Avc420 {
        surface_id: u16,
        rects: Vec<Rect16>,
        slot: crate::display::ImageSlot,
    },
    Avc444 {
        surface_id: u16,
        version: Avc444Version,
        view: Avc444View,
        rects: Vec<Rect16>,
        slot: crate::display::ImageSlot,
    },
    SolidFill {
        surface_id: u16,
        rgba: [u8; 4],
        rects: Vec<Rect16>,
    },
    SurfaceToSurface {
        src_surface_id: u16,
        dst_surface_id: u16,
        src_rect: Rect16,
        dst_points: Vec<(u16, u16)>,
    },
    SurfaceToCache {
        surface_id: u16,
        cache_slot: u16,
        src_rect: Rect16,
    },
    CacheToSurface {
        cache_slot: u16,
        surface_id: u16,
        dst_points: Vec<(u16, u16)>,
    },
    EvictCache {
        cache_slot: u16,
    },
    BitmapZstd {
        surface_id: u16,
        rect: Rect16,
        data: Vec<u8>,
    },
    Commit,
    /// Releases EGFX GPU surfaces, cache, and plane textures when the stream ends.
    Reset,
}

/// Iterates NAL unit slices inside an Annex B byte stream.
fn annex_b_nals(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        while pos + 2 < data.len() {
            let start = if data[pos] == 0 && data[pos + 1] == 0 {
                if data[pos + 2] == 1 {
                    Some(pos + 3)
                } else if pos + 3 < data.len() && data[pos + 2] == 0 && data[pos + 3] == 1 {
                    Some(pos + 4)
                } else {
                    None
                }
            } else {
                None
            };
            let Some(nal_start) = start else {
                pos += 1;
                continue;
            };
            let mut end = nal_start;
            while end + 2 < data.len() {
                if data[end] == 0
                    && data[end + 1] == 0
                    && (data[end + 2] == 1
                        || (end + 3 < data.len() && data[end + 2] == 0 && data[end + 3] == 1))
                {
                    break;
                }
                end += 1;
            }
            if end + 2 >= data.len() {
                end = data.len();
            }
            pos = end;
            if nal_start < end {
                return Some(&data[nal_start..end]);
            }
        }
        None
    })
}

/// Extracts `avc1.PPCCLL` from the first SPS NAL (type 7) in an Annex B
/// H.264 access unit.
pub fn parse_sps_codec_string(annex_b: &[u8]) -> Option<String> {
    for nal in annex_b_nals(annex_b) {
        if (nal[0] & 0x1F) == 7 && nal.len() >= 4 {
            return Some(format!("avc1.{:02X}{:02X}{:02X}", nal[1], nal[2], nal[3]));
        }
    }
    None
}

/// Whether `annex_b` contains an IDR picture (NAL type 5) or SPS (NAL type 7).
pub fn is_idr_or_sps(annex_b: &[u8]) -> bool {
    annex_b_nals(annex_b).any(|nal| matches!(nal[0] & 0x1F, 5 | 7))
}

/// Unused in native unit builds; full WebCodecs decoder lives under `wasm32`.
#[allow(dead_code)]
fn _keep_op_used(_op: &EgfxOp) {}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use molcajete_protocol::egfx_stream::{
        EgfxOp, EgfxStreamReader, RECORD_LEN_BYTES, decode_record, parse_record_len,
    };
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    use super::{
        BufferPool, BufferPoolInner, EgfxDisplayOp, PooledYuvBuffer, YuvFormat, YuvPlanes,
        parse_sps_codec_string,
    };
    use crate::client::{WeakShared, with_inner};
    use crate::display::{ImageSlot, ImageState, QueuedImage};

    const FALLBACK_CODEC: &str = "avc1.640033";

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = VideoDecoder)]
        type JsVideoDecoder;

        #[wasm_bindgen(constructor, catch, js_class = "VideoDecoder")]
        fn new(init: &JsValue) -> Result<JsVideoDecoder, JsValue>;

        #[wasm_bindgen(method, catch)]
        fn configure(this: &JsVideoDecoder, config: &JsValue) -> Result<(), JsValue>;

        #[wasm_bindgen(method, catch)]
        fn decode(this: &JsVideoDecoder, chunk: &JsValue) -> Result<(), JsValue>;

        #[wasm_bindgen(method)]
        fn flush(this: &JsVideoDecoder) -> js_sys::Promise;

        #[wasm_bindgen(method, catch)]
        fn close(this: &JsVideoDecoder) -> Result<(), JsValue>;

        #[wasm_bindgen(js_name = EncodedVideoChunk)]
        type JsEncodedVideoChunk;

        #[wasm_bindgen(constructor, catch, js_class = "EncodedVideoChunk")]
        fn new(init: &JsValue) -> Result<JsEncodedVideoChunk, JsValue>;

        #[wasm_bindgen(js_name = VideoFrame)]
        type JsVideoFrame;

        #[wasm_bindgen(method, getter)]
        fn format(this: &JsVideoFrame) -> Option<String>;

        #[wasm_bindgen(method, getter, js_name = codedWidth)]
        fn coded_width(this: &JsVideoFrame) -> u32;

        #[wasm_bindgen(method, getter, js_name = codedHeight)]
        fn coded_height(this: &JsVideoFrame) -> u32;

        #[wasm_bindgen(method, getter, js_name = displayWidth)]
        fn display_width(this: &JsVideoFrame) -> u32;

        #[wasm_bindgen(method, getter, js_name = displayHeight)]
        fn display_height(this: &JsVideoFrame) -> u32;

        #[wasm_bindgen(method, catch, js_name = allocationSize)]
        fn allocation_size(this: &JsVideoFrame) -> Result<u32, JsValue>;

        #[wasm_bindgen(method, catch, js_name = copyTo)]
        fn copy_to(
            this: &JsVideoFrame,
            destination: &js_sys::Uint8Array,
        ) -> Result<js_sys::Promise, JsValue>;

        #[wasm_bindgen(method)]
        fn close(this: &JsVideoFrame);
    }

    fn set(obj: &js_sys::Object, key: &str, value: &JsValue) {
        let _ = js_sys::Reflect::set(obj, &key.into(), value);
    }

    fn plane_layout(val: &JsValue) -> Option<(usize, usize)> {
        let offset = js_sys::Reflect::get(val, &"offset".into()).ok()?.as_f64()? as usize;
        let stride = js_sys::Reflect::get(val, &"stride".into()).ok()?.as_f64()? as usize;
        Some((offset, stride))
    }

    pub fn egfx_decoder_available() -> bool {
        let global = js_sys::global();
        if !js_sys::Reflect::has(&global, &"VideoDecoder".into()).unwrap_or(false) {
            return false;
        }
        let Ok(vf) = js_sys::Reflect::get(&global, &"VideoFrame".into()) else {
            return false;
        };
        let Ok(proto) = js_sys::Reflect::get(&vf, &"prototype".into()) else {
            return false;
        };
        js_sys::Reflect::has(&proto, &"copyTo".into()).unwrap_or(false)
    }

    type Pending = Rc<RefCell<VecDeque<(ImageSlot, f64)>>>;

    fn fail_all(pending: &Pending) {
        for (slot, _) in pending.borrow_mut().drain(..) {
            slot.finish(ImageState::Failed);
        }
    }

    fn take_scratch(pool: &BufferPool, min_len: u32) -> js_sys::Uint8Array {
        let mut inner = pool.borrow_mut();
        if let Some(pos) = inner.buffers.iter().position(|b| b.length() >= min_len) {
            return inner.buffers.swap_remove(pos);
        }
        js_sys::Uint8Array::new_with_length(min_len)
    }

    fn return_scratch(pool: &BufferPool, buf: js_sys::Uint8Array) {
        let mut inner = pool.borrow_mut();
        if !inner.closed.get() && inner.buffers.len() < 6 {
            inner.buffers.push(buf);
        }
    }

    pub struct EgfxStream {
        reader: EgfxStreamReader,
        decoder: JsVideoDecoder,
        configured_codec: Option<String>,
        next_ts_us: u64,
        pending: Pending,
        pool: BufferPool,
        _output: Closure<dyn FnMut(JsValue)>,
        _error: Closure<dyn FnMut(JsValue)>,
    }

    impl EgfxStream {
        pub fn open(stream: i32, weak: WeakShared) -> Result<Self, JsValue> {
            let pending: Pending = Rc::new(RefCell::new(VecDeque::new()));
            let pool: BufferPool = Rc::new(RefCell::new(BufferPoolInner::default()));

            let output_pending = pending.clone();
            let output_pool = pool.clone();
            let output_weak = weak.clone();
            let output = Closure::<dyn FnMut(JsValue)>::new(move |val: JsValue| {
                let frame: JsVideoFrame = val.unchecked_into();
                let Some((slot, submitted)) = output_pending.borrow_mut().pop_front() else {
                    frame.close();
                    return;
                };
                let format = match frame.format().as_deref() {
                    Some("NV12") => YuvFormat::Nv12,
                    Some("I420") => YuvFormat::I420,
                    other => {
                        web_sys::console::warn_1(
                            &format!("egfx passthrough: unsupported VideoFrame format {other:?}")
                                .into(),
                        );
                        frame.close();
                        slot.finish(ImageState::Failed);
                        with_inner(&output_weak, |inner| {
                            inner.display().process();
                            inner.video_failed(stream, "Unsupported video frame format");
                        });
                        return;
                    }
                };
                let coded_width = frame.coded_width();
                let coded_height = frame.coded_height();
                let display_width = frame.display_width();
                let display_height = frame.display_height();
                let alloc_len = match frame.allocation_size() {
                    Ok(n) if n > 0 => n,
                    err => {
                        web_sys::console::warn_2(
                            &"egfx allocationSize failed:".into(),
                            &err.err().unwrap_or(JsValue::NULL),
                        );
                        frame.close();
                        slot.finish(ImageState::Failed);
                        return;
                    }
                };
                let scratch = take_scratch(&output_pool, alloc_len);
                let view = scratch.subarray(0, alloc_len);
                let promise = match frame.copy_to(&view) {
                    Ok(p) => p,
                    Err(err) => {
                        web_sys::console::warn_2(&"egfx copyTo failed:".into(), &err);
                        frame.close();
                        return_scratch(&output_pool, scratch);
                        slot.finish(ImageState::Failed);
                        return;
                    }
                };

                let pool_then = output_pool.clone();
                let weak_then = output_weak.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let result = wasm_bindgen_futures::JsFuture::from(promise).await;
                    frame.close();
                    match result {
                        Ok(layouts_val) => {
                            let layouts = js_sys::Array::from(&layouts_val);
                            let pooled = PooledYuvBuffer {
                                buf: Some(scratch),
                                len: alloc_len as usize,
                                pool: pool_then,
                            };
                            let planes = extract_planes(
                                format,
                                coded_width,
                                coded_height,
                                display_width,
                                display_height,
                                &layouts,
                                pooled,
                            );
                            match planes {
                                Some(planes) => {
                                    slot.finish(ImageState::Ready(QueuedImage::Yuv(planes)));
                                }
                                None => slot.finish(ImageState::Failed),
                            }
                            let elapsed = crate::scope::performance_now() - submitted;
                            with_inner(&weak_then, |inner| {
                                inner.display().video_decoded(elapsed);
                                inner.display().process();
                            });
                        }
                        Err(err) => {
                            return_scratch(&pool_then, scratch);
                            web_sys::console::warn_2(&"egfx copyTo rejected:".into(), &err);
                            slot.finish(ImageState::Failed);
                            with_inner(&weak_then, |inner| inner.display().process());
                        }
                    }
                });
            });

            let error_pending = pending.clone();
            let error_weak = weak;
            let error = Closure::<dyn FnMut(JsValue)>::new(move |err: JsValue| {
                web_sys::console::warn_2(&"egfx video decoder error:".into(), &err);
                fail_all(&error_pending);
                with_inner(&error_weak, |inner| inner.display().process());
                let weak = error_weak.clone();
                let reason = crate::scope::describe_error(&err);
                wasm_bindgen_futures::spawn_local(async move {
                    with_inner(&weak, |inner| inner.video_failed(stream, &reason));
                });
            });

            let init = js_sys::Object::new();
            set(&init, "output", output.as_ref());
            set(&init, "error", error.as_ref());
            let decoder = JsVideoDecoder::new(&init)?;

            Ok(Self {
                reader: EgfxStreamReader::default(),
                decoder,
                configured_codec: None,
                next_ts_us: 0,
                pending,
                pool,
                _output: output,
                _error: error,
            })
        }

        pub fn push(&mut self, data: &[u8]) -> Result<Vec<EgfxDisplayOp>, String> {
            self.reader.push(data);
            self.drain_reader()
        }

        pub fn push_view(
            &mut self,
            data: &js_sys::Uint8Array,
        ) -> Result<Vec<EgfxDisplayOp>, String> {
            const HEADER: u32 = RECORD_LEN_BYTES as u32;
            let mut ops = Vec::new();
            let total = data.length();
            let mut offset = 0u32;
            while self.reader.is_empty() && total - offset >= HEADER {
                let mut prefix = [0u8; RECORD_LEN_BYTES];
                data.subarray(offset, offset + HEADER).copy_to(&mut prefix);
                let len = parse_record_len(&prefix).map_err(str::to_owned)?;
                let end = u64::from(offset + HEADER) + len as u64;
                if end > u64::from(total) {
                    break;
                }
                let record = data.subarray(offset + HEADER, end as u32).to_vec();
                let op = decode_record(&record).map_err(str::to_owned)?;
                ops.push(self.convert_op(op)?);
                offset = end as u32;
            }
            if offset < total {
                self.reader.push(&data.subarray(offset, total).to_vec());
                ops.extend(self.drain_reader()?);
            }
            Ok(ops)
        }

        fn drain_reader(&mut self) -> Result<Vec<EgfxDisplayOp>, String> {
            let mut ops = Vec::new();
            while let Some(op) = self.reader.next_op().map_err(str::to_owned)? {
                ops.push(self.convert_op(op)?);
            }
            Ok(ops)
        }

        fn configure_decoder(&self, codec: &str) -> Result<(), JsValue> {
            let config = js_sys::Object::new();
            set(&config, "codec", &codec.into());
            set(&config, "optimizeForLatency", &JsValue::TRUE);
            set(&config, "hardwareAcceleration", &"prefer-software".into());
            if self.decoder.configure(&config).is_ok() {
                return Ok(());
            }
            let fallback = js_sys::Object::new();
            set(&fallback, "codec", &codec.into());
            set(&fallback, "optimizeForLatency", &JsValue::TRUE);
            self.decoder.configure(&fallback)
        }

        fn ensure_configured(&mut self, key: bool, data: &[u8]) -> Result<(), String> {
            let sps_codec = parse_sps_codec_string(data);
            let target_codec = sps_codec
                .as_deref()
                .or(self.configured_codec.as_deref())
                .unwrap_or(FALLBACK_CODEC);
            if self.configured_codec.as_deref() != Some(target_codec) {
                self.configure_decoder(target_codec)
                    .map_err(|e| format!("{e:?}"))?;
                self.configured_codec = Some(target_codec.to_owned());
            } else if key && sps_codec.is_none() && self.configured_codec.is_none() {
                self.configure_decoder(FALLBACK_CODEC)
                    .map_err(|e| format!("{e:?}"))?;
                self.configured_codec = Some(FALLBACK_CODEC.to_owned());
            }
            Ok(())
        }

        fn decode_h264(&mut self, key: bool, data: &[u8]) -> Result<ImageSlot, String> {
            self.ensure_configured(key, data)?;
            let ts = self.next_ts_us;
            self.next_ts_us = self.next_ts_us.saturating_add(1000);
            let payload = js_sys::Uint8Array::from(data);
            let init = js_sys::Object::new();
            set(&init, "type", &(if key { "key" } else { "delta" }).into());
            set(&init, "timestamp", &(ts as f64).into());
            set(&init, "data", &payload);
            let chunk = JsEncodedVideoChunk::new(&init).map_err(|e| format!("{e:?}"))?;
            let slot = ImageSlot::pending();
            let submitted = crate::scope::performance_now();
            self.pending
                .borrow_mut()
                .push_back((slot.clone(), submitted));
            if let Err(err) = self.decoder.decode(chunk.unchecked_ref()) {
                self.pending.borrow_mut().pop_back();
                slot.finish(ImageState::Failed);
                return Err(format!("{err:?}"));
            }
            Ok(slot)
        }

        fn convert_op(&mut self, op: EgfxOp) -> Result<EgfxDisplayOp, String> {
            Ok(match op {
                EgfxOp::ResetGraphics { width, height } => {
                    EgfxDisplayOp::ResetGraphics { width, height }
                }
                EgfxOp::CreateSurface {
                    surface_id,
                    width,
                    height,
                } => EgfxDisplayOp::CreateSurface {
                    surface_id,
                    width,
                    height,
                },
                EgfxOp::DeleteSurface { surface_id } => EgfxDisplayOp::DeleteSurface { surface_id },
                EgfxOp::MapSurface {
                    surface_id,
                    origin_x,
                    origin_y,
                    target_width,
                    target_height,
                } => EgfxDisplayOp::MapSurface {
                    surface_id,
                    origin_x,
                    origin_y,
                    target_width,
                    target_height,
                },
                EgfxOp::Avc420 {
                    surface_id,
                    key,
                    rects,
                    data,
                } => {
                    let slot = self.decode_h264(key, &data)?;
                    EgfxDisplayOp::Avc420 {
                        surface_id,
                        rects,
                        slot,
                    }
                }
                EgfxOp::Avc444 {
                    surface_id,
                    version,
                    view,
                    key,
                    rects,
                    data,
                } => {
                    let slot = self.decode_h264(key, &data)?;
                    EgfxDisplayOp::Avc444 {
                        surface_id,
                        version,
                        view,
                        rects,
                        slot,
                    }
                }
                EgfxOp::SolidFill {
                    surface_id,
                    rgba,
                    rects,
                } => EgfxDisplayOp::SolidFill {
                    surface_id,
                    rgba,
                    rects,
                },
                EgfxOp::SurfaceToSurface {
                    src_surface_id,
                    dst_surface_id,
                    src_rect,
                    dst_points,
                } => EgfxDisplayOp::SurfaceToSurface {
                    src_surface_id,
                    dst_surface_id,
                    src_rect,
                    dst_points,
                },
                EgfxOp::SurfaceToCache {
                    surface_id,
                    cache_slot,
                    src_rect,
                } => EgfxDisplayOp::SurfaceToCache {
                    surface_id,
                    cache_slot,
                    src_rect,
                },
                EgfxOp::CacheToSurface {
                    cache_slot,
                    surface_id,
                    dst_points,
                } => EgfxDisplayOp::CacheToSurface {
                    cache_slot,
                    surface_id,
                    dst_points,
                },
                EgfxOp::EvictCache { cache_slot } => EgfxDisplayOp::EvictCache { cache_slot },
                EgfxOp::BitmapZstd {
                    surface_id,
                    rect,
                    data,
                } => EgfxDisplayOp::BitmapZstd {
                    surface_id,
                    rect,
                    data,
                },
                EgfxOp::Commit => EgfxDisplayOp::Commit,
            })
        }

        pub fn finish(self) {
            let flushed = self.decoder.flush();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(flushed).await;
                drop(self);
            });
        }
    }

    impl Drop for EgfxStream {
        fn drop(&mut self) {
            let _ = self.decoder.close();
            fail_all(&self.pending);
            let mut inner = self.pool.borrow_mut();
            inner.closed.set(true);
            inner.buffers.clear();
        }
    }

    fn extract_planes(
        format: YuvFormat,
        coded_width: u32,
        coded_height: u32,
        display_width: u32,
        display_height: u32,
        layouts: &js_sys::Array,
        data: PooledYuvBuffer,
    ) -> Option<YuvPlanes> {
        match format {
            YuvFormat::Nv12 if layouts.length() >= 2 => {
                let (y_offset, y_stride) = plane_layout(&layouts.get(0))?;
                let (u_offset, u_stride) = plane_layout(&layouts.get(1))?;
                Some(YuvPlanes {
                    format,
                    coded_width,
                    coded_height,
                    display_width,
                    display_height,
                    y_offset,
                    y_stride,
                    u_offset,
                    u_stride,
                    v_offset: 0,
                    v_stride: 0,
                    data,
                })
            }
            YuvFormat::I420 if layouts.length() >= 3 => {
                let (y_offset, y_stride) = plane_layout(&layouts.get(0))?;
                let (u_offset, u_stride) = plane_layout(&layouts.get(1))?;
                let (v_offset, v_stride) = plane_layout(&layouts.get(2))?;
                Some(YuvPlanes {
                    format,
                    coded_width,
                    coded_height,
                    display_width,
                    display_height,
                    y_offset,
                    y_stride,
                    u_offset,
                    u_stride,
                    v_offset,
                    v_stride,
                    data,
                })
            }
            _ => None,
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm::{EgfxStream, egfx_decoder_available};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sps_codec_string_from_annex_b() {
        // AUD + 4-byte start code SPS (High@L5.1: 0x64 0x00 0x33) + IDR
        let bs = [
            0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x33, 0xAC,
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88,
        ];
        assert_eq!(parse_sps_codec_string(&bs).as_deref(), Some("avc1.640033"));
        assert!(is_idr_or_sps(&bs));

        let delta = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A];
        assert_eq!(parse_sps_codec_string(&delta), None);
        assert!(!is_idr_or_sps(&delta));
    }
}
