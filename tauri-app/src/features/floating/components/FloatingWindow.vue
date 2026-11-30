<template>
  <div
    class="floating-container"
    @pointerdown="handlePointerDown"
    @pointermove="handlePointerMove"
    @pointerup="handlePointerUp"
    @pointercancel="handlePointerCancel"
    @lostpointercapture="handleLostCapture"
    @pointerenter="handlePointerEnter"
    @pointerleave="handlePointerLeave"
    @dblclick="handleDoubleClick"
    @contextmenu.prevent="handleContextMenu"
  >
    <svg
      viewBox="0 0 40 40"
      class="floating-svg"
      xmlns="http://www.w3.org/2000/svg"
      :style="{ opacity: iconOpacity }"
    >
      <!-- Static square blue background -->
      <rect x="1" y="1" width="38" height="38" rx="10" fill="#2563eb" fill-opacity="0.92" />
      <!-- Thin white frame, brighter while streaming (static, no animation) -->
      <rect
        x="4.5"
        y="4.5"
        width="31"
        height="31"
        rx="7"
        fill="none"
        stroke="#ffffff"
        :stroke-opacity="isStreaming ? 0.9 : 0.35"
        stroke-width="1.6"
      />
      <!-- Minimalist white microphone -->
      <rect x="17" y="8" width="6" height="12" rx="3" fill="#ffffff" />
      <path
        d="M12.5 18.5 a7.5 7.5 0 0 0 15 0"
        fill="none"
        stroke="#ffffff"
        stroke-width="2.4"
        stroke-linecap="round"
      />
      <line x1="20" y1="26" x2="20" y2="30.5" stroke="#ffffff" stroke-width="2.4" stroke-linecap="round" />
      <line x1="16" y1="30.5" x2="24" y2="30.5" stroke="#ffffff" stroke-width="2.4" stroke-linecap="round" />
    </svg>
    <!-- Right-click menu (same items as tray) -->
    <div v-if="menuOpen" class="floating-menu" :style="{ left: menuX + 'px', top: menuY + 'px' }">
      <button @click="menuShow">{{ t('tray.show') }}</button>
      <button @click="menuToggleStream">{{ isStreaming ? t('tray.stop') : t('tray.start') }}</button>
      <button @click="menuSwitchCli">{{ t('tray.switchCli') }}</button>
      <button @click="menuSwitchTui">{{ t('tray.switchTui') }}</button>
      <button @click="menuExit">{{ t('tray.exit') }}</button>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { appWindow, command, emitToWindow, onEvent } from '@/platform';
import { useTheme } from '@/features/theme/composables/useTheme';
import { useWindowPos } from '@/features/tray/useWindowPos';
import { useListeners } from '@/shared/lib/listeners';

// 主题同步 + 位置记忆（localStorage + 显示器钳制）
useTheme();
useWindowPos('micyou_floating_pos');

const { t } = useI18n();
const track = useListeners();

// 取证日志：写后端日志（设置页可导出），方便定位浮窗交互问题。
function ftrace(msg: string) {
  void command('log_floating', { msg }).catch(() => {});
  console.log('[floating]', msg);
}

const isMuted = ref(false);
const isStreaming = ref(false);

// 动作配置（设置页下发，默认单击发送、双击启停；单击/双击发送键可配不同按键）。
const clickAction = ref('send');
const dblclickAction = ref('toggle');
const sendClickKey = ref('165,32');
const sendDblclickKey = ref('165,32');

function applyPrefs(p: {
  floatingClick?: string;
  floatingDblclick?: string;
  floatingSend?: string;
  floatingSendClick?: string;
  floatingSendDblclick?: string;
  floatingIdleOpacity?: number;
}) {
  clickAction.value = p.floatingClick || 'send';
  dblclickAction.value = p.floatingDblclick || 'toggle';
  const legacy = p.floatingSend || '165,32';
  sendClickKey.value = p.floatingSendClick || legacy;
  sendDblclickKey.value = p.floatingSendDblclick || legacy;
  const opacity = Number(p.floatingIdleOpacity);
  if (Number.isFinite(opacity)) {
    idleOpacity.value = Math.min(1, Math.max(0.1, opacity));
  }
}

