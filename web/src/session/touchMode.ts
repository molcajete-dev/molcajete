// How a touch screen controls the remote mouse on desktop sessions.
import {useCallback, useState} from 'react';
import {readPreference, writePreference} from './storage';

export type TouchMode = 'trackpad' | 'direct';

export const DEFAULT_TOUCH_MODE: TouchMode = 'trackpad';

const TOUCH_MODE_KEY = 'touchMode';

export function readTouchMode(): TouchMode {
  const value = readPreference<unknown>(TOUCH_MODE_KEY, DEFAULT_TOUCH_MODE);
  return value === 'direct' || value === 'trackpad' ? value : DEFAULT_TOUCH_MODE;
}

export function writeTouchMode(mode: TouchMode): void {
  writePreference(TOUCH_MODE_KEY, mode);
}

export function useTouchMode(): [TouchMode, (mode: TouchMode) => void] {
  const [mode, setModeState] = useState<TouchMode>(readTouchMode);
  const setMode = useCallback((next: TouchMode) => {
    writeTouchMode(next);
    setModeState(next);
  }, []);
  return [mode, setMode];
}
