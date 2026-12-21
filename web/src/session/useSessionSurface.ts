import {useEffect} from 'react';

/**
 * Marks the document as displaying a black full-screen remote session so
 * standalone mode renders an opaque black status-bar backdrop without blurring
 * the remote screen beneath it.
 */
export function useSessionSurface() {
  useEffect(() => {
    document.documentElement.dataset.sessionView = 'true';
    document.documentElement.setAttribute('writingsuggestions', 'false');
    const meta = document.createElement('meta');
    meta.name = 'theme-color';
    meta.content = '#000000';
    document.head.append(meta);
    return () => {
      delete document.documentElement.dataset.sessionView;
      document.documentElement.removeAttribute('writingsuggestions');
      meta.remove();
    };
  }, []);
}
