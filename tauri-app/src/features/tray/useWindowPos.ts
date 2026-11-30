/*
 * MicYou — Turns your Android device into a high-quality PC microphone.
 * Copyright (C) 2026 LanRhyme <https://github.com/MicYou-Dev/MicYou>
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version, with the MicYou Plugin Exception.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 */

import { onMounted, onUnmounted } from 'vue';
import { appWindow, type MonitorInfo, type UnlistenFn } from '@/platform';

/**
 * 窗口位置记忆：存「相对显示器工作区的百分比」而不是绝对像素。
 *
 * 百分比 = (窗口左上角 - 工作区左上角) / (工作区尺寸 - 窗口尺寸)，
 * 0 = 贴左/上，1 = 贴右/下。换分辨率、改缩放、任务栏高度变化后，
 * 窗口仍会回到相近的相对位置。
 *
 * 同时记录显示器名和工作区原点：重开时优先回到同一块屏；显示器没了就退回
 * 主屏，而不是像旧实现那样用「当前显示器」去钳制保存的坐标（窗口刚创建时
 * 总在主屏，副屏上的位置会被钳到 x=0）。
 */

interface PlacementV2 {
  /** 水平方向占比 0..1。 */
  xr: number;
  /** 垂直方向占比 0..1。 */
  yr: number;
  /** 保存时所在显示器名（可能为空）。 */
  monitor: string | null;
  /** 保存时显示器工作区原点，用于显示器名不可用时兜底匹配。 */
  mx: number;
  my: number;
}

/** 旧格式：绝对物理坐标。 */
interface PlacementV1 {
  x: number;
  y: number;
}

type MonitorArea = { position: { x: number; y: number }; size: { width: number; height: number } };

/** 写盘节流：拖动窗口时 onMoved 很密集，攒一下再存。 */
const SAVE_DELAY = 250;

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function round4(value: number): number {
  return Math.round(value * 10000) / 10000;
}

/** 工作区（不含任务栏）；个别平台没有 workArea 时退回整块屏。 */
function workAreaOf(mon: MonitorInfo): MonitorArea {
  const wa = mon.workArea;
  return wa && wa.size ? wa : { position: mon.position, size: mon.size };
}

function readPlacement(key: string): PlacementV2 | PlacementV1 | null {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PlacementV2> & Partial<PlacementV1>;
    if (Number.isFinite(parsed.xr) && Number.isFinite(parsed.yr)) {
      return {
        xr: clamp01(parsed.xr as number),
        yr: clamp01(parsed.yr as number),
        monitor: typeof parsed.monitor === 'string' ? parsed.monitor : null,
        mx: Number.isFinite(parsed.mx) ? (parsed.mx as number) : 0,
        my: Number.isFinite(parsed.my) ? (parsed.my as number) : 0,
      };
    }
    if (Number.isFinite(parsed.x) && Number.isFinite(parsed.y)) {
      return { x: parsed.x as number, y: parsed.y as number };
    }
    return null;
  } catch {
    return null;
  }
}

/** 先按名字找显示器，再按工作区原点，最后按旧坐标落点。 */
function pickMonitor(
  stored: PlacementV2 | PlacementV1,
  monitors: MonitorInfo[],
): MonitorInfo | null {
  if ('xr' in stored) {
    if (stored.monitor) {
      const byName = monitors.find((m) => m.name === stored.monitor);
      if (byName) return byName;
    }
    return (
      monitors.find((m) => {
        const wa = workAreaOf(m);
        return Math.abs(wa.position.x - stored.mx) <= 1 && Math.abs(wa.position.y - stored.my) <= 1;
      }) ?? null
    );
  }
  return (
    monitors.find((m) => {
      const wa = workAreaOf(m);
      return (
        stored.x >= wa.position.x &&
        stored.x < wa.position.x + wa.size.width &&
        stored.y >= wa.position.y &&
        stored.y < wa.position.y + wa.size.height
      );
    }) ?? null
  );
}

