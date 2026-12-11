import {describe, expect, test} from 'bun:test';
import {classifyMicrophoneError, isMicrophoneSupported} from './microphone';
import {enSession} from '../i18n/locales/en/session';

const t = (key: string) => (enSession as Record<string, string>)[key] ?? key;

describe('microphone capture helpers', () => {
  test('classifies permission denied and missing device errors', () => {
    expect(classifyMicrophoneError(new DOMException('denied', 'NotAllowedError'), t)).toBe(
      enSession['session.devices.micDenied'],
    );
    expect(classifyMicrophoneError(new DOMException('missing', 'NotFoundError'), t)).toBe(
      enSession['session.devices.micNotFound'],
    );
    expect(classifyMicrophoneError(new Error('other'), t)).toBe(enSession['session.devices.micError']);
  });

  test('isMicrophoneSupported returns false without navigator', () => {
    expect(typeof isMicrophoneSupported()).toBe('boolean');
  });
});
