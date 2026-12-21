// A full-screen RDP session run by IronRDP's web client: RDP in the
// browser, with molcajeted only passing the connection through. The
// connection's stored password stays on the server; the page signs in to
// molcajeted with a one-time credential instead.
import {useCallback, useEffect, useRef, useState} from 'react';
import {useMediaQuery} from '@astryxdesign/core/hooks';
import * as stylex from '@stylexjs/stylex';
import type {UserInteraction} from '@devolutions/iron-remote-desktop';
import {Drawer, DrawerHeader} from '@astryxdesign/core/Drawer';
import {Divider} from '@astryxdesign/core/Divider';
import {Layout, LayoutContent, LayoutFooter} from '@astryxdesign/core/Layout';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Button} from '@astryxdesign/core/Button';
import {Kbd} from '@astryxdesign/core/Kbd';
import {Text} from '@astryxdesign/core/Text';
import {useToast} from '@astryxdesign/core/Toast';
import {api} from '../api';
import {translate, useT} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import StatusOverlay from './StatusOverlay';
import SessionMenuButton from './SessionMenuButton';
import {KeyboardCaptureSwitch, TouchModeSelector} from './SessionMenu';
import {CameraBadge, CornerBadges} from './SessionBadges';
import DeviceMenuSection, {type DeviceControl} from './DeviceMenuSection';
import {
  CameraCapture,
  classifyCameraError,
  detectH264EncodeSupport,
  isCameraSupported,
  listVideoInputDevices,
  type CameraFormat,
} from './camera';
import {isStaleDeviceError, reconcileSelectedDeviceId, type MediaDeviceOption} from './microphone';
import {useMenuShortcut} from './useMenuShortcut';
import type {ConnectionStatus} from './useSessionEvents';
import {useSessionSurface} from './useSessionSurface';
import {describeIronRdpError, ironRdpTunnelUrl, remoteDesktop} from './ironrdp';
import {effectiveDisplay, readDisplayChoices, type ConnectionDisplay} from './displaySettings';
import {blockPageScroll, installIronRdpTouch, type IronRdpTouchHandle} from './ironrdpTouch';
import {useKeyboardOpen} from './useVisibleFrame';
import {toggleKeyboardCapture, useBeforeUnload, useKeyboardCapture} from './useKeyboardCapture';
import {useTouchMode} from './touchMode';

type RdpModule = typeof import('@devolutions/iron-remote-desktop-rdp');

const styles = stylex.create({
  // Touches belong to the remote screen, not to page scrolling or zooming.
  frame: {
    position: 'fixed',
    inset: 0,
    paddingTop: 'var(--app-top-inset)',
    backgroundColor: 'black',
    touchAction: 'none',
    overscrollBehavior: 'none',
  },
  display: {display: 'block', width: '100%', height: '100%', touchAction: 'none'},
});

/** IronRDP's packages, loaded once and only for these sessions (several MB). */
let loading: Promise<RdpModule> | null = null;
function loadIronRdp(): Promise<RdpModule> {
  loading ??= Promise.all([
    import('@devolutions/iron-remote-desktop'),
    import('@devolutions/iron-remote-desktop-rdp'),
  ]).then(async ([, rdp]) => {
    await rdp.init('WARN');
    return rdp;
  });
  loading.catch(() => (loading = null));
  return loading;
}

/** How long the web component may take to start before the page gives up. */
const READY_TIMEOUT_MS = 15_000;

/** Time without a new window size before the remote desktop follows it. */
const RESIZE_DELAY_MS = 300;

/**
 * The desktop for this window now, in device pixels, with the remote scale
 * this browser chose for the connection (else the connection's own `dpi`,
 * else the screen's), as molcajete's client asks for it.
 */
function currentDesktop(connectionId: string, display: ConnectionDisplay) {
  const {scale} = effectiveDisplay(readDisplayChoices(connectionId), display);
  return remoteDesktop(
    {width: window.innerWidth, height: window.innerHeight},
    window.devicePixelRatio,
    scale,
  );
}

type Props = {
  connectionId: string;
  /** The connection's display parameters (`dpi`). */
  display: ConnectionDisplay;
  connectionName: string;
  enableCamera?: boolean;
  onLeave: () => void;
  /** Reconnects with molcajete's client; absent when the connection does not allow switching. */
  onSwitchClient?: () => void;
};

