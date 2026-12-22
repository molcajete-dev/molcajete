import {useCallback, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent} from 'react';
import * as stylex from '@stylexjs/stylex';
import {Section} from '@astryxdesign/core/Section';
import {HStack} from '@astryxdesign/core/Stack';
import {ScrollableArea} from '@astryxdesign/core/ScrollableArea';
import {Button} from '@astryxdesign/core/Button';
import {IconButton} from '@astryxdesign/core/IconButton';
import {ToggleButton} from '@astryxdesign/core/ToggleButton';
import {Icon} from '@astryxdesign/core/Icon';
import {Card} from '@astryxdesign/core/Card';
import {Text} from '@astryxdesign/core/Text';
import {
  ArrowDownIcon,
  ArrowLeftIcon,
  ArrowRightIcon,
  ArrowUpIcon,
  Bars3Icon,
  ClipboardDocumentIcon,
  LockClosedIcon,
} from '@heroicons/react/24/outline';
import {useT} from '../i18n';
import type {HeldModifiers, Hold} from './client';
import {FUNCTION_KEYS, KEYSYM, SYMBOLS, nextHold, showsFunctionKeys} from './keyBar';
import {isOpenableLink} from './terminal';
import KeyboardIcon from './KeyboardIcon';

/** How long an arrow is held before it repeats, and how often it then does. */
const REPEAT_DELAY_MS = 400;
const REPEAT_INTERVAL_MS = 80;

const styles = stylex.create({
  // Panning scrolls the keys, sideways within a row and up or down between
  // the rows; no gesture on the bar zooms the page.
  root: {position: 'relative', flexShrink: 0, touchAction: 'pan-x pan-y'},
  // Over the last rows of the terminal, clear of the keyboard.
  link: {position: 'absolute', insetInline: 8, bottom: '100%', marginBottom: 8},
  linkTarget: {flexGrow: 1, minWidth: 0},
  // One row high, and never at rest between two rows.
  rows: {flexGrow: 1, minWidth: 0, scrollbarWidth: 'none', scrollSnapType: 'y mandatory'},
  // The cut-off key at the edge shows that the strip scrolls.
  keys: {scrollbarWidth: 'none', scrollSnapAlign: 'start', scrollSnapStop: 'always'},
  // Its text would be cut off before the strip gives way.
  functionToggle: {flexShrink: 0},
});

type Props = {
  /** Takes up its place but no input, while the session is not connected. */
  isInert: boolean;
  mode: 'terminal' | 'desktop';
  modifiers: HeldModifiers;
  onHold: (name: keyof HeldModifiers, hold: Hold) => void;
  /** Sends a key, as an X11 keysym. */
  onKey: (keysym: number) => void;
  /** Pastes into the terminal; `null` when not a terminal or when disallowed. */
  onPaste: (() => void) | null;
  onOpenMenu: () => void;
  /** Whether the on-screen keyboard is open. */
  isKeyboardOpen: boolean;
  /** Opens the on-screen keyboard, or closes it while it is open. */
  onToggleKeyboard: () => void;
  /** Target of the link that was tapped in the terminal, or `null`. */
  link: string | null;
};

/** A modifier key: a tap holds it for the next key, a second tap locks it, a third lets go. */
function ModifierKey({
  name,
  label,
  hold,
  onHold,
}: {
  name: keyof HeldModifiers;
  label: string;
  hold: Hold;
  onHold: Props['onHold'];
}) {
  const t = useT();
  return (
    <ToggleButton
      label={hold === 'locked' ? t('session.keyBar.locked', {label}) : label}
      size="lg"
      isPressed={hold !== 'off'}
      onPressedChange={() => onHold(name, nextHold(hold))}
      icon={hold === 'locked' ? <Icon icon={LockClosedIcon} size="sm" /> : undefined}>
      {label}
    </ToggleButton>
  );
}

