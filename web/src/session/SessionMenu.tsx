import {useState} from 'react';
import {Drawer, DrawerHeader} from '@astryxdesign/core/Drawer';
import {Layout, LayoutContent, LayoutFooter} from '@astryxdesign/core/Layout';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Selector} from '@astryxdesign/core/Selector';
import {Switch} from '@astryxdesign/core/Switch';
import {Slider} from '@astryxdesign/core/Slider';
import {Button} from '@astryxdesign/core/Button';
import {Badge} from '@astryxdesign/core/Badge';
import {Divider} from '@astryxdesign/core/Divider';
import {Icon} from '@astryxdesign/core/Icon';
import {Kbd} from '@astryxdesign/core/Kbd';
import {StatusDot} from '@astryxdesign/core/StatusDot';
import {Tab, TabList} from '@astryxdesign/core/TabList';
import {Text} from '@astryxdesign/core/Text';
import {Heading} from '@astryxdesign/core/Heading';
import {FolderIcon} from '@heroicons/react/24/outline';
import {useT} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import {automaticScaleLabel, scaleOptionsWith} from './displayScale';
import {TEXT_SIZE, clampTextSize, type RemoteScale} from './displaySettings';
import type {ClipboardReadAccess} from './clipboardSync';
import ClipboardSection from './ClipboardSection';
import DeviceMenuSection, {type DeviceControl} from './DeviceMenuSection';
import RecordingSection from './RecordingSection';
import SharingSection from './SharingSection';
import {canShowRecording, hasShareTab, sessionMenuIndicators, type SessionMenuTab} from './menuState';
import type {SharedSession} from './sharing';
import type {TouchMode} from './touchMode';
import type {Restrictions} from './useConnection';

export type ScaleMode = 'fit' | 'native';

/** How the remote desktop follows the window (RDP). */
export type RemoteDisplay = {
  scale: RemoteScale;
  resize: boolean;
  /** False when the server cannot change its display while connected. */
  canChange: boolean;
};

// macOS has no 한/영 key and switches input sources with Caps Lock.
const isMacPlatform = typeof navigator !== 'undefined' && /mac/i.test(navigator.platform);

type Props = {
  isOpen: boolean;
  onOpenChange: (isOpen: boolean) => void;
  connectionName: string;
  pageId: string;
  /** Terminals copy and paste with shortcuts, shown under the clipboard. */
  isTerminal: boolean;
  /** False on a device used by finger: shortcuts are not shown there. */
  hasKeyboard: boolean;
  /** What the connection turns off. */
  restrictions: Restrictions;
  clipboard: string;
  onClipboardChange: (text: string) => void;
  clipboardSync: boolean;
  onClipboardSyncChange: (enabled: boolean) => void;
  clipboardReadAccess: ClipboardReadAccess;
  onRequestClipboardRead: () => void;
  scaleMode: ScaleMode;
  onScaleModeChange: (mode: ScaleMode) => void;
  /** `null` for protocols whose remote display the menu cannot change. */
  remoteDisplay: RemoteDisplay | null;
  onRemoteScaleChange: (scale: RemoteScale) => void;
  onResizeToWindowChange: (resize: boolean) => void;
  /** The text size of a terminal, in points; `null` for a desktop. */
  textSize: number | null;
  onTextSizeChange: (size: number) => void;
  /** Whether the session key bar shows; `null` when the session has none to show. */
  keyBar: boolean | null;
  onKeyBarChange: (shows: boolean) => void;
  /** Whether keyboard-capture full screen is active; `null` when unsupported or read-only. */
  keyboardCapture: boolean | null;
  onKeyboardCaptureChange: (capture: boolean) => void;
  /** Whether the whole screen goes as video; `null` when the session streams no video. */
  fullScreenVideo: boolean | null;
  onFullScreenVideoChange: (isFullScreen: boolean) => void;
  showStats: boolean;
  onShowStatsChange: (show: boolean) => void;
  /** `null` when the connection has no remote input method to compose with. */
  remoteComposition: boolean | null;
  onRemoteCompositionChange: (isRemote: boolean) => void;
  onCtrlAltDel: () => void;
  /** Reconnects with IronRDP's client; `null` when the connection does not allow it. */
  onSwitchClient: (() => void) | null;
  onDisconnect: () => void;
  /** Live session state for recording and sharing, or `null` on ticket links. */
  shared: SharedSession | null;
  onSharedChange: () => void;
  activeTransferCount: number;
  /** Opens the file panel; `null` when the connection shares no files. */
  onOpenFiles: (() => void) | null;
  /** Microphone redirection controls; `null` when unavailable. */
  microphone?: DeviceControl | null;
  /** Camera redirection controls; `null` when unavailable. */
  camera?: DeviceControl | null;
  /** How touch screens control the remote mouse; `null` when no touch screen or unused. */
  touchMode?: TouchMode | null;
  onTouchModeChange?: (mode: TouchMode) => void;
};

