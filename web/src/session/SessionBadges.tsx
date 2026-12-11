import * as stylex from '@stylexjs/stylex';
import {Card} from '@astryxdesign/core/Card';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Icon} from '@astryxdesign/core/Icon';
import {Kbd} from '@astryxdesign/core/Kbd';
import {StatusDot} from '@astryxdesign/core/StatusDot';
import {Text} from '@astryxdesign/core/Text';
import type {ReactNode} from 'react';
import {EyeIcon, MicrophoneIcon, SpeakerXMarkIcon, VideoCameraIcon} from '@heroicons/react/24/outline';
import {useT} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import {formatStats, type SessionStats} from './client';
import {terminalKeys} from './terminal';

const styles = stylex.create({
  topLeft: {
    position: 'fixed',
    top: 'calc(var(--app-top-inset) + 8px)',
    left: 8,
    pointerEvents: 'none',
    whiteSpace: 'pre',
  },
  topCenter: {
    position: 'fixed',
    top: 'calc(var(--app-top-inset) + 8px)',
    left: '50%',
    transform: 'translateX(-50%)',
    pointerEvents: 'none',
  },
  bottomCenter: {
    position: 'fixed',
    bottom: 8,
    left: '50%',
    transform: 'translateX(-50%)',
    pointerEvents: 'none',
  },
  topRight: {
    position: 'fixed',
    top: 'calc(var(--app-top-inset) + 8px)',
    right: 8,
    pointerEvents: 'none',
  },
  bottomLeft: {
    position: 'fixed',
    bottom: 8,
    left: 8,
    maxWidth: 'min(560px, calc(100vw - 16px))',
    pointerEvents: 'none',
  },
});

/** The target of the link under the pointer, before it is opened (like a browser's status bar). */
export function LinkStatus({url}: {url: string}) {
  const t = useT();
  return (
    <Card padding={2} elevation="med" xstyle={styles.bottomLeft}>
      <VStack gap={1}>
        <Text type="code" maxLines={1} hasTruncateTooltip={false}>
          {url}
        </Text>
        <HStack gap={1} vAlign="center">
          <Text type="supporting">
            {formatParts(t('session.badges.linkOpenHint'), {
              key: <Kbd keys={terminalKeys.openLink} />,
            })}
          </Text>
        </HStack>
      </VStack>
    </Card>
  );
}

export function UnstableNotice() {
  const t = useT();
  return (
    <Card padding={2} elevation="med" xstyle={styles.topCenter}>
      <HStack gap={2} vAlign="center">
        <StatusDot variant="warning" label={t('session.badges.unstableLabel')} isPulsing />
        <Text>{t('session.badges.unstableText')}</Text>
      </HStack>
    </Card>
  );
}

/** The badges in the top right corner, one under the other. */
export function CornerBadges({children}: {children: ReactNode}) {
  return (
    <VStack gap={2} hAlign="end" xstyle={styles.topRight}>
      {children}
    </VStack>
  );
}

/** Others connected to this session: always on screen while an administrator watches. */
export function WatchersNotice({administrators, others}: {administrators: string[]; others: number}) {
  const t = useT();
  const text =
    administrators.length > 0
      ? administrators.length === 1
        ? t('session.badges.adminOneWatching', {names: administrators.join(', ')})
        : t('session.badges.adminManyWatching', {names: administrators.join(', ')})
      : others === 1
        ? t('session.badges.onePersonConnected')
        : t('session.badges.manyPeopleConnected', {count: others});
  return (
    <Card padding={2} elevation="med">
      <HStack gap={2} vAlign="center">
        <Icon icon={EyeIcon} color={administrators.length > 0 ? 'warning' : 'secondary'} size="sm" />
        <Text>{text}</Text>
      </HStack>
    </Card>
  );
}

/** Sound waits for a gesture; the click or key press that dismisses this goes to the session as usual. */
export function AudioHint() {
  const t = useT();
  return (
    <Card padding={2} elevation="med" xstyle={styles.bottomCenter}>
      <HStack gap={2} vAlign="center">
        <Icon icon={SpeakerXMarkIcon} color="secondary" size="sm" />
        <Text>{t('session.badges.audioHint')}</Text>
      </HStack>
    </Card>
  );
}

/** Says that keys, clicks and touches do not reach the remote side. */
export function ReadOnlyBadge() {
  const t = useT();
  return (
    <Card padding={2} elevation="med">
      <HStack gap={2} vAlign="center">
        <StatusDot variant="neutral" label={t('session.badges.readOnly')} />
        <Text>{t('session.badges.readOnly')}</Text>
      </HStack>
    </Card>
  );
}

/** Says that the session is being recorded, for as long as it is. */
export function RecordingBadge() {
  const t = useT();
  return (
    <Card padding={2} elevation="med">
      <HStack gap={2} vAlign="center">
        <StatusDot variant="error" label={t('session.badges.recording')} isPulsing />
        <Text>{t('session.badges.recording')}</Text>
      </HStack>
    </Card>
  );
}

/** Says that the local microphone is enabled for the remote session. */
export function MicrophoneBadge({isActive}: {isActive: boolean}) {
  const t = useT();
  return (
    <Card padding={2} elevation="med">
      <HStack gap={2} vAlign="center">
        <StatusDot
          variant={isActive ? 'success' : 'accent'}
          label={t('session.badges.microphone')}
          isPulsing={isActive}
        />
        <Icon icon={MicrophoneIcon} color="secondary" size="sm" />
        <Text>{t('session.badges.microphone')}</Text>
      </HStack>
    </Card>
  );
}

/** Says that the local camera is enabled for the remote session. */
export function CameraBadge({isActive}: {isActive: boolean}) {
  const t = useT();
  return (
    <Card padding={2} elevation="med">
      <HStack gap={2} vAlign="center">
        <StatusDot
          variant={isActive ? 'success' : 'accent'}
          label={t('session.badges.camera')}
          isPulsing={isActive}
        />
        <Icon icon={VideoCameraIcon} color="secondary" size="sm" />
        <Text>{t('session.badges.camera')}</Text>
      </HStack>
    </Card>
  );
}

export function StatsPanel({stats, mode}: {stats: SessionStats; mode: string}) {
  return (
    <Card padding={2} elevation="med" xstyle={styles.topLeft}>
      <Text type="code">{formatStats(stats, mode)}</Text>
    </Card>
  );
}