/** An arrow key: a tap sends it once, holding it repeats it like a key held down. */
function ArrowKey({label, icon, onPress}: {label: string; icon: typeof ArrowLeftIcon; onPress: () => void}) {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const hasRepeated = useRef(false);
  const press = useRef(onPress);
  useEffect(() => {
    press.current = onPress;
  }, [onPress]);

  const stop = useCallback(() => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  }, []);
  useEffect(() => stop, [stop]);

  // Nothing is sent at the press itself: it may be the start of a swipe
  // that scrolls the keys, which the browser then cancels.
  const start = () => {
    stop();
    hasRepeated.current = false;
    const repeat = () => {
      hasRepeated.current = true;
      press.current();
      timer.current = setTimeout(repeat, REPEAT_INTERVAL_MS);
    };
    timer.current = setTimeout(repeat, REPEAT_DELAY_MS);
  };

  const onClick = () => {
    // The click that ends a hold has already sent its keys.
    if (!hasRepeated.current) onPress();
    hasRepeated.current = false;
  };

  return (
    <IconButton
      label={label}
      size="lg"
      variant="ghost"
      icon={<Icon icon={icon} />}
      onPointerDown={start}
      onPointerUp={stop}
      onPointerLeave={stop}
      onPointerCancel={stop}
      onClick={onClick}
    />
  );
}

/**
 * Keys an on-screen keyboard lacks or a browser intercepts, in a bar under
 * the session: above the on-screen keyboard while it is open, at the bottom
 * of the window otherwise. The function keys are a second row, reached by
 * scrolling the bar up or down or with its Fn button.
 */