type KeyboardCaptureSwitchProps = {value: boolean; onChange: (capture: boolean) => void};

/** Enters full screen and locks reserved browser shortcuts for the remote session. */
export function KeyboardCaptureSwitch({value, onChange}: KeyboardCaptureSwitchProps) {
  const t = useT();
  return (
    <Switch
      label={t('session.menu.captureKeyboard')}
      description={
        isMacPlatform ? t('session.menu.captureKeyboardDescMac') : t('session.menu.captureKeyboardDescOther')
      }
      value={value}
      onChange={onChange}
    />
  );
}

type FullScreenVideoSwitchProps = {value: boolean; onChange: (isFullScreen: boolean) => void};

/** Streams the whole screen as video instead of only the parts that move a lot. */
export function FullScreenVideoSwitch({value, onChange}: FullScreenVideoSwitchProps) {
  const t = useT();
  return (
    <Switch
      label={t('session.menu.fullScreenVideo')}
      description={t('session.menu.fullScreenVideoDescription')}
      value={value}
      onChange={onChange}
    />
  );
}

type TouchModeSelectorProps = {value: TouchMode; onChange: (mode: TouchMode) => void};

/** Chooses between trackpad and direct touch mouse control on touch screens. */
export function TouchModeSelector({value, onChange}: TouchModeSelectorProps) {
  const t = useT();
  return (
    <Selector
      label={t('session.menu.touchMode')}
      description={t('session.menu.touchModeDescription')}
      value={value}
      onChange={next => {
        if (next === 'trackpad' || next === 'direct') onChange(next);
      }}
      options={[
        {value: 'trackpad', label: t('session.menu.touchModeTrackpad')},
        {value: 'direct', label: t('session.menu.touchModeDirect')},
      ]}
    />
  );
}

