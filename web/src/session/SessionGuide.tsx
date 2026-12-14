import type {ReactNode} from 'react';
import {Dialog, DialogHeader} from '@astryxdesign/core/Dialog';
import {Layout, LayoutContent, LayoutFooter} from '@astryxdesign/core/Layout';
import {HStack, VStack} from '@astryxdesign/core/Stack';
import {Button} from '@astryxdesign/core/Button';
import {Heading} from '@astryxdesign/core/Heading';
import {Icon} from '@astryxdesign/core/Icon';
import {Kbd} from '@astryxdesign/core/Kbd';
import {Text} from '@astryxdesign/core/Text';
import {
  ArrowsPointingOutIcon,
  ArrowsUpDownIcon,
  Bars3Icon,
  CursorArrowRaysIcon,
  HandRaisedIcon,
  LinkIcon,
} from '@heroicons/react/24/outline';
import {useT} from '../i18n';
import {formatParts} from '../i18n/formatParts';
import {terminalKeys} from './terminal';

const isMacPlatform = typeof navigator !== 'undefined' && /mac/i.test(navigator.platform);

function Way({lead, children}: {lead: ReactNode; children: ReactNode}) {
  return (
    <HStack gap={3} vAlign="center">
      {lead}
      <Text>{children}</Text>
    </HStack>
  );
}

function MenuWays() {
  const t = useT();
  return (
    <VStack gap={4}>
      <Way lead={<Icon icon={Bars3Icon} />}>{t('session.guide.menuButtonWay')}</Way>
      <Way lead={<Kbd keys="ctrl+alt+shift" />}>{t('session.guide.menuShortcutWay')}</Way>
    </VStack>
  );
}

function TerminalWays({hasLinks}: {hasLinks: boolean}) {
  const t = useT();
  return (
    <VStack gap={4}>
      <Way lead={<Kbd keys={terminalKeys.copy} />}>{t('session.guide.copyWay')}</Way>
      <Way lead={<Kbd keys={terminalKeys.paste} />}>{t('session.guide.pasteWay')}</Way>
      {hasLinks && <Way lead={<Kbd keys={terminalKeys.openLink} />}>{t('session.guide.linkWay')}</Way>}
    </VStack>
  );
}

/** A terminal used by finger: the gestures, and the bar that has the keys and the menu. */
function TouchWays({hasLinks}: {hasLinks: boolean}) {
  const t = useT();
  return (
    <VStack gap={4}>
      <Way lead={<Icon icon={CursorArrowRaysIcon} />}>{t('session.guide.touchTapWay')}</Way>
      <Way lead={<Icon icon={ArrowsUpDownIcon} />}>{t('session.guide.touchScrollWay')}</Way>
      <Way lead={<Icon icon={HandRaisedIcon} />}>{t('session.guide.touchSelectWay')}</Way>
      <Way lead={<Icon icon={ArrowsPointingOutIcon} />}>{t('session.guide.touchPinchWay')}</Way>
      {hasLinks && <Way lead={<Icon icon={LinkIcon} />}>{t('session.guide.touchLinkWay')}</Way>}
      <Way lead={<Icon icon={Bars3Icon} />}>{t('session.guide.touchBarWay')}</Way>
    </VStack>
  );
}

/** Touch trackpad gestures for mobile desktop sessions. */
function TrackpadWays() {
  const t = useT();
  return (
    <VStack gap={3}>
      <Heading level={3}>{t('session.guide.trackpadHeading')}</Heading>
      <VStack gap={4}>
        <Way lead={<Icon icon={CursorArrowRaysIcon} />}>{t('session.guide.trackpadMoveWay')}</Way>
        <Way lead={<Icon icon={CursorArrowRaysIcon} />}>{t('session.guide.trackpadClickWay')}</Way>
        <Way lead={<Icon icon={HandRaisedIcon} />}>{t('session.guide.trackpadDragWay')}</Way>
        <Way lead={<Icon icon={ArrowsUpDownIcon} />}>{t('session.guide.trackpadScrollWay')}</Way>
        <Way lead={<Icon icon={Bars3Icon} />}>{t('session.guide.trackpadSwitchWay')}</Way>
      </VStack>
    </VStack>
  );
}

/** Full-screen keyboard capture for browser-reserved shortcuts on desktop Chromium. */
function KeyboardCaptureWays() {
  const t = useT();
  return (
    <VStack gap={3}>
      <Heading level={3}>{t('session.guide.captureKeyboardHeading')}</Heading>
      <VStack gap={4}>
        <Way lead={<Icon icon={ArrowsPointingOutIcon} />}>
          {formatParts(t('session.guide.captureKeyboardWay'), {
            shortcut: <Kbd keys="mod+w" />,
          })}
        </Way>
        <Way lead={<Kbd keys="esc" />}>
          {t(isMacPlatform ? 'session.guide.exitCaptureWayMac' : 'session.guide.exitCaptureWayOther')}
        </Way>
      </VStack>
    </VStack>
  );
}

type Props = {
  /**
   * Copy, paste and links are explained for terminals, or with `isTouch`
   * the gestures and the key bar; `null` for desktops.
   */
  terminal: {hasLinks: boolean; isTouch: boolean} | null;
  isTrackpad?: boolean;
  canCaptureKeyboard?: boolean;
  onDismiss: () => void;
};

/** Shown once in this browser, and once more on the first terminal: the session menu, copy and paste. */
export default function SessionGuide({
  terminal,
  isTrackpad = false,
  canCaptureKeyboard = false,
  onDismiss,
}: Props) {
  const t = useT();
  const isTouch = terminal?.isTouch === true;
  return (
    <Dialog isOpen onOpenChange={isOpen => !isOpen && onDismiss()} width={440}>
      <Layout
        height="auto"
        header={
          isTouch ? (
            <DialogHeader title={t('session.guide.touchTitle')} subtitle={t('session.guide.touchSubtitle')} />
          ) : (
            <DialogHeader title={t('session.guide.menuTitle')} subtitle={t('session.guide.menuSubtitle')} />
          )
        }
        content={
          <LayoutContent>
            {isTouch ? (
              <TouchWays hasLinks={terminal.hasLinks} />
            ) : terminal ? (
              <VStack gap={5}>
                <MenuWays />
                <VStack gap={3}>
                  <Heading level={3}>{t('session.guide.copyPasteHeading')}</Heading>
                  <TerminalWays hasLinks={terminal.hasLinks} />
                </VStack>
                {canCaptureKeyboard && <KeyboardCaptureWays />}
              </VStack>
            ) : isTrackpad || canCaptureKeyboard ? (
              <VStack gap={5}>
                <MenuWays />
                {isTrackpad && <TrackpadWays />}
                {canCaptureKeyboard && <KeyboardCaptureWays />}
              </VStack>
            ) : (
              <MenuWays />
            )}
          </LayoutContent>
        }
        footer={
          <LayoutFooter>
            <HStack hAlign="end">
              <Button label={t('session.guide.gotIt')} variant="primary" onClick={onDismiss} />
            </HStack>
          </LayoutFooter>
        }
      />
    </Dialog>
  );
}
