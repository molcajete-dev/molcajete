import {useCallback, useEffect, useRef, useState} from 'react';
import * as stylex from '@stylexjs/stylex';
import {Drawer, DrawerHeader} from '@astryxdesign/core/Drawer';
import {Layout, LayoutContent, LayoutFooter} from '@astryxdesign/core/Layout';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Button} from '@astryxdesign/core/Button';
import {Kbd} from '@astryxdesign/core/Kbd';
import {Text} from '@astryxdesign/core/Text';
import {api, errorMessage, type PluginSession} from '../api';
import {defaultThemeSlug} from '../astryx-themes';
import {useI18n} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import StatusOverlay from './StatusOverlay';
import SessionMenuButton from './SessionMenuButton';
import {useMenuShortcut} from './useMenuShortcut';
import type {ConnectionStatus} from './useSessionEvents';
import {useSessionSurface} from './useSessionSurface';
import {useBeforeUnload} from './useKeyboardCapture';
import {
  buildHostDisconnectMessage,
  buildHostInitMessage,
  parsePluginMessage,
  type PluginBridgeStats,
} from './pluginBridge';

const styles = stylex.create({
  frame: {
    position: 'fixed',
    top: 'var(--app-top-inset)',
    left: 0,
    right: 0,
    bottom: 0,
    width: '100%',
    height: 'calc(100% - var(--app-top-inset))',
    borderWidth: 0,
    display: 'block',
    backgroundColor: 'black',
  },
});

/**
 * The plugin's client runs in a sandboxed frame with an opaque origin, which
 * no `targetOrigin` can name. What the host sends there (theme, locale,
 * connection name) is nothing a page that replaced the client may not see.
 */
const PLUGIN_FRAME_ORIGIN = '*';

/** Wait briefly after iframe load before auto-revealing plugins that omit bridge events. */
const IFRAME_LOAD_FALLBACK_MS = 2000;

type Props = {
  connectionId: string;
  connectionName: string;
  ticket?: string;
  onLeave?: () => void;
};

