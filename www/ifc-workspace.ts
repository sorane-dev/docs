// SPDX-License-Identifier: AGPL-3.0-only

const MAX_BYTES = 64 * 1024 * 1024;

interface IfcTab {
  frame: HTMLIFrameElement;
  closed: boolean;
}

declare global {
  interface Window {
    soraneOpenIfcTab: (name: string, bytes: Uint8Array) => IfcTab | null;
    soranePlaceIfcTab: (tab: IfcTab, x: number, y: number, width: number, height: number) => void;
    soraneHideIfcTab: (tab: IfcTab) => void;
    soraneCloseIfcTab: (tab: IfcTab) => void;
  }
}

export function installIfcWorkspace(): void {
  window.soraneOpenIfcTab = (name, bytes) => {
    if (bytes.byteLength > MAX_BYTES) return null;
    const input = bytes.slice().buffer;
    const frame = document.createElement('iframe');
    frame.className = 'ifc-workspace-frame';
    frame.setAttribute('sandbox', 'allow-scripts allow-same-origin');
    frame.referrerPolicy = 'no-referrer';
    frame.title = name;
    frame.hidden = true;
    frame.src = new URL('./mesh-preview/ifc-tab.html', import.meta.url).href;
    frame.addEventListener('load', () => {
      frame.contentWindow?.postMessage({ type: 'sorane-open-ifc', name, input }, location.origin, [input]);
    }, { once: true });
    return { frame, closed: false };
  };
  window.soranePlaceIfcTab = ({ frame, closed }, x, y, width, height) => {
    if (closed) return;
    const viewport = document.querySelector('body > canvas')?.getBoundingClientRect();
    if (!viewport || width <= 0 || height <= 0) {
      frame.hidden = true;
      return;
    }
    frame.style.left = `${viewport.left + x * viewport.width}px`;
    frame.style.top = `${viewport.top + y * viewport.height}px`;
    frame.style.width = `${width * viewport.width}px`;
    frame.style.height = `${height * viewport.height}px`;
    if (!frame.isConnected) document.body.append(frame);
    frame.hidden = false;
  };
  window.soraneHideIfcTab = ({ frame }) => { frame.hidden = true; };
  window.soraneCloseIfcTab = (tab) => {
    tab.closed = true;
    tab.frame.remove();
  };
}