async function loadFloatingPrefs() {
  try {
    applyPrefs(await command('get_floating_prefs'));
    ftrace(
      `floating prefs: click=${clickAction.value} dbl=${dblclickAction.value} clickKey=${sendClickKey.value} dblclickKey=${sendDblclickKey.value}`,
    );
  } catch (e) {
    console.error('get_floating_prefs failed:', e);
  }
}

// 右键菜单状态
const menuOpen = ref(false);
const menuX = ref(0);
const menuY = ref(0);

// 单击/双击消歧（250ms）
let clickTimer: ReturnType<typeof setTimeout> | null = null;

// 指针拖拽与点击处理
const isPointerDown = ref(false);
let hasDragged = false;
/** 拖动采样序号（取证用）。 */
let dragSamples = 0;
/** 触摸拖拽由后端按 Raw Input 的触点驱动，DOM 不再自己算位置。 */
let touchDragging = false;
let startScreenX = 0;
let startScreenY = 0;
let initialWinX = 0;
let initialWinY = 0;
/** 指针按下时异步取窗口原点的 Promise；触摸手动拖拽前必须等它完成。 */
let initialPosReady: Promise<void> | null = null;

// 非活跃半透明：鼠标不在悬浮窗上时变淡；拖拽/菜单打开时保持不透明。
// 悬浮窗是 WS_EX_NOACTIVATE，isFocused() 恒为 false，所以只能用悬停判断活跃。
const DEFAULT_IDLE_OPACITY = 0.55;
const idleOpacity = ref(DEFAULT_IDLE_OPACITY);
const isHovered = ref(false);
const iconOpacity = computed(() =>
  isHovered.value || isPointerDown.value || menuOpen.value ? 1 : idleOpacity.value,
);

function handlePointerEnter() {
  isHovered.value = true;
}

function handlePointerLeave() {
  isHovered.value = false;
}

async function handlePointerDown(e: PointerEvent) {
  if (e.button !== 0) return;
  // 菜单开着时：菜单内走按钮自身 click，菜单外只关菜单，都不计入单击。
  if (menuOpen.value) {
    if (!(e.target as HTMLElement).closest?.('.floating-menu')) {
      void closeMenu();
    }
    return;
  }
  if (e.pointerType === 'touch') {
    // 触摸落在窗口内时先认领，避免后端把这次接触当成“点在外面”而在 click 之前收起菜单。
    void command('hold_floating_menu').catch(() => {});
  }
  ftrace(
    `pointerdown type=${e.pointerType} btn=${e.button} ` +
      `screen=${e.screenX.toFixed(1)},${e.screenY.toFixed(1)} ` +
      `client=${e.clientX.toFixed(1)},${e.clientY.toFixed(1)}`,
  );
  dragSamples = 0;
  isPointerDown.value = true;
  hasDragged = false;
  startScreenX = e.screenX;
  startScreenY = e.screenY;

  initialPosReady = appWindow
    .outerPosition()
    .then((pos) => {
      initialWinX = pos.x;
      initialWinY = pos.y;
    })
    .catch((err) => {
      console.error('get outerPosition failed:', err);
    });

  const el = e.currentTarget as HTMLElement;
  try {
    el.setPointerCapture(e.pointerId);
  } catch {
    /* 捕获失败不阻断交互 */
  }
}

