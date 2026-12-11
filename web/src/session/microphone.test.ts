import {describe, expect, test} from 'bun:test';
import {
  classifyMicrophoneError,
  isMicrophoneSupported,
  isStaleDeviceError,
  reconcileSelectedDeviceId,
  requestAudioStream,
} from './microphone';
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

  test('detects stale device errors by DOMException name and constraint', () => {
    expect(
      isStaleDeviceError(
        Object.assign(new DOMException('bad id', 'OverconstrainedError'), {constraint: 'deviceId'}),
      ),
    ).toBe(true);
    expect(isStaleDeviceError(new DOMException('bad constraint', 'OverconstrainedError'))).toBe(true);
    expect(
      isStaleDeviceError(
        Object.assign(new DOMException('bad rate', 'OverconstrainedError'), {constraint: 'sampleRate'}),
      ),
    ).toBe(false);
    expect(isStaleDeviceError(new DOMException('legacy', 'ConstraintNotSatisfiedError'))).toBe(true);
    expect(isStaleDeviceError(new DOMException('missing', 'NotFoundError'))).toBe(true);
    expect(isStaleDeviceError(new DOMException('denied', 'NotAllowedError'))).toBe(false);
    expect(isStaleDeviceError(new Error('other'))).toBe(false);
  });

  test('reconciles remembered device ID against enumerated devices', () => {
    const devices = [
      {deviceId: 'mic-1', label: 'Mic 1'},
      {deviceId: 'mic-2', label: 'Mic 2'},
    ];
    expect(reconcileSelectedDeviceId('mic-2', devices)).toBe('mic-2');
    expect(reconcileSelectedDeviceId('stale-id', devices)).toBe('');
    expect(reconcileSelectedDeviceId('mic-1', [])).toBe('');
    expect(reconcileSelectedDeviceId('', devices)).toBe('');
  });

  test('requestAudioStream falls back to default device on OverconstrainedError for deviceId', async () => {
    const calls: MediaStreamConstraints[] = [];
    const fallbackStream = {id: 'default-mic'} as MediaStream;

    await withMockMediaDevices(
      async constraints => {
        calls.push(constraints);
        const audio = constraints.audio as MediaTrackConstraints;
        if (audio.deviceId) {
          throw Object.assign(new DOMException('stale', 'OverconstrainedError'), {constraint: 'deviceId'});
        }
        return fallbackStream;
      },
      async () => {
        const result = await requestAudioStream('stale-mic');
        expect(result).toEqual({stream: fallbackStream, fellBack: true});
        expect(calls).toHaveLength(2);
        expect((calls[0].audio as MediaTrackConstraints).deviceId).toEqual({exact: 'stale-mic'});
        expect((calls[1].audio as MediaTrackConstraints).deviceId).toBeUndefined();
      },
    );
  });

  test('requestAudioStream does not retry on NotAllowedError and propagates fallback NotFoundError', async () => {
    let deniedCalls = 0;
    await withMockMediaDevices(
      async () => {
        deniedCalls += 1;
        throw new DOMException('denied', 'NotAllowedError');
      },
      async () => {
        await expect(requestAudioStream('mic-1')).rejects.toThrow('denied');
        expect(deniedCalls).toBe(1);
      },
    );

    let missingCalls = 0;
    await withMockMediaDevices(
      async constraints => {
        missingCalls += 1;
        const audio = constraints.audio as MediaTrackConstraints;
        if (audio.deviceId) {
          throw Object.assign(new DOMException('stale', 'OverconstrainedError'), {constraint: 'deviceId'});
        }
        throw new DOMException('no mic', 'NotFoundError');
      },
      async () => {
        await expect(requestAudioStream('stale-mic')).rejects.toThrow('no mic');
        expect(missingCalls).toBe(2);
      },
    );
  });
});
