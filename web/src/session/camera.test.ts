import {describe, expect, test} from 'bun:test';
import {
  H264_CODECS,
  classifyCameraError,
  coverCropRect,
  detectH264EncodeSupport,
  normalizeH264Sps,
  requestVideoStream,
} from './camera';
import {enSession} from '../i18n/locales/en/session';

const t = (key: string) => (enSession as Record<string, string>)[key] ?? key;

function withMockMediaDevices(
  getUserMedia: (constraints: MediaStreamConstraints) => Promise<MediaStream>,
  fn: () => Promise<void>,
): Promise<void> {
  const prevNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  Object.defineProperty(globalThis, 'navigator', {
    value: {mediaDevices: {getUserMedia}},
    configurable: true,
    writable: true,
  });
  return fn().finally(() => {
    if (prevNavigator) Object.defineProperty(globalThis, 'navigator', prevNavigator);
    else Reflect.deleteProperty(globalThis, 'navigator');
  });
}

describe('camera capture helpers', () => {
  test('computes center crop for wider and taller source aspect ratios', () => {
    // 16:9 (1280x720) cropped to 4:3 (640x480) -> crops sides symmetrically.
    expect(coverCropRect(1280, 720, 640, 480)).toEqual({
      sx: 160,
      sy: 0,
      sw: 960,
      sh: 720,
    });
    // 4:3 (640x480) cropped to 16:9 (1280x720) -> crops top/bottom symmetrically.
    expect(coverCropRect(640, 480, 1280, 720)).toEqual({
      sx: 0,
      sy: 60,
      sw: 640,
      sh: 360,
    });
  });

  test('classifies permission denied and missing camera errors', () => {
    expect(classifyCameraError(new DOMException('denied', 'NotAllowedError'), t)).toBe(
      enSession['session.devices.cameraDenied'],
    );
    expect(classifyCameraError(new DOMException('missing', 'NotFoundError'), t)).toBe(
      enSession['session.devices.cameraNotFound'],
    );
    expect(classifyCameraError(new Error('other'), t)).toBe(enSession['session.devices.cameraError']);
  });

  test('normalizes plain Baseline SPS NALs to Constrained Baseline', () => {
    // 4-byte start code plain Baseline SPS -> sets constraint_set1_flag (0x40).
    const fourByte = new Uint8Array([0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x00, 0x1f, 0xe9]);
    expect(Array.from(normalizeH264Sps(fourByte))).toEqual([
      0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x40, 0x1f, 0xe9,
    ]);

    // 3-byte start code plain Baseline SPS -> sets constraint_set1_flag.
    const threeByte = new Uint8Array([0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1f, 0xab]);
    expect(Array.from(normalizeH264Sps(threeByte))).toEqual([0x00, 0x00, 0x01, 0x67, 0x42, 0x40, 0x1f, 0xab]);

    // Multi-NAL access unit (AUD + SPS + PPS + IDR) updates only SPS.
    const multiNal = new Uint8Array([
      0x00, 0x00, 0x00, 0x01, 0x09, 0xf0, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1f, 0x88, 0x00, 0x00,
      0x00, 0x01, 0x68, 0xce, 0x3c, 0x80, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21,
    ]);
    normalizeH264Sps(multiNal);
    expect(multiNal[12]).toBe(0x40);
    expect(multiNal[5]).toBe(0xf0);
    expect(multiNal[20]).toBe(0xce);
    expect(multiNal[27]).toBe(0x88);

    // Main profile SPS and already-constrained Baseline SPS stay unchanged.
    const mainSps = new Uint8Array([0x00, 0x00, 0x00, 0x01, 0x27, 0x4d, 0x00, 0x1f]);
    expect(Array.from(normalizeH264Sps(mainSps))).toEqual([0x00, 0x00, 0x00, 0x01, 0x27, 0x4d, 0x00, 0x1f]);

    const constrainedSps = new Uint8Array([0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0xe0, 0x1f]);
    expect(Array.from(normalizeH264Sps(constrainedSps))).toEqual([
      0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0xe0, 0x1f,
    ]);

    // Truncated, zero-level, or non-Annex-B buffers are left untouched.
    const shortBuf = new Uint8Array([0x00, 0x00, 0x01, 0x27, 0x42, 0x00]);
    expect(Array.from(normalizeH264Sps(shortBuf))).toEqual([0x00, 0x00, 0x01, 0x27, 0x42, 0x00]);

    const zeroLevel = new Uint8Array([0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x00, 0x00]);
    expect(Array.from(normalizeH264Sps(zeroLevel))).toEqual([0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x00, 0x00]);

    const rawBytes = new Uint8Array([0x27, 0x42, 0x00, 0x1f]);
    expect(Array.from(normalizeH264Sps(rawBytes))).toEqual([0x27, 0x42, 0x00, 0x1f]);
  });

  test('probes Main H.264 before Constrained Baseline and Baseline', async () => {
    expect(Array.from(H264_CODECS)).toEqual(['avc1.4D001F', 'avc1.42E01F', 'avc1.42001f']);

    const prevEncoder = Object.getOwnPropertyDescriptor(globalThis, 'VideoEncoder');
    const prevFrame = Object.getOwnPropertyDescriptor(globalThis, 'VideoFrame');
    const queried: string[] = [];

    try {
      Object.defineProperty(globalThis, 'VideoFrame', {
        value: class {},
        configurable: true,
        writable: true,
      });
      Object.defineProperty(globalThis, 'VideoEncoder', {
        value: {
          isConfigSupported: async (config: {codec: string}) => {
            queried.push(config.codec);
            return {supported: config.codec === 'avc1.42E01F'};
          },
        },
        configurable: true,
        writable: true,
      });

      expect(await detectH264EncodeSupport()).toBe(true);
      expect(queried).toEqual(['avc1.4D001F', 'avc1.42E01F']);
    } finally {
      if (prevEncoder) Object.defineProperty(globalThis, 'VideoEncoder', prevEncoder);
      else Reflect.deleteProperty(globalThis, 'VideoEncoder');
      if (prevFrame) Object.defineProperty(globalThis, 'VideoFrame', prevFrame);
      else Reflect.deleteProperty(globalThis, 'VideoFrame');
    }
  });

  test('requestVideoStream falls back to default device on OverconstrainedError for deviceId', async () => {
    const calls: MediaStreamConstraints[] = [];
    const fallbackStream = {id: 'default-cam'} as MediaStream;

    await withMockMediaDevices(
      async constraints => {
        calls.push(constraints);
        const video = constraints.video as MediaTrackConstraints;
        if (video.deviceId) {
          throw Object.assign(new DOMException('stale', 'OverconstrainedError'), {constraint: 'deviceId'});
        }
        return fallbackStream;
      },
      async () => {
        const result = await requestVideoStream('stale-cam');
        expect(result).toEqual({stream: fallbackStream, fellBack: true});
        expect(calls).toHaveLength(2);
        expect((calls[0].video as MediaTrackConstraints).deviceId).toEqual({exact: 'stale-cam'});
        expect((calls[1].video as MediaTrackConstraints).deviceId).toBeUndefined();
      },
    );
  });

  test('requestVideoStream does not retry on NotAllowedError', async () => {
    let calls = 0;
    await withMockMediaDevices(
      async () => {
        calls += 1;
        throw new DOMException('denied', 'NotAllowedError');
      },
      async () => {
        await expect(requestVideoStream('cam-1')).rejects.toThrow('denied');
        expect(calls).toBe(1);
      },
    );
  });
});
