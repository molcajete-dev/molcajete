import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {
  KeyboardCaptureController,
  browserKeyboardCaptureEnv,
  installBeforeUnloadGuard,
  supportsKeyboardCapture,
} from './keyboardCapture';

/**
 * Manages keyboard-capture full screen for an active session, releasing the
 * keyboard lock automatically when full screen exits or the session disconnects.
 */
export function useKeyboardCapture(isConnected: boolean) {
  const isSupported = useMemo(() => supportsKeyboardCapture(), []);
  const [isActive, setIsActive] = useState(false);
  const controllerRef = useRef<KeyboardCaptureController | null>(null);

  useEffect(() => {
    if (!isSupported) return;
    const controller = new KeyboardCaptureController(browserKeyboardCaptureEnv(), setIsActive);
    controllerRef.current = controller;
    return () => {
      controller.dispose();
      controllerRef.current = null;
      setIsActive(false);
    };
  }, [isSupported]);

  useEffect(() => {
    if (!isConnected) {
      controllerRef.current?.release();
    }
  }, [isConnected]);

  const enter = useCallback(async () => {
    const controller = controllerRef.current;
    if (!controller) return false;
    return controller.enter();
  }, []);

  const exit = useCallback(async () => {
    const controller = controllerRef.current;
    if (!controller) return;
    await controller.exit();
  }, []);

  return {isSupported, isActive, enter, exit};
}

/** Toggles keyboard-capture full screen, closing the menu on success or reporting failure. */
export function toggleKeyboardCapture(
  capture: boolean,
  keyboardCapture: Pick<ReturnType<typeof useKeyboardCapture>, 'enter' | 'exit'>,
  onEntered: () => void,
  onFailed: () => void,
) {
  if (capture) {
    void keyboardCapture.enter().then(ok => {
      if (ok) onEntered();
      else onFailed();
    });
  } else {
    void keyboardCapture.exit();
  }
}

/** Asks for confirmation before closing or reloading the tab while `isEnabled` is true. */
export function useBeforeUnload(isEnabled: boolean) {
  useEffect(() => {
    if (!isEnabled) return;
    return installBeforeUnloadGuard(window);
  }, [isEnabled]);
}
