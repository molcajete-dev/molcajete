import {useReducer} from 'react';
import {translate, type MessageKey, type TranslateFn} from '../i18n';
import type {HeldModifiers, SessionEvent, SessionStats, VideoMode} from './client';

export type ConnectionStatus =
  | {kind: 'connecting'}
  | {kind: 'connected'}
  /** The tunnel dropped and the page connects again; `error` is why the last attempt failed. */
  | {kind: 'reconnecting'; error?: ConnectionStatus}
  | {kind: 'disconnected'}
  | {kind: 'failed'; title: string; detail: string};

export type AudioInputState = {
  available: boolean;
  capturing: boolean;
  rate: number | null;
  channels: number | null;
};

export type CameraStreamSpec = {
  width: number;
  height: number;
  fps: number;
  format: 'h264' | 'mjpeg';
};

export type CameraState = {
  available: boolean;
  streaming: CameraStreamSpec | null;
};

export type SessionState = {
  status: ConnectionStatus;
  /** Parameters the server asked for (`required`), or null. */
  required: string[] | null;
  /** Latest remote clipboard text. */
  clipboard: string;
  isUnstable: boolean;
  stats: SessionStats | null;
  /** False once the server said it cannot change the remote display during the session. */
  canChangeDisplay: boolean;
  /** Target of the link under the pointer in a terminal. */
  link: string | null;
  /** The session's video mode, or null when it streams no video (or the server is not molcajeted). */
  videoMode: VideoMode | null;
  /** An audio stream is open, but the browser plays nothing until a click or key press. */
  isAudioBlocked: boolean;
  /** Microphone redirection state (`molcajeted`, RDP). */
  audioInput: AudioInputState;
  /** Camera redirection state (`molcajeted`, RDP). */
  camera: CameraState;
  /** Modifiers held from the key bar. */
  modifiers: HeldModifiers;
};

type Action =
  | SessionEvent
  | {type: 'reconnecting'}
  /** The page connects again by itself after the tunnel dropped. */
  | {type: 'resuming'}
  /** It stopped trying: what the last attempt failed with stays on screen. */
  | {type: 'gave-up'}
  | {type: 'answered'}
  | {type: 'failed'; title: string; detail: string};

const NO_MODIFIERS: HeldModifiers = {ctrl: 'off', alt: 'off', shift: 'off', meta: 'off'};
const NO_AUDIO_INPUT: AudioInputState = {available: false, capturing: false, rate: null, channels: null};
const NO_CAMERA: CameraState = {available: false, streaming: null};

const initialState: SessionState = {
  status: {kind: 'connecting'},
  required: null,
  clipboard: '',
  isUnstable: false,
  stats: null,
  canChangeDisplay: true,
  link: null,
  videoMode: null,
  isAudioBlocked: false,
  audioInput: NO_AUDIO_INPUT,
  camera: NO_CAMERA,
  modifiers: NO_MODIFIERS,
};

/** Statuses the gateway closes a tunnel with when it ends the session itself. */
const ENDED_BY_GATEWAY: Record<number, {title: MessageKey; detail: MessageKey}> = {
  // SESSION_CLOSED
  0x020b: {
    title: 'session.events.endedByAdminTitle',
    detail: 'session.events.endedByAdminDetail',
  },
  // CLIENT_FORBIDDEN
  0x0303: {
    title: 'session.events.accessRemovedTitle',
    detail: 'session.events.accessRemovedDetail',
  },
};

function errorStatus(
  error: {message: string; name: string; code?: number},
  t: TranslateFn,
): ConnectionStatus {
  // Only the tunnel's close carries the gateway's own status; an `error`
  // from the remote desktop with the same code means something else.
  const ended =
    error.message.startsWith('tunnel closed') && error.code !== undefined
      ? ENDED_BY_GATEWAY[error.code]
      : undefined;
  if (ended) return {kind: 'failed', title: t(ended.title), detail: t(ended.detail)};
  // molcajeted: another window took the session over.
  if (error.code === 0x0209 && !error.message.startsWith('tunnel closed'))
    return {kind: 'failed', title: t('session.events.openedElsewhereTitle'), detail: error.message};
  return {
    kind: 'failed',
    title: t('session.events.connectionErrorTitle'),
    detail: t('session.events.errorDetail', {message: error.message, name: error.name}),
  };
}

