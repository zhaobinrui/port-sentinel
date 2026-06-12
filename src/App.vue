<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";

type ServiceCategory = "system_application" | "local_service";
type CategoryFilter = "ALL" | "COMMON" | "LOCAL" | "SYSTEM";
type SortKey = "port" | "pid" | null;
type SortDirection = "asc" | "desc";
type LightThemeName = "forest" | "ocean";
type EffectiveThemeName = LightThemeName | "midnight";
type AppearanceMode = "system" | "light" | "dark";
type RefreshInterval = 3 | 5 | 10 | 30;

interface PortInfo {
  protocol: "TCP" | "UDP";
  localAddress: string;
  localPort: number;
  state: string;
  pid: number;
  processName: string;
  processPath: string;
  serviceCategory: ServiceCategory;
  serviceName?: string;
  isCommonService: boolean;
  canTerminate: boolean;
}

interface DisplayPortInfo extends PortInfo {
  isManuallyPinned: boolean;
}

interface FavoriteService {
  id: string;
  name: string;
  port: number;
}

interface ContextMenuState {
  visible: boolean;
  x: number;
  y: number;
  port: DisplayPortInfo | null;
}

// Keep storage keys stable. Renaming one silently resets that part of the user's
// preferences, so add migrations in loadPreferences before changing a key.
const FAVORITES_STORAGE_KEY = "port-sentinel.favorite-services";
const THEME_STORAGE_KEY = "port-sentinel.theme";
const APPEARANCE_STORAGE_KEY = "port-sentinel.appearance";
const SORT_STORAGE_KEY = "port-sentinel.sort";
const SETTINGS_STORAGE_KEY = "port-sentinel.settings";

const ports = ref<PortInfo[]>([]);
const query = ref("");
const protocol = ref<"ALL" | "TCP" | "UDP">("ALL");
const category = ref<CategoryFilter>("ALL");
const sortKey = ref<SortKey>(null);
const sortDirection = ref<SortDirection>("asc");
const appearanceMode = ref<AppearanceMode>("system");
const lightTheme = ref<LightThemeName>("forest");
const systemPrefersDark = ref(false);
const settingsDialogOpen = ref(false);
const favoriteServices = ref<FavoriteService[]>([]);
const favoriteDialogOpen = ref(false);
const favoriteName = ref("");
const favoritePort = ref<number | null>(null);
const favoriteFormError = ref("");
const loading = ref(false);
const terminating = ref(false);
const error = ref("");
const toast = ref("");
const autoRefresh = ref(true);
const refreshInterval = ref<RefreshInterval>(5);
const compactRows = ref(false);
const showSystemApplications = ref(true);
const lastUpdated = ref<Date | null>(null);
const confirmTarget = ref<PortInfo | null>(null);
const contextMenu = ref<ContextMenuState>({
  visible: false,
  x: 0,
  y: 0,
  port: null,
});
let refreshTimer: number | undefined;
let toastTimer: number | undefined;
let systemThemeQuery: MediaQueryList | undefined;

// Appearance is resolved in one place so system theme changes and manual
// overrides always produce the same data-theme value used by CSS.
const effectiveTheme = computed<EffectiveThemeName>(() => {
  const useDark =
    appearanceMode.value === "dark" ||
    (appearanceMode.value === "system" && systemPrefersDark.value);
  return useDark ? "midnight" : lightTheme.value;
});

// Manual favorites are a presentation-layer override. The backend remains the
// source of truth for process ownership, category, and termination permission.
const displayPorts = computed<DisplayPortInfo[]>(() =>
  ports.value.map((port) => {
    const favorite = favoriteServices.value.find(
      (service) => service.port === port.localPort,
    );

    return {
      ...port,
      serviceName: favorite?.name || port.serviceName,
      isCommonService: Boolean(favorite) || port.isCommonService,
      isManuallyPinned: Boolean(favorite),
    };
  }),
);

// Filtering and sorting are intentionally derived from displayPorts. Manual
// favorites stay pinned even when the user selects an explicit numeric sort.
const filteredPorts = computed(() => {
  const keyword = query.value.trim().toLowerCase();

  return displayPorts.value
    .filter((port) => {
      const matchesProtocol =
        protocol.value === "ALL" || port.protocol === protocol.value;
      const matchesVisibility =
        showSystemApplications.value ||
        port.serviceCategory !== "system_application";
      const matchesCategory =
        category.value === "ALL" ||
        (category.value === "COMMON" && port.isCommonService) ||
        (category.value === "LOCAL" &&
          port.serviceCategory === "local_service") ||
        (category.value === "SYSTEM" &&
          port.serviceCategory === "system_application");
      const matchesKeyword =
        !keyword ||
        port.processName.toLowerCase().includes(keyword) ||
        port.processPath.toLowerCase().includes(keyword) ||
        port.serviceName?.toLowerCase().includes(keyword) ||
        port.localAddress.toLowerCase().includes(keyword) ||
        String(port.localPort).includes(keyword) ||
        String(port.pid).includes(keyword);

      return (
        matchesProtocol &&
        matchesVisibility &&
        matchesCategory &&
        matchesKeyword
      );
    })
    .sort((left, right) => {
      const pinnedOrder =
        Number(right.isManuallyPinned) - Number(left.isManuallyPinned);
      if (pinnedOrder !== 0) return pinnedOrder;

      if (!sortKey.value) return 0;
      const leftValue = sortKey.value === "port" ? left.localPort : left.pid;
      const rightValue = sortKey.value === "port" ? right.localPort : right.pid;
      const comparison = leftValue - rightValue;
      return sortDirection.value === "asc" ? comparison : -comparison;
    });
});

const commonCount = computed(
  () => displayPorts.value.filter((port) => port.isCommonService).length,
);
const localCount = computed(
  () =>
    ports.value.filter((port) => port.serviceCategory === "local_service")
      .length,
);
const systemCount = computed(
  () =>
    ports.value.filter(
      (port) => port.serviceCategory === "system_application",
    ).length,
);
const favoriteServiceRows = computed(() =>
  favoriteServices.value.map((service) => ({
    ...service,
    matchCount: ports.value.filter((port) => port.localPort === service.port)
      .length,
  })),
);

// Port scanning runs in Rust because browser APIs cannot safely or completely
// inspect local listeners. Do not replace this with shell commands from input.
async function refreshPorts() {
  if (loading.value) return;
  loading.value = true;
  error.value = "";

  try {
    ports.value = await invoke<PortInfo[]>("list_ports");
    lastUpdated.value = new Date();
  } catch (reason) {
    error.value =
      typeof reason === "string" ? reason : "端口数据读取失败，请稍后重试";
  } finally {
    loading.value = false;
  }
}