export function useWindowPos(storageKey: string) {
  let unlistenMove: UnlistenFn | null = null;
  let saveTimer: ReturnType<typeof setTimeout> | null = null;
  /** 恢复位置期间 onMoved 会跟着触发，别把中间值写回存储。 */
  let restoring = false;
  /** 最近一次 move 事件的位置，页面关闭时可同步落盘。 */
  let lastPos: { x: number; y: number } | null = null;
  /** 最近一次保存时的窗口尺寸与显示器，供关闭时同步计算百分比。 */
  let cache: { width: number; height: number; mon: MonitorInfo } | null = null;

  async function restore(): Promise<void> {
    const stored = readPlacement(storageKey);
    if (!stored) return;
    const [size, monitors] = await Promise.all([
      appWindow.outerSize().catch(() => null),
      appWindow.availableMonitors().catch(() => [] as MonitorInfo[]),
    ]);
    if (!size) return;

    const mon =
      pickMonitor(stored, monitors) ??
      (await appWindow.primaryMonitor().catch(() => null)) ??
      (await appWindow.currentMonitor().catch(() => null));
    if (!mon) return;

    const wa = workAreaOf(mon);
    const freeW = Math.max(0, wa.size.width - size.width);
    const freeH = Math.max(0, wa.size.height - size.height);

    let x: number;
    let y: number;
    if ('xr' in stored) {
      x = wa.position.x + Math.round(stored.xr * freeW);
      y = wa.position.y + Math.round(stored.yr * freeH);
    } else {
      // 旧格式迁移：绝对坐标钳进目标显示器，首次移动后会改写成百分比。
      x = Math.min(Math.max(Math.round(stored.x), wa.position.x), wa.position.x + freeW);
      y = Math.min(Math.max(Math.round(stored.y), wa.position.y), wa.position.y + freeH);
    }

    restoring = true;
    cache = { width: size.width, height: size.height, mon };
    lastPos = { x, y };
    try {
      await appWindow.setPosition(x, y);
      // 等这一轮 move 事件走完再解锁，避免写回被钳制后的中间值。
      await new Promise((resolve) => setTimeout(resolve, 120));
    } catch {
      /* 位置恢复失败时保持系统给的默认位置 */
    } finally {
      restoring = false;
    }
  }

  async function save(): Promise<void> {
    if (restoring) return;
    try {
      const [pos, size, mon] = await Promise.all([
        appWindow.outerPosition(),
        appWindow.outerSize(),
        appWindow.currentMonitor().catch(() => null),
      ]);
      if (!mon) return;
      const wa = workAreaOf(mon);
      const freeW = Math.max(1, wa.size.width - size.width);
      const freeH = Math.max(1, wa.size.height - size.height);
      const placement: PlacementV2 = {
        xr: round4(clamp01((pos.x - wa.position.x) / freeW)),
        yr: round4(clamp01((pos.y - wa.position.y) / freeH)),
        monitor: mon.name ?? null,
        mx: wa.position.x,
        my: wa.position.y,
      };
      cache = { width: size.width, height: size.height, mon };
      localStorage.setItem(storageKey, JSON.stringify(placement));
    } catch {
      /* 位置存储失败不影响主流程 */
    }
  }

  function scheduleSave(): void {
    if (restoring) return;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      saveTimer = null;
      void save();
    }, SAVE_DELAY);
  }

  /**
   * 页面被关闭时把挂起的保存同步写完（异步 IPC 可能来不及）。
   * 只用缓存的显示器信息；位置若已跑到缓存显示器之外就跳过，避免写错。
   */
  function flushPending(): void {
    if (!saveTimer || !lastPos) return;
    clearTimeout(saveTimer);
    saveTimer = null;
    if (!cache) return;
    const wa = workAreaOf(cache.mon);
    const inside =
      lastPos.x >= wa.position.x &&
      lastPos.x < wa.position.x + wa.size.width &&
      lastPos.y >= wa.position.y &&
      lastPos.y < wa.position.y + wa.size.height;
    if (!inside) return;
    const freeW = Math.max(1, wa.size.width - cache.width);
    const freeH = Math.max(1, wa.size.height - cache.height);
    const placement: PlacementV2 = {
      xr: round4(clamp01((lastPos.x - wa.position.x) / freeW)),
      yr: round4(clamp01((lastPos.y - wa.position.y) / freeH)),
      monitor: cache.mon.name ?? null,
      mx: wa.position.x,
      my: wa.position.y,
    };
    try {
      localStorage.setItem(storageKey, JSON.stringify(placement));
    } catch {
      /* 存储失败忽略 */
    }
  }

  onMounted(async () => {
    await restore();
    try {
      unlistenMove = await appWindow.onMoved((pos) => {
        lastPos = { x: pos.x, y: pos.y };
        scheduleSave();
      });
    } catch {
      /* 监听失败不影响主流程 */
    }
    window.addEventListener('pagehide', flushPending);
  });

  onUnmounted(() => {
    window.removeEventListener('pagehide', flushPending);
    flushPending();
    if (saveTimer) {
      clearTimeout(saveTimer);
      saveTimer = null;
      void save();
    }
    if (unlistenMove) unlistenMove();
  });
}