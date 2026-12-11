//! Framing of compressed camera frames carried in a Guacamole `pipe` stream.
//!
//! Each frame sent from the browser on the `"camera"` pipe is prefixed by a
//! 4-byte big-endian payload length (`FRAME_HEADER_LEN = 4`), allowing arbitrary
//! `blob` chunking:
//!
//! ```text
//! u32 BE  payload length (1..=MAX_FRAME_LEN)
//! [payload]  one H.264 Annex B access unit or one JPEG image
//! ```

/// Pipe name opened by the browser to stream camera frames.
pub const PIPE_NAME: &str = "camera";

/// `argv` parameter name used by the browser to enable/disable the virtual camera.
pub const ARGV_NAME: &str = "camera";

/// Mimetype of the framed camera stream (`codec=h264` or `codec=mjpeg`).
pub const MIMETYPE_V1: &str = "video/x-molcajete-camera-v1";

/// Size of the per-frame header in bytes.
pub const FRAME_HEADER_LEN: usize = 4;

/// Maximum encoded camera frame size accepted (4 MiB).
pub const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

/// Camera frame codecs negotiated between the RDP server and browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraCodec {
    H264,
    Mjpeg,
}

impl CameraCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Mjpeg => "mjpeg",
        }
    }

    pub fn mimetype(self) -> &'static str {
        match self {
            Self::H264 => "video/x-molcajete-camera-v1;codec=h264",
            Self::Mjpeg => "video/x-molcajete-camera-v1;codec=mjpeg",
        }
    }

    pub fn from_mimetype(mimetype: &str) -> Option<Self> {
        let mut parts = mimetype.split(';').map(str::trim);
        let base = parts.next()?;
        if base.eq_ignore_ascii_case("video/h264") {
            return Some(Self::H264);
        }
        if base.eq_ignore_ascii_case("image/jpeg") {
            return Some(Self::Mjpeg);
        }
        if !base.eq_ignore_ascii_case(MIMETYPE_V1) {
            return None;
        }
        for param in parts {
            if let Some((key, value)) = param.split_once('=')
                && key.trim().eq_ignore_ascii_case("codec")
            {
                let codec = value.trim();
                if codec.eq_ignore_ascii_case("h264") {
                    return Some(Self::H264);
                }
                if codec.eq_ignore_ascii_case("mjpeg") || codec.eq_ignore_ascii_case("jpeg") {
                    return Some(Self::Mjpeg);
                }
            }
        }
        None
    }
}

/// Errors produced when reassembling camera frames from a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("camera frame is empty")]
    Empty,
    #[error("camera frame exceeds maximum size ({0} bytes)")]
    TooLarge(usize),
}

/// Appends one length-prefixed camera frame to `out`.
///
/// Returns `false` if `payload` is empty or exceeds [`MAX_FRAME_LEN`].
pub fn write_frame(payload: &[u8], out: &mut Vec<u8>) -> bool {
    if payload.is_empty() || payload.len() > MAX_FRAME_LEN {
        return false;
    }
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    true
}

/// Incremental reassembler of camera frames from arbitrary `blob` chunks.
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.buf.len() < FRAME_HEADER_LEN {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len == 0 {
            self.buf.clear();
            return Err(FrameError::Empty);
        }
        if len > MAX_FRAME_LEN {
            self.buf.clear();
            return Err(FrameError::TooLarge(len));
        }
        if self.buf.len() < FRAME_HEADER_LEN + len {
            return Ok(None);
        }
        let payload = self.buf[FRAME_HEADER_LEN..FRAME_HEADER_LEN + len].to_vec();
        self.buf.drain(..FRAME_HEADER_LEN + len);
        Ok(Some(payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_arbitrary_splitting() {
        let mut stream = Vec::new();
        assert!(write_frame(b"\x00\x00\x00\x01sps", &mut stream));
        assert!(write_frame(b"\xff\xd8jpeg\xff\xd9", &mut stream));

        for split in 0..=stream.len() {
            let mut reader = FrameReader::new();
            reader.feed(&stream[..split]);
            let mut frames = Vec::new();
            while let Some(frame) = reader.next_frame().unwrap() {
                frames.push(frame);
            }
            reader.feed(&stream[split..]);
            while let Some(frame) = reader.next_frame().unwrap() {
                frames.push(frame);
            }
            assert_eq!(frames.len(), 2, "split {split}");
            assert_eq!(frames[0], b"\x00\x00\x00\x01sps");
            assert_eq!(frames[1], b"\xff\xd8jpeg\xff\xd9");
            assert!(reader.is_empty());
        }
    }

    #[test]
    fn rejects_empty_and_oversized_frames() {
        let mut buf = Vec::new();
        assert!(!write_frame(&[], &mut buf));
        assert!(!write_frame(&vec![0u8; MAX_FRAME_LEN + 1], &mut buf));
        assert!(buf.is_empty());

        let mut reader = FrameReader::new();
        reader.feed(&0u32.to_be_bytes());
        assert_eq!(reader.next_frame(), Err(FrameError::Empty));
        assert!(reader.is_empty());

        reader.feed(&((MAX_FRAME_LEN as u32) + 1).to_be_bytes());
        assert_eq!(
            reader.next_frame(),
            Err(FrameError::TooLarge(MAX_FRAME_LEN + 1))
        );
        assert!(reader.is_empty());
    }

    #[test]
    fn mimetypes_round_trip() {
        assert_eq!(
            CameraCodec::from_mimetype(CameraCodec::H264.mimetype()),
            Some(CameraCodec::H264)
        );
        assert_eq!(
            CameraCodec::from_mimetype(CameraCodec::Mjpeg.mimetype()),
            Some(CameraCodec::Mjpeg)
        );
        assert_eq!(
            CameraCodec::from_mimetype("video/x-molcajete-camera-v1; codec=JPEG"),
            Some(CameraCodec::Mjpeg)
        );
        assert_eq!(
            CameraCodec::from_mimetype("video/h264"),
            Some(CameraCodec::H264)
        );
        assert_eq!(
            CameraCodec::from_mimetype("image/jpeg"),
            Some(CameraCodec::Mjpeg)
        );
        assert_eq!(
            CameraCodec::from_mimetype("video/x-molcajete-camera-v1"),
            None
        );
        assert_eq!(CameraCodec::from_mimetype("video/webm"), None);
    }
}