// Always clear the previous timer before scheduling. Settings watchers call
// this function whenever the enabled state or interval changes.
function scheduleRefresh() {
  window.clearInterval(refreshTimer);
  refreshTimer = undefined;
  if (autoRefresh.value) {
    refreshTimer = window.setInterval(
      refreshPorts,
      refreshInterval.value * 1000,
    );
  }
}

function toggleAutoRefresh() {
  autoRefresh.value = !autoRefresh.value;
  scheduleRefresh();
}

function toggleSort(key: Exclude<SortKey, null>) {
  if (sortKey.value !== key) {
    sortKey.value = key;
    sortDirection.value = "asc";
  } else if (sortDirection.value === "asc") {
    sortDirection.value = "desc";
  } else {
    sortKey.value = null;
    sortDirection.value = "asc";
  }
}

function sortIndicator(key: Exclude<SortKey, null>) {
  if (sortKey.value !== key) return "↕";
  return sortDirection.value === "asc" ? "↑" : "↓";
}

function openFavoriteDialog(port?: DisplayPortInfo) {
  favoriteName.value = "";
  favoritePort.value = port?.localPort ?? null;
  favoriteFormError.value = "";
  favoriteDialogOpen.value = true;
}

function addFavoriteService() {
  const name = favoriteName.value.trim();
  const port = Number(favoritePort.value);

  if (!name) {
    favoriteFormError.value = "请输入服务名称";
    return;
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    favoriteFormError.value = "端口必须是 1 到 65535 的整数";
    return;
  }
  if (favoriteServices.value.some((service) => service.port === port)) {
    favoriteFormError.value = `端口 ${port} 已在常用服务中`;
    return;
  }

  favoriteServices.value.push({
    id: `${Date.now()}-${port}`,
    name,
    port,
  });
  favoriteDialogOpen.value = false;
  showToast(`已将 ${name}（${port}）加入常用服务`);
}

function removeFavoriteService(id: string) {
  const service = favoriteServices.value.find((item) => item.id === id);
  favoriteServices.value = favoriteServices.value.filter(
    (item) => item.id !== id,
  );
  if (service) showToast(`已移除常用服务 ${service.name}`);
}

// Preferences are local-only and may contain stale or malformed data after an
// upgrade. Validate every persisted field before applying it to reactive state.
function loadPreferences() {
  try {
    const storedFavorites = JSON.parse(
      localStorage.getItem(FAVORITES_STORAGE_KEY) || "[]",
    ) as FavoriteService[];
    favoriteServices.value = storedFavorites.filter(
      (service) =>
        typeof service.id === "string" &&
        typeof service.name === "string" &&
        Number.isInteger(service.port) &&
        service.port >= 1 &&
        service.port <= 65535,
    );

    const storedTheme = localStorage.getItem(THEME_STORAGE_KEY);
    const storedAppearance = localStorage.getItem(APPEARANCE_STORAGE_KEY);
    if (storedTheme === "forest" || storedTheme === "ocean") {
      lightTheme.value = storedTheme;
    }
    if (
      storedAppearance === "system" ||
      storedAppearance === "light" ||
      storedAppearance === "dark"
    ) {
      appearanceMode.value = storedAppearance;
    } else if (storedTheme === "midnight") {
      appearanceMode.value = "dark";
    }

    const storedSort = JSON.parse(
      localStorage.getItem(SORT_STORAGE_KEY) || "null",
    ) as { key?: SortKey; direction?: SortDirection } | null;
    if (
      storedSort &&
      (storedSort.key === "port" || storedSort.key === "pid") &&
      (storedSort.direction === "asc" || storedSort.direction === "desc")
    ) {
      sortKey.value = storedSort.key;
      sortDirection.value = storedSort.direction;
    }

    const storedSettings = JSON.parse(
      localStorage.getItem(SETTINGS_STORAGE_KEY) || "null",
    ) as {
      autoRefresh?: boolean;
      refreshInterval?: number;
      compactRows?: boolean;
      showSystemApplications?: boolean;
    } | null;
    if (storedSettings) {
      if (typeof storedSettings.autoRefresh === "boolean") {
        autoRefresh.value = storedSettings.autoRefresh;
      }
      if ([3, 5, 10, 30].includes(storedSettings.refreshInterval ?? 0)) {
        refreshInterval.value =
          storedSettings.refreshInterval as RefreshInterval;
      }
      if (typeof storedSettings.compactRows === "boolean") {
        compactRows.value = storedSettings.compactRows;
      }
      if (typeof storedSettings.showSystemApplications === "boolean") {
        showSystemApplications.value =
          storedSettings.showSystemApplications;
      }
    }
  } catch {
    localStorage.removeItem(FAVORITES_STORAGE_KEY);
    localStorage.removeItem(SORT_STORAGE_KEY);
  }
}

// Clamp the menu to the visible window. The menu is fixed-positioned and must
// not cause the application-level scrollbar to return.
function openContextMenu(event: MouseEvent, port: DisplayPortInfo) {
  const menuWidth = 240;
  const menuHeight = 330;
  contextMenu.value = {
    visible: true,
    x: Math.min(event.clientX, window.innerWidth - menuWidth - 10),
    y: Math.min(event.clientY, window.innerHeight - menuHeight - 10),
    port,
  };
}

function closeContextMenu() {
  contextMenu.value.visible = false;
}

function requestTermination() {
  const port = contextMenu.value.port;
  closeContextMenu();
  if (port?.canTerminate) confirmTarget.value = port;
}

// Clipboard writes can be unavailable in a WebView permission context, so keep
// the hidden-textarea fallback for packaged builds.
async function copyText(value: string, label: string) {
  closeContextMenu();
  try {
    await navigator.clipboard.writeText(value);
    showToast(`已复制${label}`);
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = value;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    const copied = document.execCommand("copy");
    textarea.remove();
    copied ? showToast(`已复制${label}`) : showToast(`复制${label}失败`);
  }
}

function filterByProcess() {
  const port = contextMenu.value.port;
  closeContextMenu();
  if (!port) return;
  query.value = port.processName || String(port.pid);
  showToast(`已筛选进程 ${port.processName || port.pid}`);
}

function toggleContextFavorite() {
  const port = contextMenu.value.port;
  closeContextMenu();
  if (!port) return;

  const favorite = favoriteServices.value.find(
    (service) => service.port === port.localPort,
  );
  if (favorite) {
    removeFavoriteService(favorite.id);
  } else {
    openFavoriteDialog(port);
  }
}