async function handlePointerMove(e: PointerEvent) {
  if (!isPointerDown.value) return;
  if (touchDragging) return;
  // 触摸没有 hover，手指抖动也比鼠标大；阈值放宽一点，避免轻点被当成拖拽。
  const isTouch = e.pointerType === 'touch';
  const threshold = isTouch ? 8 : 4;
  const dx = e.screenX - startScreenX;
  const dy = e.screenY - startScreenY;

  if (!hasDragged && (Math.abs(dx) > threshold || Math.abs(dy) > threshold)) {
    hasDragged = true;
    ftrace(`drag start (${e.pointerType})`);
    if (!isTouch) {
      // 鼠标/笔走 OS 拖拽：更跟手。
      // 先放掉指针捕获再交 OS 拖拽，否则 mouse-up 被吞，下一次点击被当成拖拽收尾。
      try {
        (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
      } catch {
        /* 未捕获时忽略 */
      }
      try {
        await appWindow.startDragging();
        ftrace('drag startDragging ok');
        return;
      } catch (err) {
        ftrace(`drag startDragging failed: ${String(err)}`);
        // 兜底：改用 setPosition 手动跟随
      }
    }
    // 触摸：DOM 的 screenX 等于 clientX（窗口内坐标），窗口一移动就振荡，
    // 无法用来跟随。交给后端用 Raw Input 的 HID 触点驱动窗口移动。
    touchDragging = true;
    const dpr = window.devicePixelRatio || 1;
    void command('start_floating_drag', {
      anchorX: initialWinX + e.clientX * dpr,
      anchorY: initialWinY + e.clientY * dpr,
    }).catch((err) => ftrace(`start_floating_drag failed: ${String(err)}`));
    return;
  }

  // 兜底：若 OS 拖拽吞掉了 mouse-up，此后无按键的移动直接收尾，避免窗跟光标跑。
  if (hasDragged) {
    if (e.buttons === 0) {
      isPointerDown.value = false;
      hasDragged = false;
      ftrace('drag auto-release (no buttons)');
      return;
    }
    // 第一次真正移动前先拿到窗口原点，否则会从 (0,0) 开始跳。
    if (initialPosReady) {
      await initialPosReady;
      initialPosReady = null;
    }
    const scale = window.devicePixelRatio || 1;
    const targetX = initialWinX + dx * scale;
    const targetY = initialWinY + dy * scale;
    // 取证：每 5 个事件记一次指针坐标与目标位置，并回读实际窗口位置。
    if (isTouch && dragSamples++ % 5 === 0) {
      const n = dragSamples;
      ftrace(
        `drag#${n} screen=${e.screenX.toFixed(1)},${e.screenY.toFixed(1)} ` +
          `client=${e.clientX.toFixed(1)},${e.clientY.toFixed(1)} ` +
          `d=${dx.toFixed(1)},${dy.toFixed(1)} start=${initialWinX},${initialWinY} ` +
          `target=${Math.round(targetX)},${Math.round(targetY)}`,
      );
      void appWindow
        .outerPosition()
        .then((p) => ftrace(`drag#${n} actual=${p.x},${p.y}`))
        .catch(() => {});
    }
    try {
      await appWindow.setPosition(targetX, targetY);
    } catch {
      /* 位置设置失败忽略 */
    }
  }
}

function handlePointerCancel(e: PointerEvent) {
  ftrace(
    `pointercancel drag=${hasDragged} samples=${dragSamples} ` +
      `screen=${e.screenX.toFixed(1)},${e.screenY.toFixed(1)}`,
  );
  if (touchDragging) {
    touchDragging = false;
    void command('stop_floating_drag').catch(() => {});
  }
  handlePointerUp(e);
}

function handleLostCapture() {
  ftrace(`lostpointercapture drag=${hasDragged} samples=${dragSamples}`);
}

function handlePointerUp(e: PointerEvent) {
  if (touchDragging) {
    touchDragging = false;
    void command('stop_floating_drag').catch(() => {});
  }
  if (!isPointerDown.value) return;
  isPointerDown.value = false;

  const el = e.currentTarget as HTMLElement;
  try {
    el.releasePointerCapture(e.pointerId);
  } catch {
    /* 未捕获时忽略 */
  }

  if (!hasDragged) {
    // 延迟单击以区分双击。
    if (clickTimer) clearTimeout(clickTimer);
    clickTimer = setTimeout(() => {
      clickTimer = null;
      ftrace('single-click fire');
      void doClickAction();
    }, 250);
  } else {
    ftrace('drag end');
  }
  hasDragged = false;
}

async function doClickAction() {
  if (clickAction.value === 'show') {
    command('show_main_window').catch((err) =>
      console.error('show_main_window failed:', err),
    );
  } else if (clickAction.value === 'toggle') {
    doToggleStream();
  } else if (clickAction.value === 'nothing') {
    ftrace('click action: nothing');
  } else {
    await sendKeyOnce(sendClickKey.value);
  }
}

function doToggleStream() {
  command('toggle_streaming')
    .then((r) => {
      ftrace(`toggle_streaming ok: ${r}`);
      void emitToWindow('main', 'floating-toggled', null);
    })
    .catch((err) => {
      console.error('toggle_streaming failed:', err);
      ftrace(`toggle_streaming failed: ${String(err)}`);
    });
}

function handleDoubleClick() {
  ftrace('double-click fire');
  if (clickTimer) {
    clearTimeout(clickTimer);
    clickTimer = null;
  }
  void closeMenu();
  if (dblclickAction.value === 'show') {
    command('show_main_window').catch((err) =>
      console.error('show_main_window failed:', err),
    );
  } else if (dblclickAction.value === 'send') {
    void sendKeyOnce(sendDblclickKey.value);
  } else if (dblclickAction.value === 'nothing') {
    ftrace('dblclick action: nothing');
  } else {
    doToggleStream();
  }
}

/** 单击/双击的「发送按键」：点一次配置好的和弦。 */
async function sendKeyOnce(key: string) {
  try {
    await command('send_remote_key_once', { key });
    ftrace(`send key ok: ${key}`);
  } catch (e) {
    console.error('send_remote_key_once failed:', e);
    // 让主窗弹出驱动缺失引导。
    void emitToWindow('main', 'remote-key-driver-missing', null);
  }
}

async function handleContextMenu(e: MouseEvent) {
  // 双保险：修饰符 + 显式调用，确保原生窗口菜单被压住。
  e.preventDefault();
  e.stopPropagation();
  ftrace('contextmenu fire');
  // currentTarget 在 await 后会变 null，先同步取好矩形。
  const rect = (e.currentTarget as HTMLElement | null)?.getBoundingClientRect();
  const baseX = rect ? e.clientX - rect.left : e.clientX;
  const baseY = rect ? e.clientY - rect.top : e.clientY;
  if (clickTimer) {
    clearTimeout(clickTimer);
    clickTimer = null;
  }
  // 刷新串流标志，决定菜单里显示「开始」还是「停止」。
  try {
    const status = await command('get_streaming_status');
    isStreaming.value = status.isConnected || status.isServerRunning;
  } catch {
    /* 状态刷新失败沿用旧值 */
  }
  // 放大窗口容纳菜单，关闭时恢复 56x56。
  try {
    await appWindow.setLogicalSize(220, 300);
    const outer = await appWindow.outerSize();
    const inner = await appWindow.innerSize();
    ftrace(
      `menu resize ok outer=${outer.width}x${outer.height} inner=${inner.width}x${inner.height}`,
    );
  } catch (e) {
    ftrace(`menu resize failed: ${String(e)}`);
  }
  menuX.value = Math.min(Math.max(0, baseX), 220 - 180);
  menuY.value = Math.min(Math.max(0, baseY), 300 - 220);
  menuOpen.value = true;
  ftrace(`menu open at ${menuX.value},${menuY.value}`);
  // 窗口无焦点（NOACTIVATE），点外面收不到 blur，改由后端轮询鼠标按键。
  try {
    await command('start_floating_menu_watch');
    ftrace('menu watch started');
  } catch (e) {
    ftrace(`menu watch start failed: ${String(e)}`);
  }
  // DOM 自检：菜单是否真的渲染出来了。
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      const el = document.querySelector('.floating-menu') as HTMLElement | null;
      if (!el) {
        ftrace('menu el: null (not rendered)');
        return;
      }
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      ftrace(
        `menu el: ${r.width}x${r.height} at ${r.left},${r.top} display=${cs.display} visibility=${cs.visibility} opacity=${cs.opacity}`,
      );
    });
  });
}

