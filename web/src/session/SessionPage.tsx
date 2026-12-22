// Full-screen remote session: the wasm client renders into the display;
// connection states show over it, and Ctrl+Alt+Shift opens the session menu.
import {useCallback, useEffect, useLayoutEffect, useRef, useState} from 'react';
import {useToast} from '@astryxdesign/core/Toast';
import {useMediaQuery} from '@astryxdesign/core/hooks';
import * as stylex from '@stylexjs/stylex';
import {href, navigate} from '../route';
import {translate, useT} from '../i18n';
import type {SessionEvent} from './client';
import {useSessionEvents} from './useSessionEvents';
import {useMolcajeteClient} from './useMolcajeteClient';
import {useMenuShortcut} from './useMenuShortcut';
import {useConnection, type ConnectionInfo} from './useConnection';
import {useRemoteComposition} from './useRemoteComposition';
import {
  clampTextSize,
  effectiveDisplay,
  readDisplayChoices,
  tunnelOverrides,
  useDisplayChoices,
} from './displaySettings';
import {screenDpi} from './displayScale';
import StatusOverlay from './StatusOverlay';
import CredentialsDialog from './CredentialsDialog';
import SessionMenu, {type ScaleMode} from './SessionMenu';
import SessionMenuButton from './SessionMenuButton';
import SessionKeyBar from './SessionKeyBar';
import {showsDesktopKeyBar, showsKeyBar} from './keyBar';
import {useKeyboardOpen, useVisibleFrame} from './useVisibleFrame';
import {useSessionSurface} from './useSessionSurface';
import SessionGuide from './SessionGuide';
import {readPreference, writePreference} from './storage';
import {
  AudioHint,
  CameraBadge,
  CornerBadges,
  LinkStatus,
  MicrophoneBadge,
  ReadOnlyBadge,
  RecordingBadge,
  StatsPanel,
  UnstableNotice,
  WatchersNotice,
} from './SessionBadges';
import {
  CameraCapture,
  classifyCameraError,
  detectH264EncodeSupport,
  isCameraSupported,
  listVideoInputDevices,
} from './camera';
import {
  MicrophoneCapture,
  classifyMicrophoneError,
  isMicrophoneSupported,
  isStaleDeviceError,
  listAudioInputDevices,
  reconcileSelectedDeviceId,
  type MediaDeviceOption,
} from './microphone';
import type {DeviceControl} from './DeviceMenuSection';
import {newPageId, useSharedSession, type Participant} from './sharing';
import {unlockAudio} from './audio';
import {hasLinks, isTerminal} from './terminal';
import {useClipboardSync, useClipboardSyncPreference} from './useClipboardSync';
import {useCopyFeedback} from './useCopyFeedback';
import {transferStatus, useFiles} from './files';
import FilesDrawer from './FilesDrawer';
import {ActiveTransfers} from './TransferList';
import DropOverlay from './DropOverlay';
import {useFileDrop} from './useFileDrop';
import {claimResumeId, reconnectDelay, type ResumeClaim} from './resume';
import {toggleKeyboardCapture, useBeforeUnload, useKeyboardCapture} from './useKeyboardCapture';
import {useTouchMode, type TouchMode} from './touchMode';

const styles = stylex.create({
  // The remote screen, and under it the terminal key bar when it shows.
  frame: {
    position: 'fixed',
    inset: 0,
    paddingTop: 'var(--app-top-inset)',
    display: 'flex',
    flexDirection: 'column',
    backgroundColor: 'black',
    overscrollBehavior: 'none',
  },
  // What the on-screen keyboard leaves in view, instead of the whole window.
  visible: (top: number, height: number) => ({top, bottom: 'auto', height}),
  display: {position: 'relative', flexGrow: 1, minHeight: 0, overflow: 'hidden', touchAction: 'none'},
  // Text that starts at the very edge of the window is hard to read. A
  // margin, unlike a padding, is left out of the size the client gives the
  // terminal, and shows the frame's black.
  terminalDisplay: {marginInline: 6},
});

const leave = () => navigate(href.connections);

/** Protocols whose remote side runs its own input method. SSH is a terminal drawn by the daemon. */
const hasRemoteIme = (protocol: string | null) => protocol === 'rdp' || protocol === 'vnc';
/** Protocols whose scale and resizing the session menu changes. */
const hasRemoteDisplay = (protocol: string | null) => protocol === 'rdp';

