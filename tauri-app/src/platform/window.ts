import type { UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import {
  currentMonitor as tauriCurrentMonitor,
  availableMonitors as tauriAvailableMonitors,
  getCurrentWindow,
  LogicalSize,
  primaryMonitor as tauriPrimaryMonitor,
} from '@tauri-apps/api/window';
import { PhysicalPosition, PhysicalSize } from '@tauri-apps/api/dpi';

/** Operations on the window this webview lives in. */

export function closeCurrentWindow(): Promise<void> {
  return getCurrentWindow().close();
}

/** Closes without emitting a close request, for windows that intercept it. */
export function destroyCurrentWindow(): Promise<void> {
  return getCurrentWindow().destroy();
}

export function hideCurrentWindow(): Promise<void> {
  return getCurrentWindow().hide();
}

export function showCurrentWindow(): Promise<void> {
  return getCurrentWindow().show();
}

export function startDragging(): Promise<void> {
  return getCurrentWindow().startDragging();
}

export function isMinimized(): Promise<boolean> {
  return getCurrentWindow().isMinimized();
}

export function isFocused(): Promise<boolean> {
  return getCurrentWindow().isFocused();
}

export function isVisible(): Promise<boolean> {
  return getCurrentWindow().isVisible();
}

export function onFocusChanged(handler: (focused: boolean) => void): Promise<UnlistenFn> {
  return getCurrentWindow().onFocusChanged(({ payload }) => handler(payload));
}

/**
 * Intercepts compositor close requests (Alt+F4, taskbar, window menu); the
 * window stays open and the handler decides what to do.
 */
export function onCloseRequested(handler: () => void): Promise<UnlistenFn> {
  return getCurrentWindow().onCloseRequested((event) => {
    event.preventDefault();
    handler();
  });
}

/** Resizes to a fixed logical size; min = max keeps the user from resizing it. */
export async function setFixedSize(width: number, height: number): Promise<void> {
  const win = getCurrentWindow();
  const size = new LogicalSize(width, height);
  await win.setMinSize(null);
  await win.setMaxSize(null);
  await win.setSize(size);
  await win.setMinSize(size);
  await win.setMaxSize(size);
}

export type FileDropEvent =
  | { type: 'enter' }
  | { type: 'over' }
  | { type: 'leave' }
  | { type: 'drop'; paths: string[] };

export function onFileDrop(handler: (event: FileDropEvent) => void): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().onDragDropEvent(({ payload }) => {
    handler(payload.type === 'drop' ? { type: 'drop', paths: payload.paths } : { type: payload.type });
  });
}

// ---------------------------------------------------------------------------
// fork 悬浮窗：位置读写与移动监听（位置记忆、拖拽兜底、显示器钳制）
// ---------------------------------------------------------------------------

export function outerPosition(): Promise<PhysicalPosition> {
  return getCurrentWindow().outerPosition();
}

/** 物理像素坐标设置窗口位置（拖拽兜底与位置恢复）。 */
export function setPosition(x: number, y: number): Promise<void> {
  return getCurrentWindow().setPosition(new PhysicalPosition(Math.round(x), Math.round(y)));
}

export function outerSize(): Promise<PhysicalSize> {
  return getCurrentWindow().outerSize();
}

export function innerSize(): Promise<PhysicalSize> {
  return getCurrentWindow().innerSize();
}

/** 逻辑尺寸设置（浮窗右键菜单展开/收起时改窗大小）。 */
export function setLogicalSize(width: number, height: number): Promise<void> {
  return getCurrentWindow().setSize(new LogicalSize(width, height));
}

export function onMoved(handler: (pos: PhysicalPosition) => void): Promise<UnlistenFn> {
  return getCurrentWindow().onMoved(({ payload }) => handler(payload));
}

/** 当前窗口所在显示器（模块级 API，作用于当前窗口）。 */
export function currentMonitor(): ReturnType<typeof tauriCurrentMonitor> {
  return tauriCurrentMonitor();
}

/** 所有显示器（按名字/工作区恢复窗口位置时用）。 */
export function availableMonitors(): ReturnType<typeof tauriAvailableMonitors> {
  return tauriAvailableMonitors();
}

/** 主显示器（存档的显示器不在了时的兜底）。 */
export function primaryMonitor(): ReturnType<typeof tauriPrimaryMonitor> {
  return tauriPrimaryMonitor();
}

export type MonitorInfo = NonNullable<Awaited<ReturnType<typeof tauriCurrentMonitor>>>;