async function closeMenu() {
  if (!menuOpen.value) return;
  menuOpen.value = false;
  // 先停监视线程再缩窗，避免轮询拿到放大后的旧矩形。
  try {
    await command('stop_floating_menu_watch');
  } catch (e) {
    ftrace(`menu watch stop failed: ${String(e)}`);
  }
  try {
    await appWindow.setLogicalSize(56, 56);
    ftrace('menu restore ok');
  } catch (e) {
    ftrace(`menu restore failed: ${String(e)}`);
  }
}

async function menuShow() {
  await closeMenu();
  command('show_main_window').catch((err) =>
    console.error('show_main_window failed:', err),
  );
}

async function menuToggleStream() {
  await closeMenu();
  command('toggle_streaming')
    .then((r) => {
      ftrace(`menu toggle_streaming ok: ${r}`);
      void emitToWindow('main', 'floating-toggled', null);
    })
    .catch((err) => {
      console.error('toggle_streaming failed:', err);
      ftrace(`menu toggle_streaming failed: ${String(err)}`);
    });
}

async function menuSwitchCli() {
  await closeMenu();
  emitToWindow('main', 'tray-action', 'switch_cli').catch((err) =>
    console.error('switch_cli failed:', err),
  );
}

async function menuSwitchTui() {
  await closeMenu();
  emitToWindow('main', 'tray-action', 'switch_tui').catch((err) =>
    console.error('switch_tui failed:', err),
  );
}

