// A session someone else opened, joined through a share link (`#/join/<token>`)
// or watched by an administrator (`#/watch/<session id>`).
import {useCallback, useEffect, useRef, useState} from 'react';
import {useMediaQuery} from '@astryxdesign/core/hooks';
import * as stylex from '@stylexjs/stylex';
import {Drawer, DrawerHeader} from '@astryxdesign/core/Drawer';
import {Layout, LayoutContent, LayoutFooter} from '@astryxdesign/core/Layout';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Selector} from '@astryxdesign/core/Selector';
import {Button} from '@astryxdesign/core/Button';
import {Divider} from '@astryxdesign/core/Divider';
import {Heading} from '@astryxdesign/core/Heading';
import {Kbd} from '@astryxdesign/core/Kbd';
import {Text} from '@astryxdesign/core/Text';
import {useToast} from '@astryxdesign/core/Toast';
import {href, navigate} from '../route';
import {sessionsApi} from '../activity/api';
import {translate, useT, type MessageKey} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import type {SessionEvent} from './client';
import {useSessionEvents} from './useSessionEvents';
import {useSessionSurface} from './useSessionSurface';
import {useMolcajeteClient} from './useMolcajeteClient';
import {useMenuShortcut} from './useMenuShortcut';
import {useClipboardSync} from './useClipboardSync';
import StatusOverlay from './StatusOverlay';
import SessionMenuButton from './SessionMenuButton';
import {FullScreenVideoSwitch, KeyboardCaptureSwitch, TouchModeSelector, type ScaleMode} from './SessionMenu';
import ClipboardSection from './ClipboardSection';
import {CornerBadges, RecordingBadge} from './SessionBadges';
import {REFRESH_MS, sharingApi} from './sharing';
import {toggleKeyboardCapture, useBeforeUnload, useKeyboardCapture} from './useKeyboardCapture';
import {useTouchMode} from './touchMode';

const styles = stylex.create({
  frame: {
    position: 'fixed',
    inset: 0,
    paddingTop: 'var(--app-top-inset)',
    display: 'flex',
    flexDirection: 'column',
    backgroundColor: 'black',
    overscrollBehavior: 'none',
  },
  display: {position: 'relative', flexGrow: 1, minHeight: 0, overflow: 'hidden', touchAction: 'none'},
});

/** A share link's token, or the tunnel id of the session an administrator watches. */
export type JoinTarget = {kind: 'link' | 'watch'; id: string};

type Joined = {connectionName: string; owner: string; readOnly: boolean};

/** Statuses the gateway closes a joined tunnel with, as this page explains them. */
const ENDED: Record<number, {title: MessageKey; detail: MessageKey}> = {
  // RESOURCE_NOT_FOUND
  0x0204: {
    title: 'session.joined.notAvailableTitle',
    detail: 'session.joined.notAvailableDetail',
  },
  // CLIENT_FORBIDDEN
  0x0303: {
    title: 'session.events.accessRemovedTitle',
    detail: 'session.joined.accessRemovedDetail',
  },
  // SESSION_CLOSED
  0x020b: {
    title: 'session.events.endedByAdminTitle',
    detail: 'session.events.endedByAdminDetail',
  },
};

const leave = () => navigate(href.connections);

function useJoined({kind, id}: JoinTarget) {
  const [joined, setJoined] = useState<Joined | null>(null);
  useEffect(() => {
    let isCurrent = true;
    const found =
      kind === 'link'
        ? sharingApi.describeLink(id).then(link => ({
            connectionName: link.connectionName,
            owner: link.owner,
            readOnly: link.readOnly,
          }))
        : sessionsApi.live().then(list => {
            const session = list.find(s => s.id === id);
            return session
              ? {connectionName: session.connectionName, owner: session.username, readOnly: true}
              : null;
          });
    found.then(
      value => isCurrent && setJoined(value),
      () => {}, // The tunnel reports what went wrong.
    );
    return () => {
      isCurrent = false;
    };
  }, [kind, id]);
  return joined;
}

/** Whether the session joined is being recorded, checked every few seconds while connected. */
function useIsRecorded({kind, id}: JoinTarget, isConnected: boolean): boolean {
  const [isRecorded, setIsRecorded] = useState(false);
  useEffect(() => {
    if (!isConnected) return;
    let isCurrent = true;
    const check = () => {
      const recorded =
        kind === 'link'
          ? sharingApi.describeLink(id).then(link => link.recording)
          : sessionsApi.live().then(list => list.find(s => s.id === id)?.recording ?? false);
      recorded.then(
        value => isCurrent && setIsRecorded(value),
        () => {}, // The tunnel reports a session that ended.
      );
    };
    check();
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') check();
    }, REFRESH_MS);
    return () => {
      isCurrent = false;
      clearInterval(timer);
    };
  }, [kind, id, isConnected]);
  return isConnected && isRecorded;
}

