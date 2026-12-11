import {translate, type TranslateFn} from '../i18n';
import {isStaleDeviceError, reconcileSelectedDeviceId, type MediaDeviceOption} from './microphone';

export type CameraFormat = 'h264' | 'mjpeg';

export type CameraEncodeOptions = {
  width: number;
  height: number;
  fps: number;
  format: CameraFormat;
  onFrame: (frame: Uint8Array) => void;
  /** Optional backpressure check (e.g. IronRDP `cameraWanted() > 0`). */
  shouldEncode?: () => boolean;
};

export type CameraOpened = {
  label: string;
  devices: MediaDeviceOption[];
  selectedDeviceId: string;
};

export function isCameraSupported(): boolean {
  return typeof navigator !== 'undefined' && Boolean(navigator.mediaDevices?.getUserMedia);
}

export function classifyCameraError(err: unknown, t: TranslateFn = translate): string {
  if (err instanceof DOMException) {
    if (err.name === 'NotAllowedError' || err.name === 'PermissionDeniedError') {
      return t('session.devices.cameraDenied');
    }
    if (err.name === 'NotFoundError' || err.name === 'DevicesNotFoundError') {
      return t('session.devices.cameraNotFound');
    }
  }
  return t('session.devices.cameraError');
}

export const H264_CODECS = ['avc1.4D001F', 'avc1.42E01F', 'avc1.42001f'] as const;

/**
 * Sets `constraint_set1_flag` on plain Baseline SPS NALs (`profile_idc` 66)
 * so Windows RDPECAM accepts encoders (such as VideoToolbox on macOS) that
 * emit `42 00 <level>` even when Constrained Baseline or Main was requested.
 */
export function normalizeH264Sps(frame: Uint8Array): Uint8Array {
  let i = 0;
  while (i + 3 < frame.length) {
    let start = -1;
    if (frame[i] === 0 && frame[i + 1] === 0) {
      if (frame[i + 2] === 1) {
        start = i + 3;
      } else if (frame[i + 2] === 0 && frame[i + 3] === 1) {
        start = i + 4;
      }
    }
    if (start === -1) {
      i += 1;
      continue;
    }
    if (
      start + 3 < frame.length &&
      (frame[start] & 0x9f) === 7 &&
      frame[start + 1] === 0x42 &&
      frame[start + 3] !== 0
    ) {
      frame[start + 2] |= 0x40;
    }
    i = start + 1;
  }
  return frame;
}

async function findSupportedH264Codec(width = 640, height = 480, framerate = 30): Promise<string | null> {
  if (typeof VideoEncoder === 'undefined' || typeof VideoFrame === 'undefined') {
    return null;
  }
  for (const codec of H264_CODECS) {
    try {
      const support = await VideoEncoder.isConfigSupported({
        codec,
        width,
        height,
        framerate,
        bitrate: width >= 1280 ? 1_500_000 : 750_000,
        latencyMode: 'realtime',
        avc: {format: 'annexb'},
      });
      if (support.supported) {
        return codec;
      }
    } catch {
      // Try next profile.
    }
  }
  return null;
}

export async function detectH264EncodeSupport(): Promise<boolean> {
  return (await findSupportedH264Codec()) !== null;
}

export async function requestVideoStream(
  deviceId?: string,
): Promise<{stream: MediaStream; fellBack: boolean}> {
  const base: MediaTrackConstraints = {
    width: {ideal: 1280},
    height: {ideal: 720},
  };
  if (!deviceId) {
    return {stream: await navigator.mediaDevices.getUserMedia({video: base}), fellBack: false};
  }
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      video: {...base, deviceId: {exact: deviceId}},
    });
    return {stream, fellBack: false};
  } catch (err) {
    if (!isStaleDeviceError(err)) throw err;
    const stream = await navigator.mediaDevices.getUserMedia({video: base});
    return {stream, fellBack: true};
  }
}

export async function listVideoInputDevices(): Promise<MediaDeviceOption[]> {
  if (typeof navigator === 'undefined' || !navigator.mediaDevices?.enumerateDevices) {
    return [];
  }
  const all = await navigator.mediaDevices.enumerateDevices();
  return all
    .filter(d => d.kind === 'videoinput' && d.deviceId)
    .map((d, index) => ({
      deviceId: d.deviceId,
      label: d.label || `Camera ${index + 1}`,
    }));
}

/** Center-crop rectangle in source coordinates to match `dstWidth / dstHeight`. */
export function coverCropRect(
  srcWidth: number,
  srcHeight: number,
  dstWidth: number,
  dstHeight: number,
): {sx: number; sy: number; sw: number; sh: number} {
  if (srcWidth <= 0 || srcHeight <= 0 || dstWidth <= 0 || dstHeight <= 0) {
    return {sx: 0, sy: 0, sw: srcWidth, sh: srcHeight};
  }
  const srcRatio = srcWidth / srcHeight;
  const dstRatio = dstWidth / dstHeight;
  if (srcRatio > dstRatio) {
    const sw = Math.max(1, Math.round(srcHeight * dstRatio));
    return {sx: Math.floor((srcWidth - sw) / 2), sy: 0, sw, sh: srcHeight};
  }
  const sh = Math.max(1, Math.round(srcWidth / dstRatio));
  return {sx: 0, sy: Math.floor((srcHeight - sh) / 2), sw: srcWidth, sh};
}

/** Captures camera video and encodes Annex B H.264 or JPEG frames on demand. */
export class CameraCapture {
  #stream: MediaStream | null = null;
  #video: HTMLVideoElement | null = null;
  #timer: ReturnType<typeof setInterval> | null = null;
  #encoder: VideoEncoder | null = null;
  #encodingEpoch = 0;