function contextFavoriteLabel(port: DisplayPortInfo) {
  return port.isManuallyPinned ? "移除常用服务" : "添加为常用服务";
}

async function terminateSelectedProcess() {
  const target = confirmTarget.value;
  if (!target || terminating.value) return;

  terminating.value = true;
  try {
    // The Rust command re-reads PID, path, UID, and process category before
    // sending SIGTERM. Frontend canTerminate is only a UI hint, not security.
    await invoke("terminate_process", {
      pid: target.pid,
      expectedProcessName: target.processName,
      expectedProcessPath: target.processPath,
    });
    confirmTarget.value = null;
    showToast(`已向 ${target.processName}（PID ${target.pid}）发送终止信号`);
    window.setTimeout(refreshPorts, 500);
  } catch (reason) {
    error.value =
      typeof reason === "string" ? reason : "终止进程失败，请刷新后重试";
    confirmTarget.value = null;
  } finally {
    terminating.value = false;
  }
}

function showToast(message: string) {
  toast.value = message;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toast.value = ""), 3500);
}

function categoryLabel(port: PortInfo) {
  return port.serviceCategory === "system_application"
    ? "系统应用"
    : "本地服务";
}

function handleEscape(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  closeContextMenu();
  confirmTarget.value = null;
  favoriteDialogOpen.value = false;
  settingsDialogOpen.value = false;
}

onMounted(() => {
  // Load persisted settings before the first timer is created.
  loadPreferences();
  systemThemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
  systemPrefersDark.value = systemThemeQuery.matches;
  systemThemeQuery.addEventListener("change", handleSystemThemeChange);
  refreshPorts();
  scheduleRefresh();
  window.addEventListener("click", closeContextMenu);
  window.addEventListener("blur", closeContextMenu);
  window.addEventListener("keydown", handleEscape);
});

watch(
  favoriteServices,
  (services) =>
    localStorage.setItem(FAVORITES_STORAGE_KEY, JSON.stringify(services)),
  { deep: true },
);
watch(lightTheme, (value) => localStorage.setItem(THEME_STORAGE_KEY, value));
watch(appearanceMode, (value) =>
  localStorage.setItem(APPEARANCE_STORAGE_KEY, value),
);
watch([sortKey, sortDirection], ([key, direction]) =>
  localStorage.setItem(SORT_STORAGE_KEY, JSON.stringify({ key, direction })),
);

// Persist grouped behavioral settings together and immediately rebuild the
// refresh timer so the UI and runtime behavior cannot drift apart.
watch(
  [autoRefresh, refreshInterval, compactRows, showSystemApplications],
  ([enabled, interval, compact, showSystem]) => {
    localStorage.setItem(
      SETTINGS_STORAGE_KEY,
      JSON.stringify({
        autoRefresh: enabled,
        refreshInterval: interval,
        compactRows: compact,
        showSystemApplications: showSystem,
      }),
    );
    scheduleRefresh();
  },
);

onBeforeUnmount(() => {
  window.clearInterval(refreshTimer);
  window.clearTimeout(toastTimer);
  window.removeEventListener("click", closeContextMenu);
  window.removeEventListener("blur", closeContextMenu);
  window.removeEventListener("keydown", handleEscape);
  systemThemeQuery?.removeEventListener("change", handleSystemThemeChange);
});

function handleSystemThemeChange(event: MediaQueryListEvent) {
  systemPrefersDark.value = event.matches;
}
</script>