async function menuExit() {
  await closeMenu();
  command('exit_app').catch((err) => console.error('exit_app failed:', err));
}

function handleKeyDown(e: KeyboardEvent) {
  if (e.key === 'Escape') void closeMenu();
}

onMounted(async () => {
  await track(
    onEvent('mute-state-changed', (muted) => {
      isMuted.value = muted;
    }),
  );
  await track(
    onEvent('floating-prefs-changed', (prefs) => {
      applyPrefs(prefs);
      ftrace(
        `floating prefs live: click=${clickAction.value} dbl=${dblclickAction.value} clickKey=${sendClickKey.value} dblclickKey=${sendDblclickKey.value} opacity=${idleOpacity.value}`,
      );
    }),
  );
  // 后端监听到“点窗口外”，收起菜单并恢复窗口尺寸。
  await track(
    onEvent('floating-menu-dismiss', () => {
      ftrace('menu dismiss event');
      void closeMenu();
    }),
  );
  await loadFloatingPrefs();
  // 兜底：tao 建窗时 WS_CAPTION 会让 Windows 把宽度撑到 SM_CXMINTRACK
  // （见 src-tauri/src/commands/floating.rs），这里在窗口就绪后再断言一次。
  try {
    await appWindow.setLogicalSize(56, 56);
    const inner = await appWindow.innerSize();
    ftrace(`initial size enforced: ${inner.width}x${inner.height}`);
  } catch (e) {
    ftrace(`initial size enforce failed: ${String(e)}`);
  }
  await track(
    onEvent('device-connected', () => {
      isStreaming.value = true;
    }),
  );
  await track(
    onEvent('device-disconnected', () => {
      isStreaming.value = false;
    }),
  );
  await track(
    onEvent('server-stopped', () => {
      isStreaming.value = false;
    }),
  );
  try {
    const status = await command('get_streaming_status');
    isMuted.value = status.isMuted;
    isStreaming.value = status.isConnected || status.isServerRunning;
  } catch (e) {
    console.error('get_streaming_status failed:', e);
  }
  window.addEventListener('keydown', handleKeyDown);
  window.onerror = (message) => {
    ftrace(`window.onerror: ${String(message)}`);
  };
  window.onunhandledrejection = (event) => {
    ftrace(`unhandledrejection: ${String(event.reason)}`);
  };
  ftrace('floating mounted');
});

onUnmounted(() => {
  if (clickTimer) clearTimeout(clickTimer);
  window.removeEventListener('keydown', handleKeyDown);
  void command('stop_floating_menu_watch').catch(() => {});
  void command('stop_floating_drag').catch(() => {});
});
</script>

<style>
/* Global resets for transparent floating window */
html, body, #app {
  background: transparent !important;
  background-color: transparent !important;
  margin: 0 !important;
  padding: 0 !important;
  width: 100% !important;
  height: 100% !important;
  overflow: hidden !important;
  user-select: none !important;
  touch-action: none !important;
}

.floating-container {
  width: 100vw;
  height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: grab;
  background: transparent;
  overflow: hidden;
  user-select: none;
  touch-action: none;
}

.floating-container:active {
  cursor: grabbing;
}

.floating-svg {
  width: 52px;
  height: 52px;
  display: block;
  user-select: none;
  pointer-events: none;
  /* 非活跃半透明（鼠标移出变淡）的过渡 */
  transition: opacity 160ms ease;
}

.floating-menu {
  position: absolute;
  z-index: 10;
  min-width: 170px;
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 6px;
  border-radius: 12px;
  background: rgba(15, 23, 42, 0.96);
  border: 1px solid rgba(255, 255, 255, 0.12);
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5);
}

.floating-menu button {
  text-align: left;
  padding: 7px 10px;
  border-radius: 8px;
  font-size: 12px;
  color: #e2e8f0;
  background: transparent;
  border: none;
  cursor: pointer;
  white-space: nowrap;
}

.floating-menu button:hover {
  background: rgba(255, 255, 255, 0.12);
}
</style>
