import {describe, expect, test} from 'bun:test';
import {classifyCameraError, coverCropRect} from './camera';
import {enSession} from '../i18n/locales/en/session';

const t = (key: string) => (enSession as Record<string, string>)[key] ?? key;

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
});