<template>
  <main
    class="app-shell"
    :class="{ 'compact-rows': compactRows }"
    :data-theme="effectiveTheme"
  >
    <header class="topbar">
      <div>
        <p class="eyebrow">SERVICE & PORT MONITOR</p>
        <h1>Port Sentinel</h1>
        <p class="subtitle">识别本机服务、系统应用及其占用的网络端口</p>
      </div>
      <div class="header-actions">
        <button class="settings-button" @click="settingsDialogOpen = true">
          <span>⚙</span>
          设置
        </button>
        <button class="refresh-button" :disabled="loading" @click="refreshPorts">
          <span class="refresh-icon" :class="{ spinning: loading }">↻</span>
          {{ loading ? "扫描中" : "立即刷新" }}
        </button>
      </div>
    </header>

    <section class="stats" aria-label="服务统计">
      <article class="stat-card common">
        <span>常用服务</span>
        <strong>{{ commonCount }}</strong>
      </article>
      <article class="stat-card local">
        <span>本地服务</span>
        <strong>{{ localCount }}</strong>
      </article>
      <article class="stat-card system">
        <span>系统应用</span>
        <strong>{{ systemCount }}</strong>
      </article>
      <article class="stat-card">
        <span>端口记录</span>
        <strong>{{ ports.length }}</strong>
      </article>
    </section>

    <section class="panel">
      <div class="toolbar">
        <label class="search">
          <span>⌕</span>
          <input
            v-model="query"
            type="search"
            placeholder="搜索服务、端口、进程、路径或 PID"
          />
        </label>

        <div class="segmented" aria-label="服务分类">
          <button
            v-for="option in [
              ['ALL', '全部'],
              ['COMMON', '常用'],
              ['LOCAL', '本地'],
              ['SYSTEM', '系统'],
            ] as const"
            :key="option[0]"
            :class="{ active: category === option[0] }"
            @click="category = option[0]"
          >
            {{ option[1] }}
          </button>
        </div>

        <div class="segmented compact" aria-label="协议筛选">
          <button
            v-for="option in ['ALL', 'TCP', 'UDP'] as const"
            :key="option"
            :class="{ active: protocol === option }"
            @click="protocol = option"
          >
            {{ option === "ALL" ? "全部" : option }}
          </button>
        </div>
      </div>

      <div class="sub-toolbar">
        <div class="favorite-controls">
          <span>常用服务自动置顶，也可按端口手动添加</span>
          <button class="add-favorite-button" @click="openFavoriteDialog()">
            + 添加常用服务
          </button>
        </div>
        <div class="sub-toolbar-actions">
          <span v-if="sortKey" class="sort-status">
            按 {{ sortKey === "port" ? "端口" : "PID" }}
            {{ sortDirection === "asc" ? "升序" : "降序" }}
          </span>
          <button
            class="auto-refresh"
            :class="{ active: autoRefresh }"
            @click="toggleAutoRefresh"
          >
            <span class="switch"><i /></span>
            {{ refreshInterval }} 秒自动刷新
          </button>
        </div>
      </div>

      <div v-if="favoriteServiceRows.length" class="favorite-service-panel">
        <div class="favorite-service-heading">
          <div>
            <strong>手动常用服务</strong>
            <span>{{ favoriteServiceRows.length }} 项配置</span>
          </div>
          <button @click="openFavoriteDialog()">添加</button>
        </div>
        <div class="favorite-service-list">
          <div
            v-for="service in favoriteServiceRows"
            :key="service.id"
            class="favorite-service-row"
          >
            <strong>{{ service.name }}</strong>
            <span class="mono">{{ service.port }}</span>
            <span
              class="favorite-status"
              :class="{ active: service.matchCount > 0 }"
            >
              {{
                service.matchCount > 0
                  ? `运行中 · ${service.matchCount} 条`
                  : "未发现"
              }}
            </span>
            <button
              :aria-label="`移除 ${service.name}`"
              @click="removeFavoriteService(service.id)"
            >
              移除
            </button>
          </div>
        </div>
      </div>

      <div v-if="error" class="error-banner">
        <span>{{ error }}</span>
        <button @click="error = ''">关闭</button>
      </div>

      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>服务</th>
              <th>分类</th>
              <th>协议</th>
              <th>本地地址</th>
              <th>
                <button
                  class="sort-button"
                  :class="{ active: sortKey === 'port' }"
                  @click="toggleSort('port')"
                >
                  端口 <span>{{ sortIndicator("port") }}</span>
                </button>
              </th>
              <th>进程</th>
              <th>
                <button
                  class="sort-button"
                  :class="{ active: sortKey === 'pid' }"
                  @click="toggleSort('pid')"
                >
                  PID <span>{{ sortIndicator("pid") }}</span>
                </button>
              </th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="port in filteredPorts"
              :key="`${port.protocol}-${port.localAddress}-${port.localPort}-${port.pid}`"
              :class="{
                'common-row': port.isCommonService,
                'pinned-row': port.isManuallyPinned,
              }"
              @contextmenu.prevent.stop="openContextMenu($event, port)"
            >
              <td>
                <div class="service-cell">
                  <strong>{{ port.serviceName || "其他服务" }}</strong>
                  <span>
                    {{ port.isManuallyPinned ? "手动置顶 · " : "" }}{{ port.state }}
                  </span>
                </div>
              </td>
              <td>
                <span
                  class="category-badge"
                  :class="
                    port.serviceCategory === 'system_application'
                      ? 'system'
                      : 'local'
                  "
                >
                  {{ categoryLabel(port) }}
                </span>
              </td>
              <td>
                <span class="protocol-badge" :class="port.protocol.toLowerCase()">
                  {{ port.protocol }}
                </span>
              </td>
              <td class="mono address">{{ port.localAddress }}</td>
              <td class="mono port">{{ port.localPort }}</td>
              <td>
                <div class="process-cell" :title="port.processPath">
                  <strong>{{ port.processName || "未知进程" }}</strong>
                  <span>{{ port.processPath || "路径不可见" }}</span>
                </div>
              </td>
              <td class="mono muted">{{ port.pid }}</td>
            </tr>
          </tbody>
        </table>

        <div v-if="!loading && filteredPorts.length === 0" class="empty-state">
          <strong>{{ ports.length ? "没有匹配结果" : "暂未发现端口" }}</strong>
          <span>调整筛选条件或重新扫描</span>
        </div>
      </div>

      <footer class="panel-footer">
        <span>右键本地服务可终止占用进程</span>
        <span>显示 {{ filteredPorts.length }} / {{ ports.length }} 条记录</span>
        <span>
          {{
            lastUpdated
              ? `最后更新 ${lastUpdated.toLocaleTimeString()}`
              : "等待首次扫描"
          }}
        </span>
      </footer>
    </section>

    <div
      v-if="contextMenu.visible && contextMenu.port"
      class="context-menu"
      :style="{ left: `${contextMenu.x}px`, top: `${contextMenu.y}px` }"
      @click.stop
    >
      <div class="context-title">
        <div>
          <strong>{{ contextMenu.port.processName }}</strong>
          <small>{{ contextMenu.port.serviceName || "其他服务" }}</small>
        </div>
        <span>PID {{ contextMenu.port.pid }}</span>
      </div>
      <button @click="copyText(String(contextMenu.port.localPort), '端口')">
        复制端口 <kbd>{{ contextMenu.port.localPort }}</kbd>
      </button>
      <button @click="copyText(String(contextMenu.port.pid), ' PID')">
        复制 PID <kbd>{{ contextMenu.port.pid }}</kbd>
      </button>
      <button @click="copyText(contextMenu.port.localAddress, '本地地址')">
        复制本地地址
      </button>
      <button
        :disabled="!contextMenu.port.processPath"
        @click="copyText(contextMenu.port.processPath, '进程路径')"
      >
        复制进程路径
      </button>
      <div class="context-separator" />
      <button @click="filterByProcess">仅查看此进程</button>
      <button @click="toggleContextFavorite">
        {{ contextFavoriteLabel(contextMenu.port) }}
      </button>
      <div class="context-separator" />
      <button
        class="danger-action"
        :disabled="!contextMenu.port.canTerminate"
        @click="requestTermination"
      >
        终止此进程
      </button>
      <p v-if="!contextMenu.port.canTerminate">系统应用或非当前用户进程不可终止</p>
    </div>

    <div v-if="confirmTarget" class="modal-backdrop" @click.self="confirmTarget = null">
      <section class="confirm-dialog" role="dialog" aria-modal="true">
        <div class="warning-icon">!</div>
        <h2>终止进程？</h2>
        <p>
          将向 <strong>{{ confirmTarget.processName }}</strong>
          发送正常终止信号，该进程提供的服务会立即停止。
        </p>
        <dl>
          <div><dt>PID</dt><dd>{{ confirmTarget.pid }}</dd></div>
          <div><dt>端口</dt><dd>{{ confirmTarget.localPort }}</dd></div>
          <div><dt>服务</dt><dd>{{ confirmTarget.serviceName || "其他服务" }}</dd></div>
        </dl>
        <div class="dialog-actions">
          <button class="cancel-button" @click="confirmTarget = null">取消</button>
          <button
            class="terminate-button"
            :disabled="terminating"
            @click="terminateSelectedProcess"
          >
            {{ terminating ? "正在终止" : "确认终止" }}
          </button>
        </div>
      </section>
    </div>

    <div
      v-if="favoriteDialogOpen"
      class="modal-backdrop"
      @click.self="favoriteDialogOpen = false"
    >
      <section class="favorite-dialog" role="dialog" aria-modal="true">
        <h2>添加常用服务</h2>
        <p>扫描到该端口时，服务会使用自定义名称并前置显示。</p>
        <form @submit.prevent="addFavoriteService">
          <label>
            <span>服务名称</span>
            <input
              v-model="favoriteName"
              type="text"
              maxlength="40"
              placeholder="例如：本地 API"
              autofocus
            />
          </label>
          <label>
            <span>端口</span>
            <input
              v-model.number="favoritePort"
              type="number"
              min="1"
              max="65535"
              placeholder="例如：8081"
            />
          </label>
          <div v-if="favoriteFormError" class="form-error">
            {{ favoriteFormError }}
          </div>
          <div class="dialog-actions">
            <button
              type="button"
              class="cancel-button"
              @click="favoriteDialogOpen = false"
            >
              取消
            </button>
            <button type="submit" class="primary-button">添加</button>
          </div>
        </form>
      </section>
    </div>

    <div
      v-if="settingsDialogOpen"
      class="modal-backdrop"
      @click.self="settingsDialogOpen = false"
    >
      <section class="settings-dialog" role="dialog" aria-modal="true">
        <div class="settings-heading">
          <div>
            <p class="eyebrow">PREFERENCES</p>
            <h2>设置</h2>
          </div>
          <button
            class="dialog-close"
            aria-label="关闭设置"
            @click="settingsDialogOpen = false"
          >
            ×
          </button>
        </div>

        <div class="settings-section">
          <div>
            <strong>外观模式</strong>
            <span>控制应用使用明亮或暗夜外观</span>
          </div>
          <div class="appearance-options">
            <button
              v-for="option in [
                ['system', '跟随系统', '◐'],
                ['light', '明亮', '☀'],
                ['dark', '暗夜', '☾'],
              ] as const"
              :key="option[0]"
              :class="{ active: appearanceMode === option[0] }"
              @click="appearanceMode = option[0]"
            >
              <b>{{ option[2] }}</b>
              <span>{{ option[1] }}</span>
            </button>
          </div>
          <p v-if="appearanceMode === 'system'" class="system-theme-status">
            当前系统使用{{ systemPrefersDark ? "暗色" : "浅色" }}外观
          </p>
        </div>

        <div class="settings-section">
          <div>
            <strong>扫描与刷新</strong>
            <span>控制端口数据的自动更新行为</span>
          </div>
          <div class="setting-rows">
            <label class="setting-row">
              <span>
                <strong>自动刷新</strong>
                <small>按指定时间间隔重新扫描端口</small>
              </span>
              <button
                class="setting-switch"
                :class="{ active: autoRefresh }"
                role="switch"
                :aria-checked="autoRefresh"
                @click="toggleAutoRefresh"
              >
                <i />
              </button>
            </label>
            <label class="setting-row">
              <span>
                <strong>刷新频率</strong>
                <small>频繁扫描会略微增加系统开销</small>
              </span>
              <select
                v-model.number="refreshInterval"
                :disabled="!autoRefresh"
                aria-label="自动刷新频率"
              >
                <option :value="3">3 秒</option>
                <option :value="5">5 秒</option>
                <option :value="10">10 秒</option>
                <option :value="30">30 秒</option>
              </select>
            </label>
          </div>
        </div>

        <div class="settings-section">
          <div>
            <strong>列表显示</strong>
            <span>调整端口列表的信息密度和内容</span>
          </div>
          <div class="setting-rows">
            <label class="setting-row">
              <span>
                <strong>紧凑行高</strong>
                <small>在同一窗口中显示更多端口记录</small>
              </span>
              <button
                class="setting-switch"
                :class="{ active: compactRows }"
                role="switch"
                :aria-checked="compactRows"
                @click="compactRows = !compactRows"
              >
                <i />
              </button>
            </label>
            <label class="setting-row">
              <span>
                <strong>显示系统应用</strong>
                <small>关闭后隐藏系统应用占用的端口</small>
              </span>
              <button
                class="setting-switch"
                :class="{ active: showSystemApplications }"
                role="switch"
                :aria-checked="showSystemApplications"
                @click="showSystemApplications = !showSystemApplications"
              >
                <i />
              </button>
            </label>
          </div>
        </div>

        <div class="settings-section">
          <div>
            <strong>明亮皮肤</strong>
            <span>系统或应用处于明亮模式时使用</span>
          </div>
          <div class="skin-options">
            <button
              :class="{ active: lightTheme === 'forest' }"
              @click="lightTheme = 'forest'"
            >
              <i class="skin-preview forest-preview" />
              <span>森林</span>
            </button>
            <button
              :class="{ active: lightTheme === 'ocean' }"
              @click="lightTheme = 'ocean'"
            >
              <i class="skin-preview ocean-preview" />
              <span>深海</span>
            </button>
            <div class="dark-skin-note">
              <i class="skin-preview midnight-preview" />
              <span>暗夜模式使用暗夜皮肤</span>
            </div>
          </div>
        </div>

        <div class="settings-footer">
          <span>设置会自动保存</span>
          <button class="primary-button" @click="settingsDialogOpen = false">
            完成
          </button>
        </div>
      </section>
    </div>

    <div v-if="toast" class="toast">{{ toast }}</div>
  </main>
