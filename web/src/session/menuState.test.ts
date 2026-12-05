import {describe, expect, test} from 'bun:test';
import {canShowRecording, hasShareTab, sessionMenuIndicators, shouldExpandManualClipboard} from './menuState';
import type {SessionRecording, SharedSession} from './sharing';

const baseRecording: SessionRecording = {
  always: false,
  active: false,
  onDemand: false,
  recordingId: null,
  startedAt: null,
};

const baseShared: SharedSession = {
  id: 'page-1',
  participants: [],
  links: [],
  sharing: true,
  maxLinkMinutes: 60,
  recording: baseRecording,
};

describe('sessionMenu helpers', () => {
  test('shouldExpandManualClipboard collapses when sync is working or paste is disabled', () => {
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'granted',
        isTerminal: false,
      }),
    ).toBe(false);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'prompt',
        isTerminal: false,
      }),
    ).toBe(false);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: false,
        clipboardReadAccess: 'denied',
        isTerminal: false,
      }),
    ).toBe(false);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'unsupported',
        isTerminal: true,
      }),
    ).toBe(false);
  });

  test('shouldExpandManualClipboard expands when sync is off, denied, or unsupported on desktop', () => {
    expect(
      shouldExpandManualClipboard({
        clipboardSync: false,
        canPaste: true,
        clipboardReadAccess: 'granted',
        isTerminal: false,
      }),
    ).toBe(true);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: false,
        canPaste: false,
        clipboardReadAccess: 'granted',
        isTerminal: false,
      }),
    ).toBe(true);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'denied',
        isTerminal: false,
      }),
    ).toBe(true);
    expect(
      shouldExpandManualClipboard({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'unsupported',
        isTerminal: false,
      }),
    ).toBe(true);
  });

  test('canShowRecording reflects always, onDemand, and active stoppable recordings', () => {
    expect(canShowRecording(baseRecording)).toBe(false);
    expect(canShowRecording({...baseRecording, always: true})).toBe(true);
    expect(canShowRecording({...baseRecording, onDemand: true})).toBe(true);
    expect(canShowRecording({...baseRecording, active: true})).toBe(true);
  });

  test('hasShareTab is true only when shared session data is available', () => {
    expect(hasShareTab(null)).toBe(false);
    expect(hasShareTab(baseShared)).toBe(true);
  });

  test('sessionMenuIndicators summarizes attention, transfers, display overrides, recording, and shares', () => {
    expect(
      sessionMenuIndicators({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'granted',
        isTerminal: false,
        scaleMode: 'fit',
        fullScreenVideo: false,
        keyboardCapture: false,
        activeTransfers: 0,
        shared: baseShared,
      }),
    ).toEqual({
      controlsAttention: false,
      activeTransfers: 0,
      displayOverrides: 0,
      isRecording: false,
      shareCount: 0,
    });

    expect(
      sessionMenuIndicators({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'prompt',
        isTerminal: false,
        scaleMode: 'native',
        fullScreenVideo: true,
        keyboardCapture: true,
        activeTransfers: 2,
        shared: {
          ...baseShared,
          recording: {...baseRecording, active: true},
          participants: [
            {
              id: 'p1',
              username: 'alice',
              kind: 'link',
              readOnly: true,
              startedAt: 1,
              linkId: 'l1',
            },
          ],
          links: [
            {id: 'l1', readOnly: true, createdAt: 1, expiresAt: 2, joined: 1},
            {id: 'l2', readOnly: false, createdAt: 1, expiresAt: 2, joined: 0},
          ],
        },
      }),
    ).toEqual({
      controlsAttention: true,
      activeTransfers: 2,
      displayOverrides: 3,
      isRecording: true,
      shareCount: 3,
    });

    // Terminal sessions ignore scaleMode when counting display overrides,
    // but include active keyboardCapture.
    expect(
      sessionMenuIndicators({
        clipboardSync: true,
        canPaste: true,
        clipboardReadAccess: 'denied',
        isTerminal: true,
        scaleMode: 'native',
        fullScreenVideo: null,
        keyboardCapture: true,
        activeTransfers: 0,
        shared: null,
      }),
    ).toEqual({
      controlsAttention: true,
      activeTransfers: 0,
      displayOverrides: 1,
      isRecording: false,
      shareCount: 0,
    });
  });
});