type Props = {
  connectionId: string;
  /**
   * Opened by a one-time link: the ticket goes into the tunnel URL instead
   * of the session cookie, and there is no connection list to go back to
   * and no reconnecting (the ticket is used up).
   */
  ticket?: {ticket: string; connection: ConnectionInfo};
  /** The connection as already loaded, instead of asking the API again. */
  connection?: ConnectionInfo;
  /** Reconnects with IronRDP's client; absent when the connection does not allow switching. */
  onSwitchClient?: () => void;
};

export default function SessionPage({connectionId, ticket, connection, onSwitchClient}: Props) {
  useSessionSurface();
  const t = useT();
  const displayRef = useRef<HTMLDivElement>(null);
  const [session, dispatch] = useSessionEvents();
  const [files, dispatchFiles] = useFiles();
  const showToast = useToast();
  const [isFilesOpen, setIsFilesOpen] = useState(false);
  const {
    name: connectionName,
    protocol,
    display: connectionDisplay,
    restrictions,
    desktopKeyBar = false,
    isLoaded,
  } = useConnection(connectionId, ticket?.connection ?? connection);
  const ticketId = ticket?.ticket;
  const [remoteComposition, setRemoteComposition] = useRemoteComposition(connectionId);
  const [clipboardSyncEnabled, setClipboardSyncEnabled] = useClipboardSyncPreference(connectionId);
  const displayChoices = useDisplayChoices(connectionId);
  const display = effectiveDisplay(displayChoices.choices, connectionDisplay);
  const [isMenuOpen, setIsMenuOpen] = useState(false);
  const [scaleMode, setScaleMode] = useState<ScaleMode>('fit');
  const [showStats, setShowStats] = useState(false);
  const [hasSeenGuide, setHasSeenGuide] = useState(() => readPreference('sessionGuideSeen', false));
  const [hasSeenTerminalGuide, setHasSeenTerminalGuide] = useState(() =>
    readPreference('terminalGuideSeen', false),
  );
  const [micEnabled, setMicEnabled] = useState(false);
  const [micBusy, setMicBusy] = useState(false);
  const [micError, setMicError] = useState<string | null>(null);
  const [micDevices, setMicDevices] = useState<MediaDeviceOption[]>([]);
  const [micDeviceId, setMicDeviceId] = useState('');
  const [camEnabled, setCamEnabled] = useState(false);
  const [camBusy, setCamBusy] = useState(false);
  const [camError, setCamError] = useState<string | null>(null);
  const [camDevices, setCamDevices] = useState<MediaDeviceOption[]>([]);
  const [camDeviceId, setCamDeviceId] = useState('');
  const micRef = useRef<MicrophoneCapture | null>(null);
  const camRef = useRef<CameraCapture | null>(null);
  const terminal = isTerminal(protocol);
  // A device used by finger: no shortcuts, and the key bar unless this browser chose otherwise.
  const isCoarsePointer = useMediaQuery('(pointer: coarse)');
  const hasTouchScreen = useMediaQuery('(any-pointer: coarse)');
  const [touchMode, setTouchMode] = useTouchMode();
  const canCopy = isLoaded && !restrictions.disableCopy;
  const canPaste = isLoaded && !restrictions.disablePaste && !restrictions.readOnly;
  const noteLocalWrittenRef = useRef((_text: string) => {});
  const onManualCopy = useCallback((text: string) => noteLocalWrittenRef.current(text), []);
  const {onRemoteWrite, onCopyShortcut} = useCopyFeedback(terminal, !isCoarsePointer, onManualCopy);
  const sendClipboardRef = useRef((_text: string) => {});
  const onAutoSendClipboard = useCallback((text: string) => sendClipboardRef.current(text), []);
  const {readAccess, handleRemoteClipboard, requestReadAccess, noteLocalWritten, noteManualSend} =
    useClipboardSync({
      displayRef,
      enabled: clipboardSyncEnabled,
      isConnected: session.status.kind === 'connected',
      canCopy,
      canPaste,
      isTerminal: terminal,
      onSend: onAutoSendClipboard,
      onRemoteWrite,
    });
  useEffect(() => {
    noteLocalWrittenRef.current = noteLocalWritten;
  }, [noteLocalWritten]);
  const latestClipboardRef = useRef(session.clipboard);
  useEffect(() => {
    latestClipboardRef.current = session.clipboard;
  }, [session.clipboard]);
  const [keyBarChoice, setKeyBarChoice] = useState(() =>
    readPreference<boolean | null>('terminalKeys', null),
  );
  // Desktop key bar override is kept for this session only (never in localStorage).
  const [desktopKeyBarOverride, setDesktopKeyBarOverride] = useState<{
    connectionId: string;
    show: boolean;
  } | null>(null);
  const desktopKeyBarChoice =
    desktopKeyBarOverride?.connectionId === connectionId ? desktopKeyBarOverride.show : null;
  // A read-only connection takes no keys.
  const offersTerminalKeyBar = terminal && !restrictions.readOnly;
  const offersDesktopKeyBar = !terminal && protocol !== null && !restrictions.readOnly;
  const wantsKeyBar = offersTerminalKeyBar
    ? showsKeyBar(keyBarChoice, isCoarsePointer)
    : offersDesktopKeyBar
      ? showsDesktopKeyBar(desktopKeyBarChoice, desktopKeyBar)
      : false;
  // Called for a pinch on the terminal; the client's events arrive in a
  // handler that must not change, so it reaches the current one through this.
  const onZoom = useRef((delta: number) => void delta);
  // Called when the tunnel drops, before or after connecting; set further down.
  const onInterrupted = useRef((code: number) => void code);

  const onEvent = useCallback(
    (event: SessionEvent) => {
      dispatch(event);
      if (event.type === 'interrupted') onInterrupted.current(event.detail.code);
      dispatchFiles(event);
      if (event.type === 'transfer' && (event.detail.state === 'done' || event.detail.state === 'failed')) {
        const transfer = event.detail;
        showToast({
          body: `${transfer.name}: ${transferStatus(transfer)}`,
          type: transfer.state === 'failed' ? 'error' : undefined,
        });
      }
      // Copies on the remote side land in the local clipboard as well.
      if (event.type === 'clipboard') handleRemoteClipboard(event.detail);
      else if (event.type === 'copy') {
        if (event.detail.ok) noteLocalWritten(latestClipboardRef.current);
        onCopyShortcut(event.detail.ok);
      }
      if (event.type === 'zoom') onZoom.current(event.detail.delta);
      if (
        (event.type === 'state' && (event.detail === 'connecting' || event.detail === 'disconnected')) ||
        event.type === 'error' ||
        event.type === 'interrupted'
      ) {
        micRef.current?.stop();
        camRef.current?.close();
        setMicEnabled(false);
        setCamEnabled(false);
      }
      if (event.type === 'audio-input' && event.detail.state === 'error') {
        micRef.current?.stop();
        setMicEnabled(false);
        setMicError(event.detail.message ?? translate('session.devices.micError'));
      }
      if (event.type === 'camera' && event.detail.state === 'error') {
        camRef.current?.close();
        setCamEnabled(false);
        setCamError(event.detail.message ?? translate('session.devices.cameraError'));
      }
    },
    [dispatch, dispatchFiles, handleRemoteClipboard, noteLocalWritten, onCopyShortcut, showToast],
  );
  const onStartFailed = useCallback(
    (detail: string) =>
      dispatch({type: 'failed', title: translate('session.ironrdp.startFailedTitle'), detail}),
    [dispatch],
  );
  // Names this page's tunnel for sharing it; a new one for every connect.
  const [pageId, setPageId] = useState(newPageId);
  // Read at every connect, so a reconnect starts with the latest choices.
  // The id the session is resumed by: claimed at the first connect, the
  // same for every reconnect, and free for another tab once this page leaves.
  const resumeClaim = useRef<Promise<ResumeClaim | null> | null>(null);
  useEffect(
    () => () => {
      void resumeClaim.current?.then(claim => claim?.release());
      resumeClaim.current = null;
    },
    [connectionId],
  );
  const tunnelParameters = useCallback(async () => {
    const page = newPageId();
    setPageId(page);
    // A one-time link is used up: its session cannot be resumed.
    if (ticketId === undefined) resumeClaim.current ??= claimResumeId(connectionId);
    const resume = (await resumeClaim.current)?.id;
    return {
      ...tunnelOverrides(readDisplayChoices(connectionId)),
      ...(ticketId === undefined ? {} : {ticket: ticketId}),
      ...(resume === undefined ? {} : {resume}),
      page,
    };
  }, [connectionId, ticketId]);
  const {client, mode, connect} = useMolcajeteClient({
    displayRef,
    connectionId,
    tunnelParameters,
    canReport: ticketId === undefined,
    onEvent,
    onStartFailed,
  });
  useEffect(() => {
    sendClipboardRef.current = text => {
      dispatch({type: 'clipboard', detail: text});
      client()?.send_clipboard(text);
    };
  });

  // `mode` is set once the client exists.
  const composesRemotely = remoteComposition && hasRemoteIme(protocol);
  useEffect(() => {
    if (mode) client()?.set_remote_composition(composesRemotely);
  }, [mode, client, composesRemotely]);

  useEffect(() => {
    if (mode) client()?.set_terminal_shortcuts(terminal);
  }, [mode, client, terminal]);

  const effectiveTouchMode: TouchMode = !terminal && !restrictions.readOnly ? touchMode : 'direct';
  useEffect(() => {
    if (mode) client()?.set_touch_mode(effectiveTouchMode);
  }, [mode, client, effectiveTouchMode]);

  // The text size of a terminal: sent now, and remembered for the next session.
  const textSize = useRef(display.textSize);
  useEffect(() => {
    textSize.current = display.textSize;
  }, [display.textSize]);
  const setTextSize = (size: number) => {
    const next = clampTextSize(size);
    if (next === textSize.current) return false;
    textSize.current = next;
    displayChoices.setTextSize(next);
    client()?.send_argv('font-size', String(next));
    return true;
  };
  useEffect(() => {
    onZoom.current = delta => {
      if (setTextSize(textSize.current + delta))
        showToast({
          body: translate('session.page.textSizeToast', {size: textSize.current}),
          uniqueID: 'text-size',
          autoHideDuration: 1500,
        });
    };
  });

  const isTicket = ticketId !== undefined;
  // Reconnecting by itself: the attempts since the session was last up or
  // the user last asked to connect, and the next one.
  const attempts = useRef(0);
  const retryTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(retryTimer.current), []);
  useEffect(() => {
    if (session.status.kind === 'connected') attempts.current = 0;
  }, [session.status.kind]);
  useEffect(() => {
    onInterrupted.current = code => {
      if (isTicket) return;
      const delay = reconnectDelay(code, attempts.current);
      if (delay === undefined) {
        dispatch({type: 'gave-up'});
        return;
      }
      attempts.current += 1;
      dispatch({type: 'resuming'});
      window.clearTimeout(retryTimer.current);
      retryTimer.current = window.setTimeout(() => connect(), delay);
    };
  });

  const reconnect = () => {
    unlockAudio();
    window.clearTimeout(retryTimer.current);
    attempts.current = 0;
    dispatch({type: 'reconnecting'});
    connect();
  };

  const releaseHeldModifiers = useCallback(() => {
    const c = client();
    if (!c) return;
    for (const name of ['ctrl', 'alt', 'shift', 'meta'] as const) c.hold_modifier(name, 'off');
  }, [client]);

  const setMenuOpen = useCallback(
    (open: boolean) => {
      setIsMenuOpen(open);
      // Keys held while the menu opens must not stay pressed remotely.
      if (open) {
        client()?.release_keys();
        releaseHeldModifiers();
      } else client()?.focus();
    },
    [client, releaseHeldModifiers],
  );
  const toggleMenu = useCallback(() => setMenuOpen(!isMenuOpen), [isMenuOpen, setMenuOpen]);
  useMenuShortcut(toggleMenu);

  const dismissGuide = () => {
    setHasSeenGuide(true);
    writePreference('sessionGuideSeen', true);
    if (terminal) {
      setHasSeenTerminalGuide(true);
      writePreference('terminalGuideSeen', true);
    }
    client()?.focus();
  };
  // Shown once, and once more for the first terminal after that.
  const isGuideDue = !hasSeenGuide || (terminal && !hasSeenTerminalGuide);

  const {status} = session;
  const isConnected = status.kind === 'connected';

  const stopMicrophone = useCallback(() => {
    micRef.current?.stop();
    client()?.stop_audio_input();
    setMicEnabled(false);
  }, [client]);

  const startMicrophone = useCallback(
    async (deviceId?: string) => {
      const c = client();
      if (!c) return;
      setMicBusy(true);
      setMicError(null);
      try {
        const mic = (micRef.current ??= new MicrophoneCapture());
        const started = await mic.start({
          sampleRate: session.audioInput.rate ?? 48_000,
          deviceId,
          onChunk: chunk => client()?.send_audio_input(chunk),
          onEnded: () => stopMicrophone(),
        });
        c.start_audio_input(`audio/L16;rate=${started.sampleRate},channels=1`);
        setMicEnabled(true);
        setMicDevices(started.devices);
        setMicDeviceId(started.selectedDeviceId);
      } catch (err) {
        micRef.current?.stop();
        setMicEnabled(false);
        if (deviceId && isStaleDeviceError(err)) setMicDeviceId('');
        setMicError(classifyMicrophoneError(err));
      } finally {
        setMicBusy(false);
      }
    },
    [client, session.audioInput.rate, stopMicrophone],
  );

  const stopCamera = useCallback(
    (notifyServer = true) => {
      camRef.current?.close();
      client()?.stop_camera_stream();
      if (notifyServer) {
        client()?.send_argv('camera', JSON.stringify({enabled: false}));
      }
      setCamEnabled(false);
    },
    [client],
  );

  const startCamera = useCallback(
    async (deviceId?: string) => {
      const c = client();
      if (!c) return;
      setCamBusy(true);
      setCamError(null);
      try {
        const cam = (camRef.current ??= new CameraCapture());
        const opened = await cam.open(deviceId, () => stopCamera());
        const h264 = await detectH264EncodeSupport();
        c.send_argv('camera', JSON.stringify({enabled: true, h264, name: opened.label}));
        setCamEnabled(true);
        setCamDevices(opened.devices);
        setCamDeviceId(opened.selectedDeviceId);
      } catch (err) {
        camRef.current?.close();
        setCamEnabled(false);
        if (deviceId && isStaleDeviceError(err)) setCamDeviceId('');
        setCamError(classifyCameraError(err));
      } finally {
        setCamBusy(false);
      }
    },
    [client, stopCamera],
  );

  useEffect(() => {
    const c = client();
    if (!isConnected || !camEnabled || !session.camera.streaming || !c || !camRef.current) {
      camRef.current?.stopEncoding();
      c?.stop_camera_stream();
      return;
    }
    const {width, height, fps, format} = session.camera.streaming;
    c.start_camera_stream(`video/x-molcajete-camera-v1;codec=${format}`);
    void camRef.current.startEncoding({
      width,
      height,
      fps,
      format,
      onFrame: frame => client()?.send_camera_frame(frame),
    });
    return () => {
      camRef.current?.stopEncoding();
      client()?.stop_camera_stream();
    };
  }, [isConnected, camEnabled, session.camera.streaming, client]);

  useEffect(() => {
    if (!isConnected || protocol !== 'rdp') return;
    const mediaDevices = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
    if (!mediaDevices?.addEventListener) return;
    let cancelled = false;
    const syncDevices = () => {
      void listAudioInputDevices()
        .then(devices => {
          if (cancelled) return;
          setMicDevices(devices);
          setMicDeviceId(prev => reconcileSelectedDeviceId(prev, devices));
        })
        .catch(() => {});
      void listVideoInputDevices()
        .then(devices => {
          if (cancelled) return;
          setCamDevices(devices);
          setCamDeviceId(prev => reconcileSelectedDeviceId(prev, devices));
        })
        .catch(() => {});
    };
    mediaDevices.addEventListener('devicechange', syncDevices);
    return () => {
      cancelled = true;
      mediaDevices.removeEventListener('devicechange', syncDevices);
    };
  }, [isConnected, protocol]);

  useEffect(() => {
    if (!isConnected) {
      micRef.current?.stop();
      camRef.current?.close();
    }
  }, [isConnected]);

  useEffect(
    () => () => {
      micRef.current?.stop();
      camRef.current?.close();
    },
    [],
  );

  const microphoneControl: DeviceControl | null =
    isConnected &&
    protocol === 'rdp' &&
    !restrictions.readOnly &&
    session.audioInput.available &&
    isMicrophoneSupported()
      ? {
          isEnabled: micEnabled,
          isActive: micEnabled && session.audioInput.capturing,
          isBusy: micBusy,
          error: micError,
          devices: micDevices,
          selectedDeviceId: micDeviceId,
          onToggle: enabled => {
            if (enabled) void startMicrophone(micDeviceId || undefined);
            else stopMicrophone();
          },
          onDeviceChange: id => {
            setMicDeviceId(id);
            if (micEnabled) void startMicrophone(id);
          },
        }
      : null;

  const cameraControl: DeviceControl | null =
    isConnected &&
    protocol === 'rdp' &&
    !restrictions.readOnly &&
    session.camera.available &&
    isCameraSupported()
      ? {
          isEnabled: camEnabled,
          isActive: camEnabled && session.camera.streaming !== null,
          isBusy: camBusy,
          error: camError,
          devices: camDevices,
          selectedDeviceId: camDeviceId,
          onToggle: enabled => {
            if (enabled) void startCamera(camDeviceId || undefined);
            else stopCamera();
          },
          onDeviceChange: id => {
            setCamDeviceId(id);
            if (camEnabled) void startCamera(id);
          },
        }
      : null;

  const keyboardCapture = useKeyboardCapture(isConnected);
  useBeforeUnload(isConnected);
  const canCaptureKeyboard = keyboardCapture.isSupported && !restrictions.readOnly;
  const onKeyboardCaptureChange = (capture: boolean) =>
    toggleKeyboardCapture(
      capture,
      keyboardCapture,
      () => setMenuOpen(false),
      () => showToast({body: t('session.menu.captureKeyboardFailedToast'), type: 'error'}),
    );
  // The bar keeps its place while there is no connection: the size a connect
  // asks for is measured then, and has to be the one the display has after it.
  const tracksKeyboard = isConnected && (wantsKeyBar || (isCoarsePointer && !restrictions.readOnly));
  const visibleFrame = useVisibleFrame(tracksKeyboard);
  const keyboardOpen = useKeyboardOpen(tracksKeyboard, isCoarsePointer, () => {
    const active = document.activeElement;
    return (
      active instanceof HTMLTextAreaElement ||
      active instanceof HTMLInputElement ||
      (active instanceof HTMLElement && displayRef.current?.contains(active) === true)
    );
  });

  // Desktop sessions keep their remote resolution while the on-screen keyboard
  // is open, scaling locally to fit instead of rearranging remote windows.
  const pausesResizeForKeyboard = !terminal && keyboardOpen;
  const followsWindow = hasRemoteDisplay(protocol)
    ? display.resize && !pausesResizeForKeyboard
    : !pausesResizeForKeyboard;
  useLayoutEffect(() => {
    if (mode) client()?.set_auto_resize(followsWindow);
  }, [mode, client, followsWindow]);
  // The keyboard opens for the input sink when it takes focus within a tap,
  // and closes when it loses focus.
  const toggleKeyboard = () => {
    const focused = document.activeElement;
    const isSinkFocused = focused instanceof HTMLElement && displayRef.current?.contains(focused) === true;
    if (isSinkFocused) focused.blur();
    // Android's Back key closes the keyboard and leaves the input focused,
    // and focusing it again does not reopen it: it has to lose focus first.
    if (!keyboardOpen) client()?.focus();
  };

  const paste = async () => {
    let text = '';
    try {
      text = (await navigator.clipboard?.readText()) ?? '';
    } catch {
      // Not allowed, or not offered by this browser.
    }
    // The Clipboard field of the session menu stands in for a clipboard
    // the browser keeps to itself.
    text ||= session.clipboard;
    if (text) client()?.paste_text(text);
    else
      showToast({
        body: t('session.page.nothingToPasteToast'),
        type: 'error',
      });
  };
  // A session opened by a one-time link has no signed-in user to share it.
  const {shared, reload: reloadShared} = useSharedSession(pageId, isConnected && ticketId === undefined);
  const participants = shared?.participants;
  useJoinToasts(participants);
  const administrators = (participants ?? []).filter(p => p.kind === 'shadow').map(p => p.username);

  // Files dropped on the session go to the server's upload folder.
  const dropTarget = isConnected ? files.filesystems.find(f => f.canUpload) : undefined;
  const isDraggingFiles = useFileDrop(dropTarget !== undefined, dropped => {
    for (const file of dropped) client()?.upload(file);
  });
  const openFiles = () => {
    setMenuOpen(false);
    setIsFilesOpen(true);
  };
  return (
    <>
      <div
        {...stylex.props(
          styles.frame,
          visibleFrame && styles.visible(visibleFrame.top, visibleFrame.height),
        )}>
        <div ref={displayRef} {...stylex.props(styles.display, terminal && styles.terminalDisplay)} />
        {wantsKeyBar && (
          <SessionKeyBar
            isInert={!isConnected}
            mode={terminal ? 'terminal' : 'desktop'}
            modifiers={session.modifiers}
            onHold={(name, hold) => client()?.hold_modifier(name, hold)}
            onKey={keysym => client()?.press_key(keysym)}
            onPaste={terminal && canPaste ? paste : null}
            onOpenMenu={() => setMenuOpen(true)}
            isKeyboardOpen={keyboardOpen}
            onToggleKeyboard={toggleKeyboard}
            link={terminal ? session.link : null}
          />
        )}
      </div>

      {status.kind !== 'connected' && (
        <StatusOverlay
          status={status}
          connectionName={connectionName}
          onReconnect={isTicket ? undefined : reconnect}
          onLeave={isTicket ? undefined : leave}
        />
      )}
      {status.kind === 'connected' && session.isUnstable && <UnstableNotice />}
      {showStats && session.stats && <StatsPanel stats={session.stats} mode={mode ?? '?'} />}
      {isConnected && terminal && session.link && !wantsKeyBar && <LinkStatus url={session.link} />}
      {isConnected && session.isAudioBlocked && <AudioHint />}
      <CornerBadges>
        {isConnected && restrictions.readOnly && <ReadOnlyBadge />}
        {shared?.recording.active && <RecordingBadge />}
        {isConnected && micEnabled && <MicrophoneBadge isActive={session.audioInput.capturing} />}
        {isConnected && camEnabled && <CameraBadge isActive={session.camera.streaming !== null} />}
        {participants && participants.length > 0 && (
          <WatchersNotice administrators={administrators} others={participants.length} />
        )}
      </CornerBadges>
      {!isFilesOpen && (
        <ActiveTransfers transfers={files.transfers} onCancel={id => client()?.cancel_transfer(id)} />
      )}
      {isDraggingFiles && dropTarget && (
        <DropOverlay
          message={
            protocol === 'ssh' ? t('session.drop.home') : t('session.drop.drive', {name: dropTarget.name})
          }
        />
      )}

      {/* The key bar has the menu button itself. */}
      {isConnected && !wantsKeyBar && (
        <SessionMenuButton
          onOpen={() => setMenuOpen(true)}
          isKeyboardOpen={keyboardOpen}
          onToggleKeyboard={
            isCoarsePointer && !terminal && !restrictions.readOnly ? toggleKeyboard : undefined
          }
        />
      )}
      {isConnected && isGuideDue && !session.required && !isMenuOpen && (
        <SessionGuide
          terminal={terminal ? {hasLinks: hasLinks(protocol), isTouch: wantsKeyBar} : null}
          isTrackpad={!terminal && isCoarsePointer && effectiveTouchMode === 'trackpad'}
          canCaptureKeyboard={canCaptureKeyboard}
          onDismiss={dismissGuide}
        />
      )}

      {session.required && (
        <CredentialsDialog
          parameters={session.required}
          connectionName={connectionName}
          onCancel={isTicket ? () => client()?.disconnect() : leave}
          onSubmit={values => {
            for (const [name, value] of Object.entries(values)) client()?.send_argv(name, value);
            dispatch({type: 'answered'});
            client()?.focus();
          }}
        />
      )}

      <SessionMenu
        isOpen={isMenuOpen}
        onOpenChange={setMenuOpen}
        connectionName={connectionName}
        pageId={pageId}
        isTerminal={terminal}
        hasKeyboard={!isCoarsePointer}
        restrictions={restrictions}
        clipboard={session.clipboard}
        onClipboardChange={text => {
          noteManualSend();
          dispatch({type: 'clipboard', detail: text});
          client()?.send_clipboard(text);
        }}
        clipboardSync={clipboardSyncEnabled}
        onClipboardSyncChange={enabled => {
          setClipboardSyncEnabled(enabled);
          if (enabled) requestReadAccess();
        }}
        clipboardReadAccess={readAccess}
        onRequestClipboardRead={requestReadAccess}
        scaleMode={scaleMode}
        onScaleModeChange={mode => {
          setScaleMode(mode);
          client()?.set_scale_mode(mode);
        }}
        remoteDisplay={hasRemoteDisplay(protocol) ? {...display, canChange: session.canChangeDisplay} : null}
        onRemoteScaleChange={scale => {
          displayChoices.setScale(scale);
          client()?.send_argv('dpi', String(scale === 'auto' ? screenDpi() : scale));
        }}
        onResizeToWindowChange={resize => {
          displayChoices.setResize(resize);
          // Before the size the effect sends, so that the server applies it.
          client()?.send_argv('resize-method', resize ? 'display-update' : '');
        }}
        textSize={terminal ? display.textSize : null}
        onTextSizeChange={setTextSize}
        keyBar={offersTerminalKeyBar || offersDesktopKeyBar ? wantsKeyBar : null}
        onKeyBarChange={shows => {
          if (!shows) releaseHeldModifiers();
          if (terminal) {
            setKeyBarChoice(shows);
            writePreference('terminalKeys', shows);
          } else {
            setDesktopKeyBarOverride({connectionId, show: shows});
          }
        }}
        keyboardCapture={canCaptureKeyboard ? keyboardCapture.isActive : null}
        onKeyboardCaptureChange={onKeyboardCaptureChange}
        fullScreenVideo={session.videoMode === null ? null : session.videoMode === 'full-screen'}
        onFullScreenVideoChange={isFullScreen =>
          client()?.send_argv('video-mode', isFullScreen ? 'full-screen' : 'auto')
        }
        showStats={showStats}
        onShowStatsChange={setShowStats}
        remoteComposition={hasRemoteIme(protocol) ? remoteComposition : null}
        onRemoteCompositionChange={setRemoteComposition}
        onCtrlAltDel={() => client()?.send_ctrl_alt_del()}
        onSwitchClient={onSwitchClient ?? null}
        onDisconnect={() => {
          // Ends the session itself: a tunnel that merely closes leaves it
          // held for this browser to come back.
          setMenuOpen(false);
          void keyboardCapture.exit();
          client()?.disconnect();
          if (!isTicket) leave();
        }}
        shared={shared}
        onSharedChange={reloadShared}
        activeTransferCount={files.transfers.filter(tr => tr.state === 'active').length}
        onOpenFiles={files.filesystems.length > 0 ? openFiles : null}
        microphone={microphoneControl}
        camera={cameraControl}
        touchMode={!terminal && !restrictions.readOnly && hasTouchScreen ? touchMode : null}
        onTouchModeChange={setTouchMode}
      />

      <FilesDrawer
        isOpen={isFilesOpen}
        onOpenChange={open => {
          setIsFilesOpen(open);
          if (!open) client()?.focus();
        }}
        filesystems={files.filesystems}
        transfers={files.transfers}
        client={client}
      />
    </>
  );
}

/** Says who joined or left the session since the last check. */
function useJoinToasts(participants: Participant[] | undefined) {
  const showToast = useToast();
  const previous = useRef<Participant[] | null>(null);
  useEffect(() => {
    if (!participants) {
      previous.current = null;
      return;
    }
    const before = previous.current;
    previous.current = participants;
    if (before === null) return;
    const ids = new Set(before.map(p => p.id));
    for (const p of participants.filter(p => !ids.has(p.id))) {
      showToast({
        body:
          p.kind === 'shadow'
            ? translate('session.page.adminWatchingToast', {username: p.username})
            : p.readOnly
              ? translate('session.page.joinedWatchToast', {username: p.username})
              : translate('session.page.joinedControlToast', {username: p.username}),
      });
    }
    const now = new Set(participants.map(p => p.id));
    for (const p of before.filter(p => !now.has(p.id))) {
      showToast({body: translate('session.page.leftToast', {username: p.username})});
    }
  }, [participants, showToast]);
}