export function reduce(state: SessionState, action: Action, t: TranslateFn = translate): SessionState {
  const isReconnecting = state.status.kind === 'reconnecting';
  switch (action.type) {
    case 'state':
      // A new connection may reach a different server.
      if (action.detail === 'connecting')
        return {
          ...state,
          status: isReconnecting ? state.status : {kind: 'connecting'},
          canChangeDisplay: true,
          link: null,
          modifiers: NO_MODIFIERS,
          videoMode: null,
          audioInput: NO_AUDIO_INPUT,
          camera: NO_CAMERA,
        };
      if (action.detail === 'waiting' && !isReconnecting) return {...state, status: {kind: 'connecting'}};
      if (action.detail === 'connected') return {...state, status: {kind: 'connected'}};
      // Keep the error that caused the disconnect on screen.
      if (action.detail === 'disconnected' && state.status.kind !== 'failed' && !isReconnecting) {
        return {...state, status: {kind: 'disconnected'}};
      }
      return state;
    case 'error':
      // Kept for when the page stops trying.
      if (state.status.kind === 'reconnecting')
        return {...state, status: {kind: 'reconnecting', error: errorStatus(action.detail, t)}};
      return {...state, status: errorStatus(action.detail, t)};
    case 'resuming':
      return {
        ...state,
        status: {kind: 'reconnecting', error: state.status.kind === 'failed' ? state.status : undefined},
        required: null,
      };
    case 'gave-up':
      if (state.status.kind !== 'reconnecting') return state;
      return {
        ...state,
        status: state.status.error ?? {
          kind: 'failed',
          title: t('session.events.connectionLostTitle'),
          detail: t('session.events.connectionLostDetail'),
        },
      };
    case 'failed':
      return {...state, status: {kind: 'failed', title: action.title, detail: action.detail}};
    case 'clipboard':
      return {...state, clipboard: action.detail};
    case 'required':
      return {...state, required: action.detail};
    case 'answered':
      return {...state, required: null};
    case 'unstable':
      return {...state, isUnstable: action.detail};
    case 'stats':
      return {...state, stats: action.detail};
    case 'display-control':
      return {...state, canChangeDisplay: action.detail};
    case 'video-mode':
      return {...state, videoMode: action.detail};
    case 'link':
      return {...state, link: action.detail};
    case 'audio':
      return {...state, isAudioBlocked: action.detail.blocked};
    case 'audio-input': {
      const {state: kind, rate, channels} = action.detail;
      if (kind === 'ready') {
        return {...state, audioInput: {...NO_AUDIO_INPUT, available: true}};
      }
      if (kind === 'open') {
        return {
          ...state,
          audioInput: {available: true, capturing: true, rate, channels},
        };
      }
      if (kind === 'closed') {
        return {
          ...state,
          audioInput: {available: true, capturing: false, rate: null, channels: null},
        };
      }
      if (kind === 'unavailable') {
        return {...state, audioInput: NO_AUDIO_INPUT};
      }
      return state;
    }
    case 'camera': {
      const {state: kind, width, height, fps, format} = action.detail;
      if (kind === 'ready') {
        return {...state, camera: {available: true, streaming: null}};
      }
      if (kind === 'start' && width && height && fps && format) {
        return {
          ...state,
          camera: {available: true, streaming: {width, height, fps, format}},
        };
      }
      if (kind === 'stop') {
        return {...state, camera: {available: state.camera.available, streaming: null}};
      }
      if (kind === 'unavailable') {
        return {...state, camera: NO_CAMERA};
      }
      return state;
    }
    case 'modifiers':
      return {...state, modifiers: {...NO_MODIFIERS, ...action.detail}};
    case 'reconnecting':
      return {...state, status: {kind: 'connecting'}, required: null};
    case 'name':
      // guacd reports the protocol's own name ("vnc"); the page shows the
      // configured connection name instead.
      return state;
    default:
      // The client may report events this page does not use.
      return state;
  }
}

/** Session UI state, driven by the client's events. */
export function useSessionEvents() {
  return useReducer((state: SessionState, action: Action) => reduce(state, action, translate), initialState);
}