type IronRdpCameraMessage =
  {type: 'start'; width: number; height: number; fps: number; format: CameraFormat} | {type: 'stop'};

export default function IronRdpSessionPage({
  connectionId,
  connectionName,
  display,
  enableCamera = false,
  onLeave,
  onSwitchClient,
}: Props) {
  useSessionSurface();
  const t = useT();
  const showToast = useToast();
  const [rdp, setRdp] = useState<RdpModule | null>(null);
  const [ui, setUi] = useState<UserInteraction | null>(null);
  const [status, setStatus] = useState<ConnectionStatus>({kind: 'connecting'});
  const [attempt, setAttempt] = useState(0);
  const [isMenuOpen, setIsMenuOpen] = useState(false);
  const [camEnabled, setCamEnabled] = useState(false);
  const [cameraRequest, setCameraRequest] = useState<Extract<IronRdpCameraMessage, {type: 'start'}> | null>(
    null,
  );
  const [camBusy, setCamBusy] = useState(false);
  const [camError, setCamError] = useState<string | null>(null);
  const [camDevices, setCamDevices] = useState<MediaDeviceOption[]>([]);
  const [camDeviceId, setCamDeviceId] = useState('');
  const frameRef = useRef<HTMLDivElement>(null);
  const camRef = useRef<CameraCapture | null>(null);
  const camStreaming = camEnabled && cameraRequest !== null;
  const hasTouchScreen = useMediaQuery('(any-pointer: coarse)');
  const [touchMode, setTouchMode] = useTouchMode();
  const touchModeRef = useRef(touchMode);
  const touchHandleRef = useRef<IronRdpTouchHandle | null>(null);
  const lastDesktopRef = useRef<{width: number; height: number; scalePercent: number} | null>(null);

  useEffect(() => {
    touchModeRef.current = touchMode;
    touchHandleRef.current?.setMode(touchMode);
  }, [touchMode]);

  // No scrolling or pull to reload of the page while the session is open.
  useEffect(() => blockPageScroll(), []);

  useEffect(() => {
    let isCurrent = true;
    loadIronRdp().then(
      module => isCurrent && setRdp(module),
      err =>
        isCurrent &&
        setStatus({
          kind: 'failed',
          title: translate('session.ironrdp.startFailedTitle'),
          detail: describeIronRdpError(err).detail,
        }),
    );
    return () => {
      isCurrent = false;
    };
  }, []);

  // The component announces itself with `ready` a few microtasks after it
  // is inserted, sooner than an effect would attach a listener to an element
  // React rendered (on Safari the page waited forever). So it is made here,
  // listened to, and only then inserted.
  useEffect(() => {
    const frame = frameRef.current;
    if (!rdp || !frame) return;
    const element = document.createElement('iron-remote-desktop') as HTMLElement & {module: unknown};
    element.setAttribute('scale', 'fit');
    element.setAttribute('flexcenter', 'true');
    element.setAttribute('writingsuggestions', 'false');
    element.className = stylex.props(styles.display).className ?? '';
    element.module = rdp.Backend;
    const preventContextMenu = (e: Event) => e.preventDefault();
    element.addEventListener('contextmenu', preventContextMenu);
    // Never a spinner forever: a component that does not start says so.
    const timer = setTimeout(
      () =>
        setStatus({
          kind: 'failed',
          title: translate('session.ironrdp.startFailedTitle'),
          detail: translate('session.ironrdp.readyTimeout'),
        }),
      READY_TIMEOUT_MS,
    );
    element.addEventListener('ready', event => {
      clearTimeout(timer);
      setUi((event as CustomEvent<{irgUserInteraction: UserInteraction}>).detail.irgUserInteraction);
    });
    const touchHandle = installIronRdpTouch(element, {
      initialMode: touchModeRef.current,
      cursorHost: frame,
    });
    touchHandleRef.current = touchHandle;
    frame.append(element);
    return () => {
      clearTimeout(timer);
      element.removeEventListener('contextmenu', preventContextMenu);
      touchHandle.dispose();
      touchHandleRef.current = null;
      element.remove();
      setUi(null);
    };
    // Every attempt starts with a new component.
  }, [rdp, attempt]);

  const stopCamera = useCallback(() => {
    camRef.current?.close();
    camRef.current = null;
    setCamEnabled(false);
  }, []);

  const startCamera = useCallback(
    async (deviceId?: string) => {
      setCamBusy(true);
      setCamError(null);
      try {
        const cam = (camRef.current ??= new CameraCapture());
        const opened = await cam.open(deviceId, () => stopCamera());
        setCamEnabled(true);
        setCamDevices(opened.devices);
        setCamDeviceId(opened.selectedDeviceId);
      } catch (err) {
        camRef.current?.close();
        camRef.current = null;
        setCamEnabled(false);
        if (deviceId && isStaleDeviceError(err)) setCamDeviceId('');
        setCamError(classifyCameraError(err));
      } finally {
        setCamBusy(false);
      }
    },
    [stopCamera],
  );

  useEffect(() => {
    if (!rdp || !ui) return;
    let isCurrent = true;
    const run = async () => {
      const grant = await api.ironrdpGrant(connectionId);
      const desktop = currentDesktop(connectionId, display);
      lastDesktopRef.current = desktop;
      let builder = ui
        .configBuilder()
        .withUsername(grant.username)
        .withPassword(grant.password)
        // molcajeted connects to the connection's own host; this only names it.
        .withDestination(connectionId)
        .withProxyAddress(ironRdpTunnelUrl(location, connectionId, grant.token))
        .withAuthToken(grant.token)
        .withDesktopSize({width: desktop.width, height: desktop.height})
        .withExtension(rdp.desktopScaleFactor(desktop.scalePercent))
        .withExtension(rdp.displayControl(true))
        // The graphics pipeline stays on (version 8: progressive RemoteFX and
        // ClearCodec), at 32 bpp as molcajeted asks for it. Without it the
        // screen comes as lossless bitmap tiles, too much for a 4K desktop
        // over a remote line. The pipeline needs the vendored build of the
        // package (web/vendor/iron-remote-desktop-rdp): the published one
        // loses the server's first dynamic channel PDU, and a Windows 11 host
        // then never starts the pipeline.
        .withExtension(rdp.colorDepth(32));

      if (enableCamera && isCameraSupported()) {
        const h264 = await detectH264EncodeSupport();
        if (!isCurrent) return;
        builder = builder
          .withExtension(
            rdp.camera(raw => {
              const msg = raw as IronRdpCameraMessage | null;
              if (!msg) return;
              if (msg.type === 'start') {
                setCameraRequest(msg);
                if (!camRef.current) {
                  showToast({body: translate('session.ironrdp.cameraRequestedToast')});
                }
              } else if (msg.type === 'stop') {
                setCameraRequest(null);
              }
            }),
          )
          .withExtension(rdp.cameraH264(h264))
          .withExtension(rdp.cameraName('Browser camera'));
      }

      const config = builder.build();
      const session = await ui.connect(config);
      if (!isCurrent) return;
      ui.setVisibility(true);
      setStatus({kind: 'connected'});
      await session.run();
      if (isCurrent) setStatus({kind: 'disconnected'});
    };
    run().catch(err => {
      if (isCurrent) setStatus({kind: 'failed', ...describeIronRdpError(err)});
    });
    return () => {
      isCurrent = false;
      camRef.current?.close();
      camRef.current = null;
      setCameraRequest(null);
      setCamEnabled(false);
      lastDesktopRef.current = null;
      ui.shutdown();
    };
  }, [rdp, ui, connectionId, display, enableCamera, showToast]);

  useEffect(() => {
    if (status.kind !== 'connected' || !camEnabled || !cameraRequest || !ui || !rdp || !camRef.current) {
      camRef.current?.stopEncoding();
      return;
    }
    const cam = camRef.current;
    void cam.startEncoding({
      width: cameraRequest.width,
      height: cameraRequest.height,
      fps: cameraRequest.fps,
      format: cameraRequest.format,
      onFrame: frame => {
        try {
          ui.invokeExtension(rdp.cameraSample(frame));
        } catch {
          // Session closed while frame was in flight.
        }
      },
    });
    return () => {
      cam.stopEncoding();
    };
  }, [status.kind, camEnabled, cameraRequest, ui, rdp]);

  const toggleMenu = useCallback(() => setIsMenuOpen(open => !open), []);
  useMenuShortcut(toggleMenu);

  const isConnected = status.kind === 'connected';
  const isCoarsePointer = useMediaQuery('(pointer: coarse)');
  const keyboardOpen = useKeyboardOpen(isConnected && isCoarsePointer, isCoarsePointer, () => {
    const active = document.activeElement;
    return (
      active instanceof HTMLTextAreaElement ||
      active instanceof HTMLInputElement ||
      (active instanceof HTMLElement && active.tagName === 'IRON-REMOTE-DESKTOP')
    );
  });

  // The remote desktop follows the window, except while a mobile on-screen keyboard is open.
  useEffect(() => {
    if (!ui || !isConnected || keyboardOpen) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const applyResize = () => {
      const desktop = currentDesktop(connectionId, display);
      const last = lastDesktopRef.current;
      if (
        last &&
        last.width === desktop.width &&
        last.height === desktop.height &&
        last.scalePercent === desktop.scalePercent
      ) {
        return;
      }
      lastDesktopRef.current = desktop;
      ui.resize(desktop.width, desktop.height, desktop.scalePercent);
    };
    const scheduleResize = () => {
      clearTimeout(timer);
      timer = setTimeout(applyResize, RESIZE_DELAY_MS);
    };
    scheduleResize();
    window.addEventListener('resize', scheduleResize);
    return () => {
      clearTimeout(timer);
      window.removeEventListener('resize', scheduleResize);
    };
  }, [ui, isConnected, keyboardOpen, connectionId, display]);

  useEffect(() => {
    if (!isConnected || !enableCamera) return;
    const mediaDevices = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
    if (!mediaDevices?.addEventListener) return;
    let cancelled = false;
    const syncDevices = () => {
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
  }, [isConnected, enableCamera]);

  const keyboardCapture = useKeyboardCapture(isConnected);
  useBeforeUnload(isConnected);
  const onKeyboardCaptureChange = (capture: boolean) =>
    toggleKeyboardCapture(
      capture,
      keyboardCapture,
      () => setIsMenuOpen(false),
      () => showToast({body: t('session.menu.captureKeyboardFailedToast'), type: 'error'}),
    );
  const reconnect = () => {
    setStatus({kind: 'connecting'});
    setAttempt(n => n + 1);
  };

  const showCameraControl = isConnected && enableCamera && isCameraSupported();
  const cameraControl: DeviceControl | null = showCameraControl
    ? {
        isEnabled: camEnabled,
        isActive: camStreaming,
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

  return (
    <>
      <div ref={frameRef} {...stylex.props(styles.frame)} />
      {status.kind !== 'connected' && (
        <StatusOverlay
          status={status}
          connectionName={connectionName}
          onReconnect={reconnect}
          onLeave={onLeave}
        />
      )}
      <CornerBadges>{isConnected && camEnabled && <CameraBadge isActive={camStreaming} />}</CornerBadges>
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
                <Text color="secondary">{t('session.ironrdp.menuDescription')}</Text>
                {showCameraControl && (
                  <>
                    <Divider />
                    <DeviceMenuSection microphone={null} camera={cameraControl} />
                    <Divider />
                  </>
                )}
                {keyboardCapture.isSupported && (
                  <KeyboardCaptureSwitch
                    value={keyboardCapture.isActive}
                    onChange={onKeyboardCaptureChange}
                  />
                )}
                {hasTouchScreen && <TouchModeSelector value={touchMode} onChange={setTouchMode} />}
                {onSwitchClient && (
                  <Button
                    label={t('session.ironrdp.reconnectWithMolcajete')}
                    variant="secondary"
                    onClick={onSwitchClient}
                  />
                )}
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={2} hAlign="between">
                <Button
                  label={t('session.menu.ctrlAltDel')}
                  variant="secondary"
                  onClick={() => ui?.ctrlAltDel()}
                  isDisabled={!isConnected}
                />
                <Button
                  label={t('session.menu.disconnect')}
                  variant="destructive"
                  onClick={() => {
                    void keyboardCapture.exit();
                    onLeave();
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
