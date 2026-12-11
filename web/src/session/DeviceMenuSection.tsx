import {Heading} from '@astryxdesign/core/Heading';
import {Selector} from '@astryxdesign/core/Selector';
import {VStack} from '@astryxdesign/core/Stack';
import {Switch} from '@astryxdesign/core/Switch';
import {useT} from '../i18n';
import type {MediaDeviceOption} from './microphone';

export type DeviceControl = {
  isEnabled: boolean;
  isActive: boolean;
  isBusy: boolean;
  error: string | null;
  devices: MediaDeviceOption[];
  selectedDeviceId: string;
  onToggle: (enabled: boolean) => void;
  onDeviceChange: (deviceId: string) => void;
};

type Props = {
  microphone: DeviceControl | null;
  camera: DeviceControl | null;
};

/** Microphone and camera redirection toggles shared by session menus. */
export default function DeviceMenuSection({microphone, camera}: Props) {
  const t = useT();
  if (!microphone && !camera) return null;

  return (
    <VStack gap={4}>
      <Heading level={3}>{t('session.devices.heading')}</Heading>
      {microphone && (
        <VStack gap={3}>
          <Switch
            label={t('session.devices.microphone')}
            description={
              microphone.isEnabled
                ? microphone.isActive
                  ? t('session.devices.microphoneActive')
                  : t('session.devices.microphoneWaiting')
                : t('session.devices.microphoneDescription')
            }
            value={microphone.isEnabled}
            isLoading={microphone.isBusy}
            status={microphone.error ? {type: 'error', message: microphone.error} : undefined}
            onChange={microphone.onToggle}
          />
          {microphone.isEnabled && microphone.devices.length > 1 && (
            <Selector
              label={t('session.devices.microphoneDevice')}
              value={microphone.selectedDeviceId || undefined}
              options={microphone.devices.map(d => ({value: d.deviceId, label: d.label}))}
              onChange={value => value && microphone.onDeviceChange(value)}
            />
          )}
        </VStack>
      )}
      {camera && (
        <VStack gap={3}>
          <Switch
            label={t('session.devices.camera')}
            description={
              camera.isEnabled
                ? camera.isActive
                  ? t('session.devices.cameraActive')
                  : t('session.devices.cameraWaiting')
                : t('session.devices.cameraDescription')
            }
            value={camera.isEnabled}
            isLoading={camera.isBusy}
            status={camera.error ? {type: 'error', message: camera.error} : undefined}
            onChange={camera.onToggle}
          />
          {camera.isEnabled && camera.devices.length > 1 && (
            <Selector
              label={t('session.devices.cameraDevice')}
              value={camera.selectedDeviceId || undefined}
              options={camera.devices.map(d => ({value: d.deviceId, label: d.label}))}
              onChange={value => value && camera.onDeviceChange(value)}
            />
          )}
        </VStack>
      )}
    </VStack>
  );
}