/** Tells once when the session turns out to be recorded: on joining, or when recording starts. */
function useRecordingNotice(isRecorded: boolean) {
  const showToast = useToast();
  const wasRecorded = useRef(false);
  useEffect(() => {
    if (isRecorded && !wasRecorded.current) {
      showToast({body: translate('session.joined.recordedToast'), autoHideDuration: 6000});
    }
    wasRecorded.current = isRecorded;
  }, [isRecorded, showToast]);
}

export default function JoinedSessionPage({kind, id}: JoinTarget) {
  useSessionSurface();
  const t = useT();
  const showToast = useToast();
  const displayRef = useRef<HTMLDivElement>(null);
  const [session, dispatch] = useSessionEvents();
  const joined = useJoined({kind, id});
  const [isMenuOpen, setIsMenuOpen] = useState(false);
  const [scaleMode, setScaleMode] = useState<ScaleMode>('fit');
  const [clipboardSync, setClipboardSync] = useState(true);
  const hasTouchScreen = useMediaQuery('(any-pointer: coarse)');
  const [touchMode, setTouchMode] = useTouchMode();

  const onEvent = useCallback(
    (event: SessionEvent) => {
      if (event.type === 'error' && event.detail.message.startsWith('tunnel closed')) {
        const ended = event.detail.code === undefined ? undefined : ENDED[event.detail.code];
        if (ended) {
          dispatch({type: 'failed', title: translate(ended.title), detail: translate(ended.detail)});
          return;
        }
      }
      dispatch(event);
    },
    [dispatch],
  );
  const onStartFailed = useCallback(
    (detail: string) =>
      dispatch({type: 'failed', title: translate('session.ironrdp.startFailedTitle'), detail}),
    [dispatch],
  );
  const tunnelParameters = useCallback(
    (): Record<string, string> => (kind === 'link' ? {join: id} : {shadow: id}),
    [kind, id],
  );
  const {client, mode, connect} = useMolcajeteClient({
    displayRef,
    connectionId: '',
    tunnelParameters,
    onEvent,
    onStartFailed,
  });

  // The owner's window decides the size of the remote display.
  useEffect(() => {
    if (mode) client()?.set_auto_resize(false);
  }, [mode, client]);

  const setMenuOpen = useCallback(
    (open: boolean) => {
      setIsMenuOpen(open);
      if (open) client()?.release_keys();
      else client()?.focus();
    },
    [client],
  );
  const toggleMenu = useCallback(() => setMenuOpen(!isMenuOpen), [isMenuOpen, setMenuOpen]);
  useMenuShortcut(toggleMenu);

  const isConnected = session.status.kind === 'connected';
  const canControl = joined !== null && !joined.readOnly;
  useEffect(() => {
    if (mode) client()?.set_touch_mode(canControl ? touchMode : 'direct');
  }, [mode, client, canControl, touchMode]);
  const keyboardCapture = useKeyboardCapture(isConnected);
  useBeforeUnload(isConnected);
  const canCaptureKeyboard = canControl && keyboardCapture.isSupported;
  const onKeyboardCaptureChange = (capture: boolean) =>
    toggleKeyboardCapture(
      capture,
      keyboardCapture,
      () => setMenuOpen(false),
      () => showToast({body: t('session.menu.captureKeyboardFailedToast'), type: 'error'}),
    );
  const sendClipboardRef = useRef((_text: string) => {});
  const onAutoSendClipboard = useCallback((text: string) => sendClipboardRef.current(text), []);
  const {readAccess, requestReadAccess, noteManualSend} = useClipboardSync({
    displayRef,
    enabled: clipboardSync,
    isConnected,
    canCopy: false,
    canPaste: canControl,
    isTerminal: false,
    onSend: onAutoSendClipboard,
  });
  useEffect(() => {
    sendClipboardRef.current = text => {
      dispatch({type: 'clipboard', detail: text});
      client()?.send_clipboard(text);
    };
  });
  const isRecorded = useIsRecorded({kind, id}, isConnected);
  useRecordingNotice(isRecorded);
  // The owner leaving closes the tunnel normally.
  const status =
    session.status.kind === 'disconnected'
      ? {
          kind: 'failed' as const,
          title: t('session.joined.endedTitle'),
          detail: t('session.joined.endedDetail'),
        }
      : session.status;
  const fallbackName = t('session.joined.fallbackName');
  const connectionName = joined?.connectionName ?? fallbackName;
  const subtitle = joined
    ? joined.readOnly
      ? t('session.joined.subtitleWatching', {owner: joined.owner})
      : t('session.joined.subtitleControlling', {owner: joined.owner})
    : fallbackName;

  return (
    <>
      <div {...stylex.props(styles.frame)}>
        <div ref={displayRef} {...stylex.props(styles.display)} />
      </div>
      {status.kind !== 'connected' && (
        <StatusOverlay
          status={status}
          connectionName={connectionName}
          onReconnect={() => {
            dispatch({type: 'reconnecting'});
            connect();
          }}
          onLeave={leave}
        />
      )}
      <CornerBadges>{isRecorded && <RecordingBadge />}</CornerBadges>
      {isConnected && <SessionMenuButton onOpen={() => setMenuOpen(true)} />}

      <Drawer isOpen={isMenuOpen} onOpenChange={setMenuOpen} label={t('session.menu.label')} width={420}>
        <Layout
          header={
            <DrawerHeader
              title={connectionName}
              subtitle={
                <VStack gap={1}>
                  <Text color="secondary">{subtitle}</Text>
                  <HStack gap={1} vAlign="center">
                    <Text color="secondary">
                      {formatParts(t('session.menu.shortcutToClose'), {
                        key: <Kbd keys="ctrl+alt+shift" />,
                      })}
                    </Text>
                  </HStack>
                </VStack>
              }
              onOpenChange={setMenuOpen}
            />
          }
          content={
            <LayoutContent>
              <VStack gap={5}>
                {canControl && (
                  <>
                    <ClipboardSection
                      canCopy={false}
                      canPaste
                      isTerminal={false}
                      hasKeyboard
                      keyBar={null}
                      clipboard={session.clipboard}
                      onClipboardChange={text => {
                        noteManualSend();
                        dispatch({type: 'clipboard', detail: text});
                        client()?.send_clipboard(text);
                      }}
                      clipboardSync={clipboardSync}
                      onClipboardSyncChange={enabled => {
                        setClipboardSync(enabled);
                        if (enabled) requestReadAccess();
                      }}
                      clipboardReadAccess={readAccess}
                      onRequestClipboardRead={requestReadAccess}
                      manualDescription={t('session.joined.clipboardDescription')}
                    />
                    <Divider />
                  </>
                )}
                <VStack gap={4}>
                  <Heading level={3}>{t('session.menu.displayHeading')}</Heading>
                  <Selector
                    label={t('session.menu.fit')}
                    description={t('session.joined.fitDescription')}
                    value={scaleMode}
                    onChange={value => {
                      const mode = (value ?? 'fit') as ScaleMode;
                      setScaleMode(mode);
                      client()?.set_scale_mode(mode);
                    }}
                    options={[
                      {value: 'fit', label: t('session.menu.fitWindow')},
                      {value: 'native', label: t('session.menu.fitNative')},
                    ]}
                  />
                  {session.videoMode !== null && (
                    <FullScreenVideoSwitch
                      value={session.videoMode === 'full-screen'}
                      onChange={isFullScreen =>
                        client()?.send_argv('video-mode', isFullScreen ? 'full-screen' : 'auto')
                      }
                    />
                  )}
                </VStack>
                {(canCaptureKeyboard || (canControl && hasTouchScreen)) && (
                  <>
                    <Divider />
                    <VStack gap={4}>
                      <Heading level={3}>{t('session.menu.inputHeading')}</Heading>
                      {canCaptureKeyboard && (
                        <KeyboardCaptureSwitch
                          value={keyboardCapture.isActive}
                          onChange={onKeyboardCaptureChange}
                        />
                      )}
                      {canControl && hasTouchScreen && (
                        <TouchModeSelector value={touchMode} onChange={setTouchMode} />
                      )}
                    </VStack>
                  </>
                )}
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={2} hAlign="end">
                <Button
                  label={t('session.joined.leave')}
                  variant="destructive"
                  onClick={() => {
                    void keyboardCapture.exit();
                    leave();
                  }}
                />
              </HStack>
            </LayoutFooter>
          }
        />
      </Drawer>
    </>
  );
}