</template>

<style>
:root {
  font-family: Inter, ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  color: #18211d;
  background: #eef3f0;
  font-synthesis: none;
  text-rendering: optimizeLegibility;
  -webkit-font-smoothing: antialiased;
}

* { box-sizing: border-box; }
html, body, #app { width: 100%; height: 100%; overflow: hidden; }
body { margin: 0; min-width: 320px; }
button, input, select { font: inherit; }
button { color: inherit; }
.app-shell {
  --page: #eef3f0;
  --page-glow: rgba(55, 157, 113, .13);
  --text: #18211d;
  --muted: #68756f;
  --accent: #1f7a55;
  --accent-soft: #e1f2e9;
  --accent-shadow: rgba(31,122,85,.2);
  --panel: rgba(255,255,255,.94);
  --panel-soft: #f7f9f8;
  --panel-muted: #edf1ef;
  --border: #d8e2dc;
  --row-border: #edf1ef;
  --row-hover: #f3f8f5;
  --common-row: #fffcf2;
  --common-hover: #fbf4df;
  --overlay: rgba(19,28,24,.36);
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 0;
  margin: 0;
  padding: 32px max(30px, calc((100vw - 1180px) / 2)) 24px;
  overflow: hidden;
  color: var(--text);
  background: radial-gradient(circle at 12% 0%, var(--page-glow), transparent 30%), var(--page);
  transition: color .2s, background .25s;
}
.app-shell[data-theme="ocean"] {
  --page: #eaf2f8;
  --page-glow: rgba(34, 126, 183, .18);
  --text: #142b3b;
  --muted: #60798a;
  --accent: #176d9c;
  --accent-soft: #dceef8;
  --accent-shadow: rgba(23,109,156,.22);
  --panel: rgba(250,253,255,.95);
  --panel-soft: #f2f7fa;
  --panel-muted: #e5eef3;
  --border: #cfdee7;
  --row-border: #e5edf2;
  --row-hover: #edf6fb;
  --common-row: #f1f8fc;
  --common-hover: #e4f2fa;
  --overlay: rgba(13,35,49,.38);
}
.app-shell[data-theme="midnight"] {
  --page: #10151d;
  --page-glow: rgba(112, 96, 255, .2);
  --text: #edf1f7;
  --muted: #9aa8b9;
  --accent: #7768e8;
  --accent-soft: #29264d;
  --accent-shadow: rgba(68,55,170,.35);
  --panel: rgba(25,32,43,.96);
  --panel-soft: #202936;
  --panel-muted: #293442;
  --border: #344151;
  --row-border: #303b49;
  --row-hover: #242f3d;
  --common-row: #28283b;
  --common-hover: #30304a;
  --overlay: rgba(4,7,11,.62);
}
.topbar { display: flex; flex: 0 0 auto; align-items: flex-end; justify-content: space-between; gap: 24px; margin-bottom: 24px; }
.eyebrow { margin: 0 0 7px; color: var(--accent); font-size: 11px; font-weight: 800; letter-spacing: .16em; }
h1 { margin: 0; font-size: clamp(34px, 5vw, 50px); line-height: 1; letter-spacing: -.055em; }
.subtitle { margin: 11px 0 0; color: var(--muted); font-size: 14px; }
.header-actions { display: flex; align-items: center; gap: 10px; }
.settings-button { display: flex; align-items: center; gap: 7px; border: 1px solid var(--border); border-radius: 11px; padding: 10px 13px; color: var(--text); background: var(--panel); cursor: pointer; }
.settings-button span { color: var(--accent); font-size: 15px; }
.settings-button:hover { background: var(--panel-soft); }
.refresh-button { display: flex; align-items: center; gap: 8px; border: 0; border-radius: 12px; padding: 12px 18px; color: white; background: var(--accent); box-shadow: 0 8px 18px var(--accent-shadow); cursor: pointer; }
.refresh-button:disabled { opacity: .7; cursor: wait; }
.refresh-icon { font-size: 19px; }
.spinning { animation: spin .9s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
.stats { display: grid; flex: 0 0 auto; grid-template-columns: repeat(4, 1fr); gap: 14px; margin-bottom: 16px; }
.stat-card { position: relative; overflow: hidden; min-height: 98px; padding: 17px 20px; border: 1px solid var(--border); border-radius: 16px; background: var(--panel); box-shadow: 0 8px 30px rgba(39,64,52,.05); }
.stat-card::after { position: absolute; right: -22px; bottom: -36px; width: 90px; height: 90px; border-radius: 50%; background: #dcebe3; content: ""; }
.stat-card.common::after { background: #e9dfbd; }
.stat-card.local::after { background: #d5ebdf; }
.stat-card.system::after { background: #dae4ef; }
.stat-card span { display: block; margin-bottom: 8px; color: #748079; font-size: 12px; font-weight: 650; }
.stat-card strong { font-size: 30px; line-height: 1; }
.panel { display: flex; flex: 1 1 auto; min-height: 0; overflow: hidden; border: 1px solid var(--border); border-radius: 18px; background: var(--panel); box-shadow: 0 18px 50px rgba(42,68,55,.08); flex-direction: column; }
.toolbar { display: flex; align-items: center; gap: 10px; padding: 14px 16px 10px; }
.search { display: flex; flex: 1; align-items: center; gap: 9px; min-width: 230px; padding: 0 13px; border: 1px solid var(--border); border-radius: 10px; background: var(--panel-soft); }
.search span { color: #728078; font-size: 20px; }
.search input { width: 100%; border: 0; outline: 0; padding: 10px 0; color: var(--text); background: transparent; }
.segmented { display: flex; padding: 3px; border-radius: 10px; background: var(--panel-muted); }
.segmented button { border: 0; border-radius: 8px; padding: 8px 11px; color: var(--muted); background: transparent; cursor: pointer; }
.segmented button.active { color: var(--text); background: var(--panel); box-shadow: 0 2px 6px rgba(38,55,46,.1); }
.segmented.compact button { padding-inline: 9px; }
.sub-toolbar { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 0 17px 11px; color: var(--muted); font-size: 11px; border-bottom: 1px solid var(--row-border); }
.favorite-controls, .sub-toolbar-actions { display: flex; align-items: center; gap: 10px; }
.add-favorite-button { border: 1px solid var(--border); border-radius: 8px; padding: 6px 9px; color: var(--accent); background: var(--panel-soft); font-size: 10px; font-weight: 750; cursor: pointer; }
.sort-status { padding-right: 10px; border-right: 1px solid var(--border); }
.favorite-service-panel { flex: 0 0 auto; border-bottom: 1px solid var(--row-border); background: var(--panel-soft); }
.favorite-service-heading { display: flex; align-items: center; justify-content: space-between; padding: 8px 16px 6px; }
.favorite-service-heading div { display: flex; align-items: baseline; gap: 8px; }
.favorite-service-heading strong { font-size: 10px; }
.favorite-service-heading span { color: var(--muted); font-size: 9px; }
.favorite-service-heading button { border: 0; padding: 3px 7px; color: var(--accent); background: transparent; font-size: 9px; font-weight: 750; cursor: pointer; }
.favorite-service-list { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); max-height: 92px; padding: 0 12px 8px; overflow: auto; gap: 6px; }
.favorite-service-row { display: grid; align-items: center; grid-template-columns: minmax(90px, 1fr) 58px 86px 38px; gap: 8px; min-width: 0; border: 1px solid var(--border); border-radius: 8px; padding: 6px 8px; background: var(--panel); font-size: 9px; }
.favorite-service-row strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.favorite-status { color: var(--muted); }
.favorite-status.active { color: var(--accent); font-weight: 750; }
.favorite-service-row button { border: 0; padding: 2px; color: #a84a43; background: transparent; font-size: 9px; cursor: pointer; }
.auto-refresh { display: flex; align-items: center; gap: 8px; border: 0; padding: 5px 2px; color: #6b7770; background: transparent; cursor: pointer; }
.switch { position: relative; width: 34px; height: 19px; border-radius: 99px; background: #cbd4cf; transition: background .2s; }
.switch i { position: absolute; top: 3px; left: 3px; width: 13px; height: 13px; border-radius: 50%; background: white; transition: transform .2s; }
.auto-refresh.active .switch { background: var(--accent); }
.auto-refresh.active .switch i { transform: translateX(15px); }
.error-banner { display: flex; justify-content: space-between; padding: 11px 16px; color: #8e332d; background: #fff0ee; }
.error-banner button { border: 0; color: #8e332d; background: transparent; font-weight: 700; cursor: pointer; }
.table-wrap { position: relative; flex: 1 1 auto; min-height: 130px; overflow: auto; overscroll-behavior: contain; }
table { width: 100%; border-collapse: collapse; }
th { position: sticky; top: 0; z-index: 1; padding: 11px 15px; color: var(--muted); background: var(--panel-soft); font-size: 10px; font-weight: 750; letter-spacing: .05em; text-align: left; text-transform: uppercase; }
.sort-button { display: inline-flex; align-items: center; gap: 4px; border: 0; padding: 0; color: inherit; background: transparent; font-size: inherit; font-weight: inherit; letter-spacing: inherit; text-transform: inherit; cursor: pointer; }
.sort-button span { font-size: 12px; }
.sort-button.active { color: var(--accent); }
td { padding: 11px 15px; border-top: 1px solid var(--row-border); font-size: 12px; }
.compact-rows td { padding-top: 7px; padding-bottom: 7px; }
.compact-rows .service-cell span, .compact-rows .process-cell span { margin-top: 1px; }
tbody tr { cursor: default; }
tbody tr:hover { background: var(--row-hover); }
tbody tr.common-row { background: var(--common-row); }
tbody tr.common-row:hover { background: var(--common-hover); }
tbody tr.pinned-row td:first-child { box-shadow: inset 3px 0 var(--accent); }
.mono { font-family: "SFMono-Regular", Consolas, "Liberation Mono", monospace; }
.address { color: #45524b; }
.port { color: var(--text); font-size: 13px; font-weight: 800; }
.muted { color: #7a867f; }
.service-cell, .process-cell { display: flex; flex-direction: column; min-width: 0; }
.service-cell strong, .process-cell strong { overflow: hidden; color: var(--text); font-size: 12px; text-overflow: ellipsis; white-space: nowrap; }
.service-cell span, .process-cell span { overflow: hidden; max-width: 260px; margin-top: 3px; color: #929c96; font-size: 9px; text-overflow: ellipsis; white-space: nowrap; }
.category-badge, .protocol-badge { display: inline-flex; justify-content: center; border-radius: 6px; padding: 4px 7px; font-size: 9px; font-weight: 800; white-space: nowrap; }
.category-badge.local { color: #25704f; background: #e1f2e9; }
.category-badge.system { color: #596a7d; background: #e9eef4; }
.protocol-badge.tcp { color: #275d94; background: #e4effb; }
.protocol-badge.udp { color: #92651e; background: #fbefd8; }
.empty-state { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; color: #7b8780; }
.empty-state strong { margin-bottom: 5px; color: #48564f; }
.panel-footer { display: flex; justify-content: space-between; padding: 10px 16px; border-top: 1px solid var(--row-border); color: var(--muted); background: var(--panel-soft); font-size: 10px; }
.context-menu { position: fixed; z-index: 50; width: 240px; padding: 7px; border: 1px solid var(--border); border-radius: 12px; background: var(--panel); box-shadow: 0 16px 50px rgba(21,37,29,.2); }
.context-title { display: flex; align-items: flex-start; justify-content: space-between; gap: 10px; padding: 7px 9px 9px; border-bottom: 1px solid var(--row-border); font-size: 11px; }
.context-title div { display: flex; min-width: 0; flex-direction: column; gap: 3px; }
.context-title strong, .context-title small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.context-title small { color: var(--muted); font-size: 9px; }
.context-title span { color: #89938e; }
.context-menu button { display: flex; align-items: center; justify-content: space-between; width: 100%; margin-top: 2px; border: 0; border-radius: 8px; padding: 8px 9px; text-align: left; background: transparent; cursor: pointer; }
.context-menu button kbd { overflow: hidden; max-width: 105px; color: var(--muted); font-family: "SFMono-Regular", Consolas, monospace; font-size: 9px; font-weight: 400; text-overflow: ellipsis; }
.context-menu button:hover:not(:disabled):not(.danger-action) { background: var(--panel-soft); }
.context-menu button.danger-action { color: #a2332d; }
.context-menu button.danger-action:hover:not(:disabled) { background: #fff0ee; }
.context-menu button:disabled { color: #a4aca8; cursor: not-allowed; }
.context-menu p { margin: 3px 9px 7px; color: #969f9a; font-size: 9px; line-height: 1.4; }
.context-separator { height: 1px; margin: 5px 3px; background: var(--row-border); }
.modal-backdrop { position: fixed; inset: 0; z-index: 60; display: grid; place-items: center; padding: 20px; background: var(--overlay); backdrop-filter: blur(3px); }
.confirm-dialog, .favorite-dialog, .settings-dialog { width: min(420px, 100%); padding: 26px; border: 1px solid var(--border); border-radius: 18px; background: var(--panel); box-shadow: 0 24px 80px rgba(15,25,20,.3); }
.warning-icon { display: grid; place-items: center; width: 42px; height: 42px; border-radius: 50%; color: #a3352f; background: #fff0ee; font-size: 22px; font-weight: 800; }
.confirm-dialog h2, .favorite-dialog h2 { margin: 15px 0 8px; font-size: 22px; }
.confirm-dialog > p { margin: 0; color: #68746e; font-size: 13px; line-height: 1.65; }
.confirm-dialog dl { margin: 18px 0; padding: 12px 14px; border-radius: 10px; background: var(--panel-soft); }
.confirm-dialog dl div { display: flex; justify-content: space-between; padding: 4px 0; font-size: 12px; }
.confirm-dialog dt { color: #849089; }
.confirm-dialog dd { margin: 0; font-weight: 700; }
.dialog-actions { display: flex; justify-content: flex-end; gap: 9px; }
.dialog-actions button { border: 0; border-radius: 9px; padding: 10px 16px; cursor: pointer; }
.cancel-button { background: #edf1ef; }
.terminate-button { color: white; background: #a83b35; }
.terminate-button:disabled { opacity: .6; cursor: wait; }
.favorite-dialog h2 { margin-top: 0; }
.favorite-dialog > p { margin: 0 0 18px; color: var(--muted); font-size: 12px; line-height: 1.6; }
.favorite-dialog form { display: grid; gap: 13px; }
.favorite-dialog label { display: grid; gap: 6px; color: var(--muted); font-size: 11px; font-weight: 700; }
.favorite-dialog input { width: 100%; border: 1px solid var(--border); border-radius: 9px; outline: 0; padding: 10px 11px; color: var(--text); background: var(--panel-soft); }
.favorite-dialog input:focus { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
.form-error { color: #b4453e; font-size: 11px; }
.primary-button { color: white; background: var(--accent); }
.settings-dialog { width: min(580px, 100%); max-height: min(760px, calc(100vh - 40px)); padding: 0; overflow: auto; }
.settings-heading { display: flex; align-items: flex-start; justify-content: space-between; padding: 24px 25px 18px; border-bottom: 1px solid var(--row-border); }
.settings-heading .eyebrow { margin-bottom: 5px; }
.settings-heading h2 { margin: 0; font-size: 25px; }
.dialog-close { display: grid; place-items: center; width: 30px; height: 30px; border: 0; border-radius: 8px; color: var(--muted); background: var(--panel-soft); font-size: 20px; cursor: pointer; }
.settings-section { padding: 20px 25px; border-bottom: 1px solid var(--row-border); }
.settings-section > div:first-child { display: flex; flex-direction: column; gap: 4px; }
.settings-section > div:first-child strong { font-size: 13px; }
.settings-section > div:first-child span { color: var(--muted); font-size: 10px; }
.appearance-options { display: grid; grid-template-columns: repeat(3, 1fr); gap: 9px; margin-top: 14px; }
.appearance-options button { display: flex; align-items: center; gap: 9px; border: 1px solid var(--border); border-radius: 11px; padding: 11px 12px; color: var(--muted); background: var(--panel-soft); cursor: pointer; }
.appearance-options button b { display: grid; place-items: center; width: 25px; height: 25px; border-radius: 7px; color: var(--text); background: var(--panel); font-size: 14px; }
.appearance-options button span { font-size: 11px; font-weight: 700; }
.appearance-options button.active { border-color: var(--accent); color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
.system-theme-status { margin: 10px 0 0; color: var(--muted); font-size: 10px; }
.skin-options { display: grid; grid-template-columns: 1fr 1fr; gap: 9px; margin-top: 14px; }
.skin-options button, .dark-skin-note { display: flex; align-items: center; gap: 10px; border: 1px solid var(--border); border-radius: 11px; padding: 9px; color: var(--muted); background: var(--panel-soft); font-size: 11px; font-weight: 700; }
.skin-options button { cursor: pointer; }
.skin-options button.active { border-color: var(--accent); color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft); }
.skin-preview { display: block; width: 42px; height: 30px; border: 1px solid rgba(0,0,0,.08); border-radius: 7px; }
.forest-preview { background: linear-gradient(135deg, #eef3f0 0 58%, #1f7a55 58%); }
.ocean-preview { background: linear-gradient(135deg, #eaf2f8 0 58%, #176d9c 58%); }
.midnight-preview { background: linear-gradient(135deg, #10151d 0 58%, #7768e8 58%); }
.dark-skin-note { grid-column: 1 / -1; }
.setting-rows { display: grid; gap: 8px; margin-top: 14px; }
.setting-row { display: flex; align-items: center; justify-content: space-between; gap: 20px; border: 1px solid var(--border); border-radius: 11px; padding: 10px 12px; background: var(--panel-soft); }
.setting-row > span { display: flex; flex-direction: column; gap: 3px; }
.setting-row strong { font-size: 11px; }
.setting-row small { color: var(--muted); font-size: 9px; }
.setting-row select { min-width: 88px; border: 1px solid var(--border); border-radius: 8px; outline: 0; padding: 7px 9px; color: var(--text); background: var(--panel); font-size: 10px; }
.setting-row select:disabled { opacity: .45; }
.setting-switch { position: relative; flex: 0 0 auto; width: 38px; height: 22px; border: 0; border-radius: 99px; padding: 0; background: #c5ceca; cursor: pointer; transition: background .2s; }
.setting-switch i { position: absolute; top: 3px; left: 3px; width: 16px; height: 16px; border-radius: 50%; background: white; box-shadow: 0 1px 3px rgba(0,0,0,.18); transition: transform .2s; }
.setting-switch.active { background: var(--accent); }
.setting-switch.active i { transform: translateX(16px); }
.settings-footer { display: flex; align-items: center; justify-content: space-between; padding: 15px 25px; color: var(--muted); font-size: 10px; background: var(--panel-soft); }
.settings-footer button { border: 0; border-radius: 9px; padding: 9px 18px; cursor: pointer; }
.toast { position: fixed; left: 50%; bottom: 28px; z-index: 80; transform: translateX(-50%); border-radius: 10px; padding: 11px 16px; color: white; background: var(--accent); box-shadow: 0 10px 30px rgba(20,35,27,.25); font-size: 12px; }
.app-shell[data-theme="midnight"] .stat-card::after { opacity: .2; }
.app-shell[data-theme="midnight"] .address,
.app-shell[data-theme="midnight"] .service-cell span,
.app-shell[data-theme="midnight"] .process-cell span,
.app-shell[data-theme="midnight"] .muted,
.app-shell[data-theme="midnight"] .auto-refresh { color: #9aa8b9; }
.app-shell[data-theme="midnight"] .cancel-button { color: var(--text); background: var(--panel-muted); }
.app-shell[data-theme="midnight"] .stat-card span,
.app-shell[data-theme="midnight"] .empty-state,
.app-shell[data-theme="midnight"] .empty-state strong { color: var(--muted); }
@media (max-width: 950px) {
  .app-shell { padding: 22px 18px 16px; }
  .topbar { margin-bottom: 16px; }
  h1 { font-size: 38px; }
  .subtitle { margin-top: 7px; }
  .stats { grid-template-columns: repeat(2,1fr); }
  .stat-card { min-height: 74px; padding: 13px 16px; }
  .stat-card strong { font-size: 24px; }
  .toolbar { flex-wrap: wrap; }
  .search { flex-basis: 100%; }
  .topbar { align-items: flex-start; }
  .header-actions { align-items: flex-end; flex-direction: column-reverse; }
  .sub-toolbar { align-items: flex-start; flex-direction: column; }
  .sub-toolbar-actions { width: 100%; justify-content: space-between; }
  .favorite-service-list { grid-template-columns: 1fr; max-height: 82px; }
  .panel-footer span:first-child { display: none; }
}
@media (max-width: 620px) {
  .appearance-options { grid-template-columns: 1fr; }
  .skin-options { grid-template-columns: 1fr; }
  .dark-skin-note { grid-column: auto; }
}
</style>