export default function PluginSessionPage({connectionId, connectionName, ticket, onLeave}: Props) {
  useSessionSurface();
  const {locale, t} = useI18n();
  const [session, setSession] = useState<PluginSession | null>(null);
  const [status, setStatus] = useState<ConnectionStatus>({kind: 'connecting'});
  const [attempt, setAttempt] = useState(0);
  const [isMenuOpen, setIsMenuOpen] = useState(false);

  const iframeRef = useRef<HTMLIFrameElement>(null);
  const sessionRef = useRef<PluginSession | null>(null);
  const statsRef = useRef<PluginBridgeStats | null>(null);
  const bridgeActiveRef = useRef(false);
  const loadTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const endActiveSession = useCallback((keepalive = false) => {
    const active = sessionRef.current;
    if (!active) return;
    sessionRef.current = null;
    try {
      iframeRef.current?.contentWindow?.postMessage(buildHostDisconnectMessage(), PLUGIN_FRAME_ORIGIN);
    } catch {
      // Ignore postMessage errors during teardown.
    }
    api.endPluginSession(active.sessionId, active.sessionToken, keepalive).catch(() => {});
  }, []);

  useEffect(() => {
    let isCurrent = true;
    bridgeActiveRef.current = false;
    statsRef.current = null;
    clearTimeout(loadTimerRef.current);

    const open = ticket ? api.createTicketPluginSession(ticket) : api.createPluginSession(connectionId);

    open.then(
      created => {
        if (!isCurrent) {
          api.endPluginSession(created.sessionId, created.sessionToken, true).catch(() => {});
          return;
        }
        sessionRef.current = created;
        setSession(created);
      },
      err => {
        if (!isCurrent) return;
        setStatus({
          kind: 'failed',
          title: t('session.plugin.startFailedTitle'),
          detail: errorMessage(err),
        });
      },
    );

    const onPageHide = () => endActiveSession(true);
    window.addEventListener('pagehide', onPageHide);

    return () => {
      isCurrent = false;
      clearTimeout(loadTimerRef.current);
      window.removeEventListener('pagehide', onPageHide);
      endActiveSession(true);
      setSession(null);
    };
  }, [connectionId, ticket, attempt, endActiveSession, t]);

  useEffect(() => {
    if (!session) return;
    let isCurrent = true;
    const intervalMs = Math.max(2000, session.heartbeatIntervalMs);
    const timer = setInterval(() => {
      api
        .heartbeatPluginSession(session.sessionId, session.sessionToken, statsRef.current ?? undefined)
        .catch(err => {
          if (!isCurrent) return;
          if (
            err &&
            typeof err === 'object' &&
            'status' in err &&
            (err.status === 404 || err.status === 401)
          ) {
            sessionRef.current = null;
            setStatus({kind: 'disconnected'});
          }
        });
    }, intervalMs);
    return () => {
      isCurrent = false;
      clearInterval(timer);
    };
  }, [session]);

  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      // The frame's origin is opaque ("null"), so the window it came from is what identifies it.
      if (!iframeRef.current || event.source !== iframeRef.current.contentWindow) return;
      const msg = parsePluginMessage(event.data);
      if (!msg) return;

      bridgeActiveRef.current = true;
      clearTimeout(loadTimerRef.current);

      switch (msg.type) {
        case 'molcajete:plugin:ready':
          iframeRef.current.contentWindow?.postMessage(
            buildHostInitMessage({
              theme: defaultThemeSlug,
              locale,
              connectionName,
            }),
            PLUGIN_FRAME_ORIGIN,
          );
          break;
        case 'molcajete:plugin:status':
          if (msg.status.kind === 'failed') {
            setStatus({
              kind: 'failed',
              title: msg.status.title || t('session.plugin.startFailedTitle'),
              detail: msg.status.detail || t('session.events.connectionLostDetail'),
            });
          } else {
            setStatus(msg.status);
          }
          break;
        case 'molcajete:plugin:open-menu':
          setIsMenuOpen(true);
          break;
        case 'molcajete:plugin:stats':
          statsRef.current = {...statsRef.current, ...msg.stats};
          break;
        case 'molcajete:plugin:leave':
          endActiveSession(false);
          if (onLeave) {
            onLeave();
          } else {
            setStatus({kind: 'disconnected'});
          }
          break;
      }
    };
    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, [connectionName, locale, onLeave, endActiveSession, t]);

  const onIframeLoad = () => {
    if (bridgeActiveRef.current) return;
    clearTimeout(loadTimerRef.current);
    loadTimerRef.current = setTimeout(() => {
      if (!bridgeActiveRef.current && sessionRef.current) {
        setStatus(current => (current.kind === 'connecting' ? {kind: 'connected'} : current));
      }
    }, IFRAME_LOAD_FALLBACK_MS);
  };

  const toggleMenu = useCallback(() => setIsMenuOpen(open => !open), []);
  useMenuShortcut(toggleMenu);

  const reconnectSession = useCallback(() => {
    setSession(null);
    setStatus({kind: 'connecting'});
    setAttempt(n => n + 1);
  }, []);

  const leave = () => {
    setIsMenuOpen(false);
    endActiveSession(false);
    if (onLeave) {
      onLeave();
    } else {
      setStatus({kind: 'disconnected'});
    }
  };

  const isConnected = status.kind === 'connected';
  useBeforeUnload(isConnected);

  return (
    <>
      {session && (
        <iframe
          ref={iframeRef}
          src={session.iframeUrl}
          allow={session.iframeAllow.join('; ')}
          sandbox={session.iframeSandbox.join(' ')}
          referrerPolicy="no-referrer"
          title={connectionName}
          onLoad={onIframeLoad}
          {...stylex.props(styles.frame)}
        />
      )}
      {status.kind !== 'connected' && (
        <StatusOverlay
          status={status}
          connectionName={connectionName}
          onReconnect={ticket ? undefined : reconnectSession}
          onLeave={onLeave}
        />
      )}
      {isConnected && <SessionMenuButton onOpen={() => setIsMenuOpen(true)} />}
      <Drawer isOpen={isMenuOpen} onOpenChange={setIsMenuOpen} label={t('session.menu.label')} width={360}>
        <Layout
          header={
            <DrawerHeader
              title={connectionName}
              subtitle={
                <HStack gap={1} vAlign="center">
                  <Text color="secondary">
                    {formatParts(t('session.menu.shortcutToClose'), {
                      key: <Kbd keys="ctrl+alt+shift" />,
                    })}
                  </Text>
                </HStack>
              }
              onOpenChange={setIsMenuOpen}
            />
          }
          content={
            <LayoutContent>
              <VStack gap={4}>
                <Text color="secondary">{t('session.plugin.menuDescription')}</Text>
                {!ticket && (
                  <Button
                    label={t('session.status.reconnect')}
                    variant="secondary"
                    onClick={() => {
                      setIsMenuOpen(false);
                      reconnectSession();
                    }}
                  />
                )}
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={2} hAlign="end">
                <Button label={t('session.menu.disconnect')} variant="destructive" onClick={leave} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Drawer>
    </>
  );
}