export default function SessionKeyBar({
  isInert,
  mode,
  modifiers,
  onHold,
  onKey,
  onPaste,
  onOpenMenu,
  isKeyboardOpen,
  onToggleKeyboard,
  link,
}: Props) {
  const t = useT();
  const rows = useRef<HTMLDivElement>(null);
  const [isFunctionRow, setIsFunctionRow] = useState(false);
  // The scroll position decides which row shows; the state only follows it.
  const showFunctionRow = (shows: boolean) => {
    const viewport = rows.current;
    if (!viewport) return;
    const isMotionReduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    viewport.scrollTo({
      top: shows ? viewport.clientHeight : 0,
      behavior: isMotionReduced ? 'auto' : 'smooth',
    });
  };
  const key = (label: string, keysym: number) => (
    <Button key={label} label={label} size="lg" variant="ghost" onClick={() => onKey(keysym)} />
  );
  const arrows = (
    <>
      <ArrowKey label={t('session.keyBar.left')} icon={ArrowLeftIcon} onPress={() => onKey(KEYSYM.left)} />
      <ArrowKey label={t('session.keyBar.down')} icon={ArrowDownIcon} onPress={() => onKey(KEYSYM.down)} />
      <ArrowKey label={t('session.keyBar.up')} icon={ArrowUpIcon} onPress={() => onKey(KEYSYM.up)} />
      <ArrowKey label={t('session.keyBar.right')} icon={ArrowRightIcon} onPress={() => onKey(KEYSYM.right)} />
    </>
  );
  return (
    <div
      {...stylex.props(styles.root)}
      inert={isInert}
      // A key that takes keyboard focus from the remote screen closes the on-screen keyboard.
      onMouseDown={(event: ReactMouseEvent) => event.preventDefault()}>
      {/* A finger cannot hold Ctrl and click: the link it tapped is opened from here. */}
      {mode === 'terminal' && link && isOpenableLink(link) && (
        <Card padding={2} elevation="med" xstyle={styles.link}>
          <HStack gap={2} vAlign="center">
            <Text type="code" maxLines={1} hasTruncateTooltip={false} xstyle={styles.linkTarget}>
              {link}
            </Text>
            <Button
              label={t('session.keyBar.openLink')}
              size="sm"
              href={link}
              target="_blank"
              rel="noopener noreferrer"
            />
          </HStack>
        </Card>
      )}
      <Section variant="section" dividers={['top']} padding={2}>
        <HStack gap={2} vAlign="center">
          <ScrollableArea
            ref={rows}
            axis="block"
            overscroll="contain"
            label={t('session.keyBar.rows')}
            height="var(--size-element-lg)"
            xstyle={styles.rows}
            onScroll={({currentTarget}) =>
              setIsFunctionRow(showsFunctionKeys(currentTarget.scrollTop, currentTarget.clientHeight))
            }>
            <ScrollableArea
              axis="inline"
              overscroll="contain"
              label={mode === 'terminal' ? t('session.keyBar.terminalKeys') : t('session.keyBar.desktopKeys')}
              xstyle={styles.keys}>
              <HStack gap={1} vAlign="center">
                {mode === 'terminal' ? (
                  <>
                    {key('Esc', KEYSYM.escape)}
                    {key('Tab', KEYSYM.tab)}
                    <ModifierKey name="ctrl" label="Ctrl" hold={modifiers.ctrl} onHold={onHold} />
                    {arrows}
                    <ModifierKey name="alt" label="Alt" hold={modifiers.alt} onHold={onHold} />
                    {onPaste && (
                      <IconButton
                        label={t('session.keyBar.paste')}
                        size="lg"
                        variant="ghost"
                        icon={<Icon icon={ClipboardDocumentIcon} />}
                        onClick={onPaste}
                      />
                    )}
                    {SYMBOLS.map(symbol => key(symbol, symbol.codePointAt(0)!))}
                    {key('Home', KEYSYM.home)}
                    {key('End', KEYSYM.end)}
                    {key('PgUp', KEYSYM.pageUp)}
                    {key('PgDn', KEYSYM.pageDown)}
                  </>
                ) : (
                  <>
                    <ModifierKey name="meta" label="Cmd" hold={modifiers.meta} onHold={onHold} />
                    <ModifierKey name="ctrl" label="Ctrl" hold={modifiers.ctrl} onHold={onHold} />
                    <ModifierKey name="alt" label="Alt" hold={modifiers.alt} onHold={onHold} />
                    <ModifierKey name="shift" label="Shift" hold={modifiers.shift} onHold={onHold} />
                    {key('Esc', KEYSYM.escape)}
                    {key('Tab', KEYSYM.tab)}
                    {arrows}
                    {key('Home', KEYSYM.home)}
                    {key('End', KEYSYM.end)}
                    {key('PgUp', KEYSYM.pageUp)}
                    {key('PgDn', KEYSYM.pageDown)}
                    {key('Del', KEYSYM.delete)}
                  </>
                )}
              </HStack>
            </ScrollableArea>
            <ScrollableArea
              axis="inline"
              overscroll="contain"
              label={t('session.keyBar.functionKeys')}
              xstyle={styles.keys}>
              <HStack gap={1} vAlign="center">
                {FUNCTION_KEYS.map(({label, keysym}) => key(label, keysym))}
              </HStack>
            </ScrollableArea>
          </ScrollableArea>
          {/* Out of the strip, so that these never scroll out of view. */}
          <ToggleButton
            label={t('session.keyBar.functionKeys')}
            size="lg"
            isPressed={isFunctionRow}
            onPressedChange={showFunctionRow}
            xstyle={styles.functionToggle}>
            Fn
          </ToggleButton>
          <ToggleButton
            label={isKeyboardOpen ? t('session.keyBar.hideKeyboard') : t('session.keyBar.showKeyboard')}
            size="lg"
            isIconOnly
            isPressed={isKeyboardOpen}
            onPressedChange={onToggleKeyboard}
            icon={<Icon icon={KeyboardIcon} />}
          />
          <IconButton
            label={t('session.menu.label')}
            size="lg"
            variant="ghost"
            icon={<Icon icon={Bars3Icon} />}
            onClick={onOpenMenu}
          />
        </HStack>
      </Section>
    </div>
  );
}
