import type {ClipboardReadAccess} from './clipboardSync';
import type {SessionRecording, SharedSession} from './sharing';

export type SessionMenuTab = 'controls' | 'display' | 'share';

export function shouldExpandManualClipboard({
  clipboardSync,
  canPaste,
  clipboardReadAccess,
  isTerminal,
}: {
  clipboardSync: boolean;
  canPaste: boolean;
  clipboardReadAccess: ClipboardReadAccess;
  isTerminal: boolean;
}): boolean {
  if (!clipboardSync) return true;
  if (!canPaste) return false;
  if (clipboardReadAccess === 'denied') return true;
  if (clipboardReadAccess === 'unsupported' && !isTerminal) return true;
  return false;
}

export function canShowRecording(recording: SessionRecording): boolean {
  return recording.always || recording.onDemand || (recording.active && !recording.always);
}

export function hasShareTab(shared: SharedSession | null): boolean {
  return shared !== null;
}

export type SessionMenuIndicators = {
  controlsAttention: boolean;
  activeTransfers: number;
  displayOverrides: number;
  isRecording: boolean;
  shareCount: number;
};

export function sessionMenuIndicators({
  clipboardSync,
  canPaste,
  clipboardReadAccess,
  isTerminal,
  scaleMode,
  fullScreenVideo,
  keyboardCapture = false,
  activeTransfers,
  shared,
}: {
  clipboardSync: boolean;
  canPaste: boolean;
  clipboardReadAccess: ClipboardReadAccess;
  isTerminal: boolean;
  scaleMode: 'fit' | 'native';
  fullScreenVideo: boolean | null;
  keyboardCapture?: boolean;
  activeTransfers: number;
  shared: SharedSession | null;
}): SessionMenuIndicators {
  return {
    controlsAttention:
      clipboardSync && canPaste && (clipboardReadAccess === 'prompt' || clipboardReadAccess === 'denied'),
    activeTransfers,
    displayOverrides:
      (!isTerminal && scaleMode === 'native' ? 1 : 0) +
      (fullScreenVideo === true ? 1 : 0) +
      (keyboardCapture ? 1 : 0),
    isRecording: Boolean(shared?.recording.active),
    shareCount: (shared?.participants.length ?? 0) + (shared?.links.length ?? 0),
  };
}