/** The Ctrl+Alt+Shift menu: files, clipboard, display, input, stats, recording, sharing and keys. */
export default function SessionMenu(props: Props) {
  const t = useT();
  const {isOpen, onOpenChange, connectionName, remoteDisplay} = props;
  const [activeTab, setActiveTab] = useState<SessionMenuTab>('controls');
  const showShareTab = hasShareTab(props.shared);
  const currentTab: SessionMenuTab = activeTab === 'share' && !showShareTab ? 'controls' : activeTab;

  const canCopy = !props.restrictions.disableCopy;
  const canPaste = !props.restrictions.disablePaste && !props.restrictions.readOnly;
  const isDisplayFixed = remoteDisplay !== null && !remoteDisplay.canChange;
  const cannotChange = t('session.menu.cannotChangeDisplay');
  const scaleValue =
    remoteDisplay === null || remoteDisplay.scale === 'auto' ? 'auto' : String(remoteDisplay.scale);

  const indicators = sessionMenuIndicators({
    clipboardSync: props.clipboardSync,
    canPaste,
    clipboardReadAccess: props.clipboardReadAccess,
    isTerminal: props.isTerminal,
    scaleMode: props.scaleMode,
    fullScreenVideo: props.fullScreenVideo,
    keyboardCapture: props.keyboardCapture === true,
    activeTransfers: props.activeTransferCount,
    shared: props.shared,
  });

  const controlsEndContent =
    indicators.activeTransfers > 0 ? (
      <Badge variant="info" label={String(indicators.activeTransfers)} />
    ) : indicators.controlsAttention ? (
      <StatusDot variant="warning" label={t('session.menu.clipboardAttention')} />
    ) : undefined;

  const displayEndContent =
    indicators.displayOverrides > 0 ? (
      <Badge variant="neutral" label={String(indicators.displayOverrides)} />
    ) : undefined;

  const shareEndContent =
    indicators.isRecording && indicators.shareCount > 0 ? (
      <HStack gap={1} vAlign="center">
        <StatusDot variant="error" isPulsing label={t('session.badges.recording')} />
        <Badge variant="neutral" label={String(indicators.shareCount)} />
      </HStack>
    ) : indicators.isRecording ? (
      <StatusDot variant="error" isPulsing label={t('session.badges.recording')} />
    ) : indicators.shareCount > 0 ? (
      <Badge variant="neutral" label={String(indicators.shareCount)} />
    ) : undefined;

  const hasDisplaySection = props.textSize !== null || !props.isTerminal;
  const hasInputSection =
    props.keyboardCapture !== null ||
    props.keyBar !== null ||
    props.remoteComposition !== null ||
    props.touchMode != null;

  return (
    <Drawer isOpen={isOpen} onOpenChange={onOpenChange} label={t('session.menu.label')} width={420}>
      <Layout
        header={
          <VStack gap={0}>
            <DrawerHeader
              title={connectionName}
              subtitle={
                props.hasKeyboard ? (
                  <HStack gap={1} vAlign="center">
                    <Text color="secondary">
                      {formatParts(t('session.menu.shortcutToClose'), {
                        key: <Kbd keys="ctrl+alt+shift" />,
                      })}
                    </Text>
                  </HStack>
                ) : undefined
              }
              onOpenChange={onOpenChange}
            />
            <VStack paddingInline={4}>
              <TabList
                value={currentTab}
                onChange={v => setActiveTab(v as SessionMenuTab)}
                role="tablist"
                hasDivider>
                <Tab
                  value="controls"
                  label={t('session.menu.tabControls')}
                  panelId="session-menu-panel-controls"
                  endContent={controlsEndContent}
                />
                <Tab
                  value="display"
                  label={t('session.menu.tabDisplay')}
                  panelId="session-menu-panel-display"
                  endContent={displayEndContent}
                />
                {showShareTab && (
                  <Tab
                    value="share"
                    label={t('session.menu.tabShare')}
                    panelId="session-menu-panel-share"
                    endContent={shareEndContent}
                  />
                )}
              </TabList>
            </VStack>
          </VStack>
        }
        content={
          <LayoutContent>
            <VStack gap={5} id={`session-menu-panel-${currentTab}`} role="tabpanel">
              {currentTab === 'controls' && (
                <>
                  {props.onOpenFiles && (
                    <>
                      <Button
                        label={t('session.menu.files')}
                        icon={<Icon icon={FolderIcon} />}
                        endContent={
                          props.activeTransferCount > 0 ? (
                            <Badge variant="info" label={String(props.activeTransferCount)} />
                          ) : undefined
                        }
                        width="100%"
                        onClick={props.onOpenFiles}
                      />
                      <Divider />
                    </>
                  )}
                  <ClipboardSection
                    canCopy={canCopy}
                    canPaste={canPaste}
                    isTerminal={props.isTerminal}
                    hasKeyboard={props.hasKeyboard}
                    keyBar={props.keyBar}
                    clipboard={props.clipboard}
                    onClipboardChange={props.onClipboardChange}
                    clipboardSync={props.clipboardSync}
                    onClipboardSyncChange={props.onClipboardSyncChange}
                    clipboardReadAccess={props.clipboardReadAccess}
                    onRequestClipboardRead={props.onRequestClipboardRead}
                  />
                  <Divider />
                  {(props.microphone || props.camera) && (
                    <>
                      <DeviceMenuSection
                        microphone={props.microphone ?? null}
                        camera={props.camera ?? null}
                      />
                      <Divider />
                    </>
                  )}
                  <VStack gap={4}>
                    <Heading level={3}>{t('session.menu.toolsHeading')}</Heading>
                    <Switch
                      label={t('session.menu.showStats')}
                      value={props.showStats}
                      onChange={props.onShowStatsChange}
                    />
                    {props.onSwitchClient && (
                      <VStack gap={2}>
                        <Button
                          label={t('session.menu.reconnectWithIronRdp')}
                          variant="secondary"
                          onClick={props.onSwitchClient}
                        />
                        <Text type="supporting" color="secondary">
                          {t('session.menu.reconnectWithIronRdpDescription')}
                        </Text>
                      </VStack>
                    )}
                  </VStack>
                </>
              )}

              {currentTab === 'display' && (
                <>
                  {props.textSize !== null ? (
                    <VStack gap={4}>
                      <Heading level={3}>{t('session.menu.terminalHeading')}</Heading>
                      <Slider
                        label={t('session.menu.textSize')}
                        description={t('session.menu.textSizeDescription')}
                        value={clampTextSize(props.textSize)}
                        onChange={(size: number | [number, number]) => props.onTextSizeChange(size as number)}
                        min={TEXT_SIZE.min}
                        max={TEXT_SIZE.max}
                        step={1}
                        valueDisplay="text"
                        formatValue={size => t('session.menu.textSizeUnit', {size})}
                        marks={[6, 9, 12, 15, 18].map(value => ({value}))}
                      />
                    </VStack>
                  ) : (
                    !props.isTerminal && (
                      <VStack gap={4}>
                        <Heading level={3}>{t('session.menu.displayHeading')}</Heading>
                        {remoteDisplay && (
                          <>
                            <Selector
                              label={t('session.menu.remoteScale')}
                              description={t('session.menu.remoteScaleDescription')}
                              value={scaleValue}
                              onChange={value => {
                                if (value)
                                  props.onRemoteScaleChange(value === 'auto' ? 'auto' : Number(value));
                              }}
                              options={[
                                {value: 'auto', label: automaticScaleLabel(t)},
                                ...scaleOptionsWith(scaleValue),
                              ]}
                              isDisabled={isDisplayFixed}
                              disabledMessage={cannotChange}
                            />
                            <Switch
                              label={t('session.menu.resizeToWindow')}
                              description={t('session.menu.resizeToWindowDescription')}
                              value={remoteDisplay.resize}
                              onChange={props.onResizeToWindowChange}
                              isDisabled={isDisplayFixed}
                              disabledMessage={cannotChange}
                            />
                          </>
                        )}
                        <Selector
                          label={t('session.menu.fit')}
                          description={t('session.menu.fitDescription')}
                          value={props.scaleMode}
                          onChange={value => props.onScaleModeChange((value ?? 'fit') as ScaleMode)}
                          options={[
                            {value: 'fit', label: t('session.menu.fitWindow')},
                            {value: 'native', label: t('session.menu.fitNative')},
                          ]}
                        />
                        {props.fullScreenVideo !== null && (
                          <FullScreenVideoSwitch
                            value={props.fullScreenVideo}
                            onChange={props.onFullScreenVideoChange}
                          />
                        )}
                      </VStack>
                    )
                  )}

                  {hasDisplaySection && hasInputSection && <Divider />}

                  {hasInputSection && (
                    <VStack gap={4}>
                      <Heading level={3}>{t('session.menu.inputHeading')}</Heading>
                      {props.keyboardCapture !== null && (
                        <KeyboardCaptureSwitch
                          value={props.keyboardCapture}
                          onChange={props.onKeyboardCaptureChange}
                        />
                      )}
                      {props.keyBar !== null && (
                        <Switch
                          label={
                            props.isTerminal
                              ? t('session.menu.showTerminalKeys')
                              : t('session.menu.showKeyBar')
                          }
                          description={
                            props.isTerminal
                              ? t('session.menu.showTerminalKeysDescription')
                              : t('session.menu.showKeyBarDescription')
                          }
                          value={props.keyBar}
                          onChange={props.onKeyBarChange}
                        />
                      )}
                      {props.remoteComposition !== null && (
                        <Switch
                          label={t('session.menu.remoteComposition')}
                          description={
                            isMacPlatform
                              ? t('session.menu.remoteCompositionDescMac')
                              : t('session.menu.remoteCompositionDescOther')
                          }
                          value={props.remoteComposition}
                          onChange={props.onRemoteCompositionChange}
                        />
                      )}
                      {props.touchMode != null && props.onTouchModeChange && (
                        <TouchModeSelector value={props.touchMode} onChange={props.onTouchModeChange} />
                      )}
                    </VStack>
                  )}
                </>
              )}

              {currentTab === 'share' && props.shared && (
                <>
                  {canShowRecording(props.shared.recording) && (
                    <>
                      <RecordingSection
                        pageId={props.pageId}
                        recording={props.shared.recording}
                        onChange={props.onSharedChange}
                      />
                      <Divider />
                    </>
                  )}
                  <SharingSection
                    pageId={props.pageId}
                    shared={props.shared}
                    onChange={props.onSharedChange}
                  />
                </>
              )}
            </VStack>
          </LayoutContent>
        }
        footer={
          <LayoutFooter>
            <HStack gap={2} hAlign={!props.isTerminal ? 'between' : 'end'}>
              {!props.isTerminal && (
                <Button
                  label={t('session.menu.ctrlAltDel')}
                  variant="secondary"
                  onClick={props.onCtrlAltDel}
                  isDisabled={props.restrictions.readOnly}
                />
              )}
              <Button
                label={t('session.menu.disconnect')}
                variant="destructive"
                onClick={props.onDisconnect}
              />
            </HStack>
          </LayoutFooter>
        }
      />
    </Drawer>
  );
}