  async open(deviceId?: string, onEnded?: () => void): Promise<CameraOpened> {
    this.close();

    const {stream, fellBack} = await requestVideoStream(deviceId);

    try {
      const video = document.createElement('video');
      video.muted = true;
      video.playsInline = true;
      video.srcObject = stream;
      await video.play();
      if (video.readyState < 2) {
        await new Promise<void>(resolve => {
          const done = () => resolve();
          video.addEventListener('loadeddata', done, {once: true});
          setTimeout(done, 500);
        });
      }

      const track = stream.getVideoTracks()[0];
      if (track && onEnded) {
        track.addEventListener('ended', onEnded, {once: true});
      }

      this.#stream = stream;
      this.#video = video;

      const devices = await listVideoInputDevices().catch(() => []);
      const rawDeviceId = track?.getSettings().deviceId || (fellBack ? '' : (deviceId ?? ''));
      const selectedDeviceId = reconcileSelectedDeviceId(rawDeviceId, devices);
      return {
        label: track?.label || 'Browser camera',
        devices,
        selectedDeviceId,
      };
    } catch (err) {
      for (const track of stream.getTracks()) track.stop();
      throw err;
    }
  }

  async startEncoding(options: CameraEncodeOptions): Promise<void> {
    this.stopEncoding();
    const video = this.#video;
    if (!video) return;

    const epoch = ++this.#encodingEpoch;
    const {width, height, fps, format, onFrame, shouldEncode} = options;
    const intervalMs = Math.max(16, Math.round(1000 / Math.max(1, fps)));

    const offscreen = typeof OffscreenCanvas !== 'undefined' ? new OffscreenCanvas(width, height) : null;
    const fallbackCanvas = offscreen ? null : document.createElement('canvas');
    if (fallbackCanvas) {
      fallbackCanvas.width = width;
      fallbackCanvas.height = height;
    }
    const ctx = offscreen ? offscreen.getContext('2d') : fallbackCanvas?.getContext('2d');
    if (!ctx) return;

    const drawFrame = (): boolean => {
      if (!this.#video || this.#video.readyState < 2) return false;
      const vw = this.#video.videoWidth || width;
      const vh = this.#video.videoHeight || height;
      const {sx, sy, sw, sh} = coverCropRect(vw, vh, width, height);
      ctx.drawImage(this.#video, sx, sy, sw, sh, 0, 0, width, height);
      return true;
    };

    if (format === 'h264') {
      const codec = await findSupportedH264Codec(width, height, fps);
      if (epoch !== this.#encodingEpoch || !this.#video) return;
      if (codec) {
        let frameIndex = 0;
        const keyEvery = Math.max(1, Math.round(fps * 2));
        const encoder = new VideoEncoder({
          output: chunk => {
            if (epoch !== this.#encodingEpoch) return;
            const buf = new Uint8Array(chunk.byteLength);
            chunk.copyTo(buf);
            onFrame(normalizeH264Sps(buf));
          },
          error: () => {
            if (epoch === this.#encodingEpoch) this.stopEncoding();
          },
        });
        encoder.configure({
          codec,
          width,
          height,
          framerate: fps,
          bitrate: width >= 1280 ? 1_500_000 : 750_000,
          latencyMode: 'realtime',
          avc: {format: 'annexb'},
        });
        this.#encoder = encoder;

        this.#timer = setInterval(() => {
          if (epoch !== this.#encodingEpoch || encoder.state !== 'configured') return;
          if (shouldEncode && !shouldEncode()) return;
          if (encoder.encodeQueueSize > 2) return;
          if (!drawFrame()) return;

          const sourceCanvas = (offscreen ?? fallbackCanvas) as CanvasImageSource;
          const timestamp = Math.round((frameIndex * 1_000_000) / Math.max(1, fps));
          const vf = new VideoFrame(sourceCanvas, {timestamp});
          encoder.encode(vf, {keyFrame: frameIndex % keyEvery === 0});
          vf.close();
          frameIndex += 1;
        }, intervalMs);
        return;
      }
    }

    let inFlight = false;
    this.#timer = setInterval(() => {
      if (epoch !== this.#encodingEpoch || inFlight) return;
      if (shouldEncode && !shouldEncode()) return;
      if (!drawFrame()) return;
      inFlight = true;
      const toBlob = offscreen
        ? offscreen.convertToBlob({type: 'image/jpeg', quality: 0.78})
        : new Promise<Blob | null>(resolve => fallbackCanvas?.toBlob(resolve, 'image/jpeg', 0.78));
      void toBlob
        .then(blob => blob?.arrayBuffer())
        .then(buffer => {
          if (buffer && epoch === this.#encodingEpoch) {
            onFrame(new Uint8Array(buffer));
          }
        })
        .catch(() => {})
        .finally(() => {
          inFlight = false;
        });
    }, intervalMs);
  }

  stopEncoding(): void {
    this.#encodingEpoch += 1;
    if (this.#timer !== null) {
      clearInterval(this.#timer);
      this.#timer = null;
    }
    if (this.#encoder) {
      try {
        if (this.#encoder.state !== 'closed') {
          this.#encoder.close();
        }
      } catch {
        // Ignore already-closed encoder.
      }
      this.#encoder = null;
    }
  }

  close(): void {
    this.stopEncoding();
    if (this.#video) {
      this.#video.pause();
      this.#video.srcObject = null;
      this.#video = null;
    }
    if (this.#stream) {
      for (const track of this.#stream.getTracks()) track.stop();
      this.#stream = null;
    }
  }
}
