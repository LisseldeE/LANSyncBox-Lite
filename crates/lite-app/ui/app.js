// LANSyncBox Lite 浮窗交互脚本
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

// 禁用 WebView 默认右键菜单（打印、另存为等浏览器菜单项）
window.addEventListener("contextmenu", (event) => event.preventDefault());

const $ = (id) => document.getElementById(id);
let toastTimer = null;
let pollTimer = null;
let currentLang = "zh-CN";

// 以中文原文为键的英文翻译表，切换语言时按需替换
const EN = {
  "收起": "Collapse",
  "正在读取设备信息…": "Loading device info…",
  "读取设备信息失败": "Failed to load device info",
  "设备证书指纹": "Device certificate fingerprint",
  "同步项": "Sync items",
  "添加同步项": "Add sync item",
  "立即同步": "Sync now",
  "日志": "Logs",
  "设置": "Settings",
  "关闭": "Close",
  "选择这台电脑在配对中的角色：": "Choose this computer's role in pairing:",
  "添加目标端": "Add target",
  "这台电脑主动连接另一台设备，并选择要同步的目录。": "This computer connects to another device and chooses folders to sync.",
  "进入连接模式": "Connection mode",
  "这台电脑等待对方添加，显示 4 位校验码配合完成配对。": "This computer waits to be added and shows a 4-digit code to finish pairing.",
  "上一步": "Back",
  "返回": "Back",
  "常规": "General",
  "开机自启动": "Launch at startup",
  "登录系统后自动在后台运行": "Run in the background after signing in",
  "语言": "Language",
  "界面和系统通知的显示语言": "Display language for the UI and system notifications",
  "通知": "Notifications",
  "系统通知": "System notifications",
  "连接设备并开始同步时发送系统通知": "Send a system notification when a device connects and sync starts",
  "取消": "Cancel",
  "删除": "Delete",
  "未命名设备": "Unnamed device",
  "本机：": "Local: ",
  "目标：": "Remote: ",
  "暂停": "Pause",
  "启用": "Enable",
  "已停用": "Disabled",
  "已关闭": "Off",
  "同步开关": "Sync switch",
  "未连接": "Disconnected",
  "同步中": "Syncing",
  "已同步": "Synced",
  "同步异常": "Sync error",
  "还没有同步项": "No sync items yet",
  "点击右上角「添加同步项」，配对设备并选择要同步或镜像的目录。": "Click “Add sync item” in the top-right corner to pair a device and choose folders to sync or mirror.",
  "端口": "Port",
  "指纹": "Fingerprint",
  "同步项已暂停": "Sync item paused",
  "同步项已启用": "Sync item enabled",
  "已开启同步": "Sync enabled",
  "已关闭同步": "Sync disabled",
  "删除同步项": "Delete sync item",
  "将从本机和「{name}」同时移除该同步项并清理同步状态；目标端离线时会在其上线后自动移除。不会删除两端目录中的文件。": "This removes the sync item from both this computer and “{name}” and clears its sync state. If the target is offline, it will be removed when it comes back online. Files in either folder are not deleted.",
  "同步项已删除": "Sync item deleted",
  "双向": "Two-way",
  "镜像 · 目标端到本机": "Mirror · Target to local",
  "镜像 · 本机到目标端": "Mirror · Local to target",
  "目标端 → 本机": "Target → Local",
  "本机 → 目标端": "Local → Target",
  "输入校验码": "Enter code",
  "同步方式": "Sync mode",
  "本地目录": "Local folder",
  "目标端目录": "Target folder",
  "确认同步项": "Confirm sync item",
  "请让另一台电脑选择「添加目标端」，搜索到本机后输入下面的 4 位校验码。": "On the other computer, choose “Add target”, find this device, and enter the 4-digit code below.",
  "校验码仅在本次连接模式期间有效，关闭后立即失效。": "The code is valid only during this connection session and expires when closed.",
  "本机：{name}\n端口：{port}": "Local: {name}\nPort: {port}",
  "结束连接模式": "End connection mode",
  "同步项已写入，正在返回主界面…": "Sync item saved, returning to the main screen…",
  "已与「{name}」配对，等待对方完成配置…": "Paired with “{name}”, waiting for the other device to finish setup…",
  "等待连接端输入校验码…": "Waiting for the other device to enter the code…",
  "同步项已添加": "Sync item added",
  "确保另一台电脑已选择「进入连接模式」，然后从下面的列表中选择它。": "Make sure the other computer is in “Connection mode”, then select it from the list below.",
  "正在搜索局域网内的设备…": "Searching for devices on the local network…",
  "搜索中…": "Searching…",
  "未找到设备": "No devices found",
  "请确认两台电脑在同一局域网，且目标端已经进入连接模式。": "Make sure both computers are on the same local network and the target is in connection mode.",
  "指纹 {fp}…": "Fingerprint {fp}…",
  "重新搜索": "Search again",
  "正在连接「{name}」({host})。请输入目标端屏幕上显示的 4 位校验码。": "Connecting to “{name}” ({host}). Enter the 4-digit code shown on the target screen.",
  "连接中…": "Connecting…",
  "连接": "Connect",
  "选择两个目录之间的同步方式。": "Choose how the two folders should sync.",
  "双向同步": "Two-way sync",
  "两边修改都会同步到另一边": "Changes on either side are synced to the other",
  "镜像同步": "Mirror sync",
  "按指定方向单向同步": "One-way sync in a chosen direction",
  "镜像模式下，目标端多出的文件会被删除，请确认方向。": "In mirror mode, extra files on the target will be deleted. Please confirm the direction.",
  "本机 → 目标端（本机为准）": "Local → Target (local is source of truth)",
  "目标端 → 本机（目标端为准）": "Target → Local (target is source of truth)",
  "下一步": "Next",
  "选择本机上要同步或镜像的文件夹。": "Choose the local folder to sync or mirror.",
  "尚未选择目录": "No folder selected",
  "重新选择文件夹": "Choose another folder",
  "选择文件夹": "Choose folder",
  "浏览目标端目录，选择要同步的目标文件夹。": "Browse the target folder and choose where to sync.",
  "正在读取目标端目录…": "Reading target folders…",
  "选择当前目录": "Use this folder",
  "重试": "Retry",
  "上一级": "Parent folder",
  "此目录下没有子文件夹。": "No subfolders in this directory.",
  "此目录下另有 {n} 个文件；同步项只选择文件夹。": "There are also {n} files here; a sync item only selects folders.",
  "确认无误后点击完成，两端会同时写入同步项。": "Click Finish to write this sync item on both devices.",
  "目标端": "Target",
  "未知设备": "Unknown device",
  "正在写入…": "Saving…",
  "完成": "Finish",
  "已触发同步": "Sync triggered",
  "已开启开机自启": "Launch at startup enabled",
  "已关闭开机自启": "Launch at startup disabled",
  "已开启系统通知": "System notifications enabled",
  "已关闭系统通知": "System notifications disabled",
  "语言已切换": "Language changed",
  "关于": "About",
  "版本": "Version",
  "轻量化局域网目录自动实时同步工具":
    "Lightweight automated real-time LAN folder sync tool",
  "作者": "Author",
  "开源协议": "License",
  "问题反馈": "Feedback",
  "官方网站": "Website",
  "赞助作者": "Sponsor",
  "用户协议": "Terms",
  "隐私政策": "Privacy",
  "检查更新": "Check for updates",
  "检查中…": "Checking…",
  "已是最新版本": "You're on the latest version",
  "软件更新": "Software Update",
  "更新内容": "What's new",
  "暂无更新说明": "No release notes",
  "发现新版本 {version}": "New version {version} available",
  "当前版本 {version}": "Current version {version}",
  "更新": "Update",
  "正在下载…": "Downloading…",
  "正在下载… {percent}%": "Downloading… {percent}%",
  "正在校验安装包…": "Verifying installer…",
  "校验通过，即将退出并安装更新": "Verified. The app will exit and install the update.",
  "更新失败：{error}": "Update failed: {error}",
};

function t(key, vars) {
  let text = currentLang === "en-US" ? (EN[key] ?? key) : key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.replaceAll("{" + name + "}", String(value));
    }
  }
  return text;
}

function applyStaticLanguage() {
  document.documentElement.lang = currentLang;
  document.querySelectorAll("[data-i18n]").forEach((node) => {
    const text = t(node.dataset.i18n);
    if (node.textContent !== text) node.textContent = text;
  });
  document.querySelectorAll("[data-i18n-title]").forEach((node) => {
    const title = t(node.dataset.i18nTitle);
    if (node.title !== title) node.title = title;
  });
  document.querySelectorAll("[data-i18n-aria]").forEach((node) => {
    const label = t(node.dataset.i18nAria);
    if (node.getAttribute("aria-label") !== label) node.setAttribute("aria-label", label);
  });
  updateLanguageControl();
  refreshUpdateTexts();
}

function updateLanguageControl() {
  const value = $("langValue");
  if (value) value.textContent = currentLang === "en-US" ? "English" : "简体中文";
  document.querySelectorAll(".lang-option").forEach((option) => {
    const selected = option.dataset.value === currentLang;
    option.classList.toggle("selected", selected);
    option.setAttribute("aria-selected", selected ? "true" : "false");
  });
}

function closeLanguageMenu() {
  const menu = $("langMenu");
  const trigger = $("langTrigger");
  if (menu) menu.hidden = true;
  if (trigger) trigger.setAttribute("aria-expanded", "false");
}

const INITIAL_STATE = {
  view: "dashboard",
  peers: [],
  discovering: false,
  discoverError: "",
  selectedPeer: null,
  code: "",
  connecting: false,
  codeError: "",
  connectedPeer: null,
  mode: "two_way",
  direction: "local_to_remote",
  localPath: "",
  remoteListing: null,
  remoteLoading: false,
  remoteError: "",
  remotePath: "",
  creating: false,
  createError: "",
  targetCode: "",
  targetInfo: null,
  targetStatus: null,
};

let state = { ...INITIAL_STATE };
let lastDashboard = null;

const WIZARD_TITLES = {
  target: "进入连接模式",
  discover: "添加目标端",
  code: "输入校验码",
  mode: "同步方式",
  local: "本地目录",
  remote: "目标端目录",
  confirm: "确认同步项",
};

const STATUS_LABELS = {
  closed: "已关闭",
  disabled: "已停用",
  disconnected: "未连接",
  syncing: "同步中",
  synced: "已同步",
  error: "同步异常",
};

function toast(message) {
  const el = $("toast");
  el.textContent = message;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, 2400);
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function button(text, className, onClick) {
  const btn = el("button", className, text);
  btn.addEventListener("click", onClick);
  return btn;
}

function clear(node) {
  node.replaceChildren();
}

function folderIcon() {
  const span = el("span", "dir-icon");
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z");
  svg.appendChild(path);
  span.appendChild(svg);
  return span;
}

function arrowIcon() {
  const span = el("span", "peer-arrow", "›");
  return span;
}

function modeLabel(item) {
  if (item.mode === "two_way") return t("双向");
  if (item.mode === "mirror") {
    return t(item.direction === "remote_to_local" ? "镜像 · 目标端到本机" : "镜像 · 本机到目标端");
  }
  return item.mode;
}

function modeDescription() {
  if (state.mode === "mirror") {
    return t(state.direction === "remote_to_local" ? "目标端 → 本机" : "本机 → 目标端");
  }
  return t("双向");
}

function updateItemCard(card, item) {
  card._item = item;
  card.dataset.id = item.id;
  card.querySelector(".item-peer").textContent = item.peer_name || t("未命名设备");
  const statusEl = card.querySelector(".item-status");
  const statusClass = item.status_code || (item.enabled ? "" : "off");
  statusEl.className = "item-status" + (statusClass ? " " + statusClass : "");
  const statusText = STATUS_LABELS[item.status_code] ? t(STATUS_LABELS[item.status_code]) : item.status;
  statusEl.textContent = statusText;
  statusEl.title = item.status_message || statusText;
  card.querySelector(".item-local").textContent = t("本机：") + item.local_path;
  card.querySelector(".item-remote").textContent = t("目标：") + item.remote_path;
  card.querySelector(".tag-mode").textContent = modeLabel(item);
  const disabledTag = card.querySelector(".tag-disabled");
  disabledTag.textContent = t("已停用");
  disabledTag.hidden = item.enabled || item.status_code === "closed";
  card.querySelector(".action-toggle").textContent = item.enabled ? t("暂停") : t("启用");
  card.querySelector(".action-delete").textContent = t("删除");
}

function createItemCard(item) {
  const card = el("div", "item new");
  card.addEventListener("animationend", () => card.classList.remove("new"), { once: true });

  const top = el("div", "item-top");
  top.append(el("div", "item-peer"), el("div", "item-status"));
  card.append(top);

  const path = el("div", "item-path");
  path.append(el("span", "item-local"), el("span", "item-remote"));
  card.append(path);

  const foot = el("div", "item-foot");
  foot.append(el("span", "tag tag-mode"), el("span", "tag tag-disabled", t("已停用")));
  const actions = el("div", "item-actions");
  actions.append(button(t("暂停"), "item-action action-toggle", (event) => {
    event.stopPropagation();
    if (card._item) toggleItem(card._item);
  }));
  actions.append(button(t("删除"), "item-action danger action-delete", (event) => {
    event.stopPropagation();
    if (card._item) askRemoveItem(card._item);
  }));
  foot.append(actions);
  card.append(foot);
  updateItemCard(card, item);
  return card;
}

function renderItems(items) {
  const list = $("itemList");
  if (!items.length) {
    let empty = list.querySelector(".empty");
    if (!empty) {
      clear(list);
      empty = el("div", "empty");
      empty.append(el("div", "empty-title"), el("div", "empty-desc"));
      list.append(empty);
    }
    empty.querySelector(".empty-title").textContent = t("还没有同步项");
    empty.querySelector(".empty-desc").textContent = t("点击右上角「添加同步项」，配对设备并选择要同步或镜像的目录。");
    return;
  }

  const existing = new Map();
  for (const card of list.querySelectorAll(".item")) {
    existing.set(card.dataset.id, card);
  }
  const keep = new Set(items.map((item) => item.id));
  for (const [id, card] of existing) {
    if (!keep.has(id)) card.remove();
  }
  const empty = list.querySelector(".empty");
  if (empty) empty.remove();

  // 只就地更新已有卡片，只有新增同步项才播放进入动画，避免状态变化时整页跳动
  let prev = null;
  for (const item of items) {
    const card = existing.get(item.id);
    if (card) {
      updateItemCard(card, item);
    } else {
      const created = createItemCard(item);
      const anchor = prev ? prev.nextElementSibling : list.firstElementChild;
      list.insertBefore(created, anchor);
      prev = created;
      continue;
    }
    // 只有卡片顺序与数据不一致时才移动 DOM，避免轮询刷新打断 hover 状态
    const expected = prev ? prev.nextElementSibling : list.firstElementChild;
    if (card !== expected) {
      list.insertBefore(card, expected);
    }
    prev = card;
  }
}

function applyDashboard(data) {
  lastDashboard = data;
  const nextLang = data.language === "en-US" ? "en-US" : "zh-CN";
  const langChanged = nextLang !== currentLang;
  currentLang = nextLang;
  applyStaticLanguage();
  $("appVersion").textContent = data.version || "";
  $("aboutVersion").textContent = data.version || "";
  $("deviceName").textContent = data.device_name || t("未命名设备");
  const metaSep = currentLang === "en-US" ? ": " : "：";
  $("localIp").textContent = "IP" + metaSep + (data.local_ip || "127.0.0.1");
  $("listenPort").textContent = t("端口") + metaSep + data.listen_port;
  updateAutostartSwitch(!!data.autostart);
  updateNotificationsSwitch(!!data.notifications);
  updateSyncSwitch(!!data.sync_enabled);
  renderItems(data.sync_items || []);
  if (langChanged && !$("wizard").hidden) renderWizard();
}

function updateAutostartSwitch(enabled) {
  const sw = $("autostartSwitch");
  if (!sw) return;
  sw.setAttribute("aria-checked", enabled ? "true" : "false");
  sw.dataset.enabled = enabled ? "1" : "0";
}

function updateNotificationsSwitch(enabled) {
  const sw = $("notificationsSwitch");
  if (!sw) return;
  sw.setAttribute("aria-checked", enabled ? "true" : "false");
  sw.dataset.enabled = enabled ? "1" : "0";
}

function updateSyncSwitch(enabled) {
  const sw = $("syncSwitch");
  if (!sw) return;
  sw.setAttribute("aria-checked", enabled ? "true" : "false");
  sw.dataset.enabled = enabled ? "1" : "0";
  const dot = $("syncDot");
  if (dot) dot.classList.toggle("on", enabled);
}

async function loadDashboard() {
  try {
    const data = await invoke("dashboard");
    applyDashboard(data);
  } catch (err) {
    $("deviceName").textContent = t("读取设备信息失败");
    toast(String(err));
  }
}

async function toggleItem(item) {
  try {
    const data = await invoke("set_sync_item_enabled", {
      itemId: item.id,
      enabled: !item.enabled,
    });
    applyDashboard(data);
    toast(t(item.enabled ? "同步项已暂停" : "同步项已启用"));
  } catch (err) {
    toast(String(err));
  }
}

/* ---------- 确认弹窗 ---------- */

let confirmAction = null;

function openConfirm(title, desc, okLabel, onOk) {
  $("confirmTitle").textContent = title;
  $("confirmDesc").textContent = desc;
  $("confirmOk").textContent = okLabel;
  confirmAction = onOk;
  $("confirm").hidden = false;
}

function closeConfirm() {
  $("confirm").hidden = true;
  confirmAction = null;
}

$("confirmCancel").addEventListener("click", closeConfirm);
$("confirm").addEventListener("click", (event) => {
  if (event.target === $("confirm")) closeConfirm();
});
$("confirmOk").addEventListener("click", async () => {
  const action = confirmAction;
  closeConfirm();
  if (action) await action();
});

function askRemoveItem(item) {
  openConfirm(
    t("删除同步项"),
    t("将从本机和「{name}」同时移除该同步项并清理同步状态；目标端离线时会在其上线后自动移除。不会删除两端目录中的文件。", {
      name: item.peer_name || t("目标端"),
    }),
    t("删除"),
    async () => {
      try {
        const data = await invoke("remove_sync_item", { itemId: item.id });
        applyDashboard(data);
        toast(t("同步项已删除"));
      } catch (err) {
        toast(String(err));
      }
    }
  );
}

/* ---------- 角色选择 ---------- */

$("addBtn").addEventListener("click", () => { $("sheet").hidden = false; });
$("sheetClose").addEventListener("click", () => { $("sheet").hidden = true; });
$("sheet").addEventListener("click", (event) => {
  if (event.target === $("sheet")) $("sheet").hidden = true;
});

$("roleConnect").addEventListener("click", () => {
  $("sheet").hidden = true;
  state = { ...INITIAL_STATE, view: "discover", discovering: true };
  showWizard();
  runDiscovery();
});

$("roleTarget").addEventListener("click", async () => {
  $("sheet").hidden = true;
  try {
    const info = await invoke("start_connection_mode");
    state = { ...INITIAL_STATE, view: "target", targetCode: info.code, targetInfo: info };
    showWizard();
    startTargetPolling();
  } catch (err) {
    toast(String(err));
  }
});

/* ---------- 向导框架 ---------- */

function showWizard() {
  $("wizard").hidden = false;
  renderWizard();
}

function stopPolling() {
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function closeWizard(skipCleanup) {
  const previousView = state.view;
  stopPolling();
  $("wizard").hidden = true;
  lastWizardView = null;
  state = { ...INITIAL_STATE };
  if (!skipCleanup) {
    if (previousView === "target") {
      invoke("stop_connection_mode").catch(() => {}).finally(() => loadDashboard());
    } else if (previousView !== "dashboard") {
      invoke("cancel_pending").catch(() => {});
    }
  }
}

$("wizardClose").addEventListener("click", () => closeWizard(false));

$("wizardBack").addEventListener("click", () => {
  switch (state.view) {
    case "code":
      state.selectedPeer = null;
      state.code = "";
      state.codeError = "";
      state.view = "discover";
      state.discovering = true;
      showWizard();
      runDiscovery();
      break;
    case "mode":
      state.view = "code";
      renderWizard();
      break;
    case "local":
      state.view = "mode";
      renderWizard();
      break;
    case "remote":
      state.view = "local";
      renderWizard();
      break;
    case "confirm":
      state.view = "remote";
      renderWizard();
      break;
    default:
      break;
  }
});

let lastWizardView = null;

function renderWizard() {
  const view = state.view;
  const viewChanged = lastWizardView !== view;
  lastWizardView = view;
  $("wizardTitle").textContent = t(WIZARD_TITLES[view] || "添加同步项");
  $("wizardBack").hidden = !["code", "mode", "local", "remote", "confirm"].includes(view);
  const body = $("wizardBody");
  const foot = $("wizardFoot");
  clear(body);
  clear(foot);
  foot.classList.toggle("target-foot", view === "target");
  switch (view) {
    case "target": renderTarget(body, foot); break;
    case "discover": renderDiscover(body, foot); break;
    case "code": renderCode(body, foot); break;
    case "mode": renderMode(body, foot); break;
    case "local": renderLocal(body, foot); break;
    case "remote": renderRemote(body, foot); break;
    case "confirm": renderConfirm(body, foot); break;
    default: break;
  }
  body.classList.remove("step-enter", "content-refresh");
  foot.classList.remove("step-enter");
  if (viewChanged) {
    void body.offsetWidth;
    body.classList.add("step-enter");
    foot.classList.add("step-enter");
  } else {
    void body.offsetWidth;
    body.classList.add("content-refresh");
  }
}

/* ---------- 目标端：进入连接模式 ---------- */

function renderTarget(body, foot) {
  body.append(el("p", "step-desc", t("请让另一台电脑选择「添加目标端」，搜索到本机后输入下面的 4 位校验码。")));
  body.append(el("div", "big-code", state.targetCode || "----"));

  const status = el("div", "target-status");
  status.id = "targetStatus";
  status.append(el("span", "status-dot"));
  status.append(el("span", "", ""));
  body.append(status);

  const hint = el("p", "step-hint", t("校验码仅在本次连接模式期间有效，关闭后立即失效。"));
  body.append(hint);

  const info = state.targetInfo;
  if (info) {
    body.append(el("div", "path-box", t("本机：{name}\n端口：{port}", {
      name: info.device_name,
      port: info.tcp_port,
    })));
  }

  foot.append(button(t("结束连接模式"), "btn ghost target-end-btn", () => closeWizard(false)));
  updateTargetStatus();
}

function updateTargetStatus() {
  const statusEl = $("targetStatus");
  if (!statusEl) return;
  const status = state.targetStatus;
  const text = statusEl.querySelector("span:last-child");
  statusEl.classList.remove("connected");
  if (status && status.created_count > 0) {
    statusEl.classList.add("connected");
    text.textContent = t("同步项已写入，正在返回主界面…");
  } else if (status && status.paired_peer_name) {
    statusEl.classList.add("connected");
    text.textContent = t("已与「{name}」配对，等待对方完成配置…", { name: status.paired_peer_name });
  } else {
    text.textContent = t("等待连接端输入校验码…");
  }
}

function startTargetPolling() {
  stopPolling();
  const tick = async () => {
    if (state.view !== "target") return;
    try {
      const status = await invoke("connection_mode_status");
      if (!status.active) {
        closeWizard(true);
        loadDashboard();
        return;
      }
      state.targetStatus = status;
      updateTargetStatus();
      if (status.created_count > 0) {
        stopPolling();
        await invoke("stop_connection_mode").catch(() => {});
        closeWizard(true);
        await loadDashboard();
        toast(t("同步项已添加"));
        return;
      }
    } catch (err) {
      toast(String(err));
    }
  };
  tick();
  pollTimer = setInterval(tick, 1000);
}

/* ---------- 连接端：发现目标端 ---------- */

async function runDiscovery() {
  state.discovering = true;
  state.discoverError = "";
  state.peers = [];
  renderWizard();
  try {
    state.peers = await invoke("discover_peers");
  } catch (err) {
    state.discoverError = String(err);
  }
  state.discovering = false;
  if (state.view === "discover") renderWizard();
}

function renderDiscover(body, foot) {
  body.append(el("p", "step-desc", t("确保另一台电脑已选择「进入连接模式」，然后从下面的列表中选择它。")));

  if (state.discovering) {
    const row = el("div", "loading-row");
    row.append(el("span", "spinner"), el("span", "", t("正在搜索局域网内的设备…")));
    body.append(row);
    foot.append(button(t("搜索中…"), "btn ghost", () => {}));
    foot.firstChild.disabled = true;
    return;
  }
  if (state.discoverError) {
    body.append(el("div", "error-box", state.discoverError));
  }
  if (!state.peers.length) {
    const empty = el("div", "empty");
    empty.append(
      el("div", "empty-title", t("未找到设备")),
      el("div", "empty-desc", t("请确认两台电脑在同一局域网，且目标端已经进入连接模式。"))
    );
    body.append(empty);
  } else {
    const list = el("div", "peer-list");
    for (const peer of state.peers) {
      const card = el("button", "peer-card");
      const main = el("div", "peer-main");
      main.append(el("div", "peer-name", peer.name || t("未命名设备")));
      main.append(el("div", "peer-sub", peer.host + ":" + peer.port + " · " + t("指纹 {fp}…", { fp: peer.fingerprint.slice(0, 10) })));
      card.append(main, arrowIcon());
      card.addEventListener("click", () => {
        state.selectedPeer = peer;
        state.code = "";
        state.codeError = "";
        state.view = "code";
        renderWizard();
      });
      list.append(card);
    }
    body.append(list);
  }
  foot.append(button(t("重新搜索"), "btn primary", () => runDiscovery()));
}

/* ---------- 连接端：校验码 ---------- */

function renderCode(body, foot) {
  const peer = state.selectedPeer;
  if (!peer) {
    state.view = "discover";
    renderWizard();
    return;
  }
  body.append(el("p", "step-desc", t("正在连接「{name}」({host})。请输入目标端屏幕上显示的 4 位校验码。", {
    name: peer.name,
    host: peer.host,
  })));

  const boxes = [];
  const syncBoxState = () => {
    boxes.forEach((box) => box.classList.toggle("filled", !!box.value));
  };
  const pulseBox = (box) => {
    box.classList.remove("pop");
    void box.offsetWidth;
    box.classList.add("pop");
  };
  const updateCode = () => {
    state.code = boxes.map((box) => box.value).join("");
    syncBoxState();
    const submit = $("codeSubmit");
    if (submit) submit.disabled = state.code.length !== 4 || state.connecting;
    if (state.codeError) {
      state.codeError = "";
      const err = $("codeError");
      if (err) err.remove();
    }
  };
  const setFromDigits = (raw, startIndex) => {
    const digits = raw.replace(/\D/g, "").slice(0, 4);
    if (!digits) return;
    let values = boxes.map((box) => box.value);
    if (digits.length >= 4) {
      values = digits.split("");
    } else {
      for (let j = 0; j < digits.length && startIndex + j < 4; j += 1) {
        values[startIndex + j] = digits[j];
      }
    }
    boxes.forEach((box, index) => {
      box.value = values[index] || "";
      if (box.value) pulseBox(box);
    });
    updateCode();
    const nextEmpty = boxes.findIndex((box) => !box.value);
    boxes[nextEmpty >= 0 ? nextEmpty : 3].focus();
  };

  const wrap = el("div", "code-boxes");
  for (let index = 0; index < 4; index += 1) {
    const box = document.createElement("input");
    box.className = "code-box";
    box.type = "text";
    box.inputMode = "numeric";
    box.maxLength = 1;
    box.autocomplete = "off";
    box.value = state.code[index] || "";
    box.classList.toggle("filled", !!box.value);
    box.addEventListener("input", () => {
      const raw = box.value.replace(/\D/g, "");
      if (!raw) {
        box.value = "";
        updateCode();
        return;
      }
      if (raw.length > 1) {
        setFromDigits(raw, index);
        return;
      }
      box.value = raw;
      pulseBox(box);
      updateCode();
      if (index < 3) boxes[index + 1].focus();
    });
    box.addEventListener("keydown", (event) => {
      if (event.key === "Backspace") {
        event.preventDefault();
        if (box.value) {
          box.value = "";
          updateCode();
        } else if (index > 0) {
          boxes[index - 1].value = "";
          updateCode();
          boxes[index - 1].focus();
        }
      } else if (event.key === "ArrowLeft" && index > 0) {
        boxes[index - 1].focus();
      } else if (event.key === "ArrowRight" && index < 3) {
        boxes[index + 1].focus();
      } else if (event.key === "Enter" && state.code.length === 4 && !state.connecting) {
        connectPeer();
      }
    });
    box.addEventListener("paste", (event) => {
      event.preventDefault();
      const text = (event.clipboardData || window.clipboardData).getData("text") || "";
      setFromDigits(text, index);
    });
    box.addEventListener("focus", () => box.select());
    boxes.push(box);
    wrap.append(box);
  }
  body.append(wrap);

  if (state.codeError) {
    const err = el("div", "error-box", state.codeError);
    err.id = "codeError";
    body.append(err);
  }

  const submit = button(state.connecting ? t("连接中…") : t("连接"), "btn primary", () => connectPeer());
  submit.id = "codeSubmit";
  submit.disabled = state.code.length !== 4 || state.connecting;
  foot.append(submit);
  const firstEmpty = boxes.findIndex((box) => !box.value);
  setTimeout(() => {
    const target = boxes[firstEmpty >= 0 ? firstEmpty : 0];
    target.focus();
    target.select();
  }, 0);
}

async function connectPeer() {
  if (state.connecting || !state.selectedPeer || state.code.length !== 4) return;
  state.connecting = true;
  state.codeError = "";
  renderWizard();
  try {
    const peer = await invoke("connect_peer", {
      deviceId: state.selectedPeer.device_id,
      host: state.selectedPeer.host,
      port: state.selectedPeer.port,
      fingerprint: state.selectedPeer.fingerprint,
      code: state.code,
    });
    state.connectedPeer = peer;
    state.connecting = false;
    state.view = "mode";
    renderWizard();
  } catch (err) {
    state.connecting = false;
    state.codeError = String(err);
    renderWizard();
  }
}

/* ---------- 连接端：同步方式 ---------- */

function renderMode(body, foot) {
  body.append(el("p", "step-desc", t("选择两个目录之间的同步方式。")));

  const grid = el("div", "mode-grid");
  const cards = {};
  const makeCard = (value, title, desc) => {
    const card = el("button", "mode-card" + (state.mode === value ? " active" : ""));
    card.append(el("div", "mode-title", title), el("div", "mode-desc", desc));
    card.addEventListener("click", () => {
      if (state.mode === value) return;
      state.mode = value;
      update();
    });
    cards[value] = card;
    return card;
  };
  grid.append(
    makeCard("two_way", t("双向同步"), t("两边修改都会同步到另一边")),
    makeCard("mirror", t("镜像同步"), t("按指定方向单向同步"))
  );
  body.append(grid);

  const extra = el("div", "mode-extra");
  body.append(extra);

  const renderExtra = () => {
    clear(extra);
    if (state.mode !== "mirror") return;
    extra.append(el("p", "step-hint", t("镜像模式下，目标端多出的文件会被删除，请确认方向。")));
    const list = el("div", "direction-list");
    const rows = {};
    const makeDirection = (value, label) => {
      const row = el("button", "direction-row" + (state.direction === value ? " active" : ""));
      row.append(el("span", "", label));
      row.addEventListener("click", () => {
        if (state.direction === value) return;
        state.direction = value;
        Object.entries(rows).forEach(([key, node]) => node.classList.toggle("active", key === value));
      });
      rows[value] = row;
      return row;
    };
    list.append(
      makeDirection("local_to_remote", t("本机 → 目标端（本机为准）")),
      makeDirection("remote_to_local", t("目标端 → 本机（目标端为准）"))
    );
    extra.append(list);
  };

  const update = () => {
    Object.entries(cards).forEach(([key, node]) => node.classList.toggle("active", key === state.mode));
    renderExtra();
  };

  renderExtra();

  foot.append(button(t("下一步"), "btn primary", () => {
    state.view = "local";
    renderWizard();
  }));
}

/* ---------- 连接端：本地目录 ---------- */

function renderLocal(body, foot) {
  body.append(el("p", "step-desc", t("选择本机上要同步或镜像的文件夹。")));

  const pathBox = el("div", "path-box" + (state.localPath ? "" : " placeholder"), state.localPath || t("尚未选择目录"));
  body.append(pathBox);

  const actions = el("div", "path-actions");
  actions.append(button(state.localPath ? t("重新选择文件夹") : t("选择文件夹"), "btn ghost", async () => {
    try {
      const path = await invoke("pick_folder");
      if (path) {
        state.localPath = path;
        renderWizard();
      }
    } catch (err) {
      toast(String(err));
    }
  }));
  body.append(actions);

  foot.append(button(t("上一步"), "btn ghost", () => {
    state.view = "mode";
    renderWizard();
  }));
  const next = button(t("下一步"), "btn primary", () => {
    state.view = "remote";
    renderWizard();
    loadRemote("");
  });
  next.disabled = !state.localPath;
  foot.append(next);
}

/* ---------- 连接端：目标端目录 ---------- */

async function loadRemote(path) {
  state.remoteLoading = true;
  state.remoteError = "";
  state.remoteListing = null;
  renderWizard();
  try {
    state.remoteListing = await invoke("browse_remote", { path });
    state.remotePath = state.remoteListing.path;
  } catch (err) {
    state.remoteError = String(err);
  }
  state.remoteLoading = false;
  if (state.view === "remote") renderWizard();
}

function joinRemotePath(base, name) {
  if (!base) return name;
  const sep = base.includes("\\") ? "\\" : "/";
  return base.endsWith("\\") || base.endsWith("/") ? base + name : base + sep + name;
}

function renderRemote(body, foot) {
  body.append(el("p", "step-desc", t("浏览目标端目录，选择要同步的目标文件夹。")));

  if (state.remoteLoading) {
    const row = el("div", "loading-row");
    row.append(el("span", "spinner"), el("span", "", t("正在读取目标端目录…")));
    body.append(row);
    foot.append(button(t("上一步"), "btn ghost", () => {
      state.view = "local";
      renderWizard();
    }));
    const next = button(t("选择当前目录"), "btn primary", () => {});
    next.disabled = true;
    foot.append(next);
    return;
  }

  if (state.remoteError) {
    body.append(el("div", "error-box", state.remoteError));
    const retry = el("div", "path-actions");
    retry.append(button(t("重试"), "btn ghost", () => loadRemote(state.remotePath || "")));
    body.append(retry);
    foot.append(button(t("上一步"), "btn ghost", () => {
      state.view = "local";
      renderWizard();
    }));
    const next = button(t("选择当前目录"), "btn primary", () => {});
    next.disabled = true;
    foot.append(next);
    return;
  }

  const listing = state.remoteListing;
  if (!listing) return;

  body.append(el("div", "path-box", listing.path));

  const nav = el("div", "path-actions");
  if (listing.parent) {
    nav.append(button(t("上一级"), "btn ghost", () => loadRemote(listing.parent)));
  }
  body.append(nav);

  const list = el("div", "dir-list");
  if (!listing.dirs.length) {
    list.append(el("p", "step-hint", t("此目录下没有子文件夹。")));
  }
  for (const name of listing.dirs) {
    const row = el("button", "dir-row");
    row.append(folderIcon(), el("span", "dir-name", name), arrowIcon());
    row.addEventListener("click", () => loadRemote(joinRemotePath(listing.path, name)));
    list.append(row);
  }
  body.append(list);

  if (listing.files.length) {
    body.append(el("p", "step-hint", t("此目录下另有 {n} 个文件；同步项只选择文件夹。", { n: listing.files.length })));
  }

  foot.append(button(t("上一步"), "btn ghost", () => {
    state.view = "local";
    renderWizard();
  }));
  foot.append(button(t("选择当前目录"), "btn primary", () => {
    state.remotePath = listing.path;
    state.createError = "";
    state.view = "confirm";
    renderWizard();
  }));
}

/* ---------- 连接端：确认 ---------- */

function renderConfirm(body, foot) {
  body.append(el("p", "step-desc", t("确认无误后点击完成，两端会同时写入同步项。")));

  const summary = el("div", "summary");
  const addRow = (label, value) => {
    const row = el("div", "summary-row");
    row.append(el("div", "summary-label", label), el("div", "summary-value", value));
    summary.append(row);
  };
  addRow(t("目标端"), state.connectedPeer ? state.connectedPeer.name : t("未知设备"));
  addRow(t("同步方式"), modeDescription());
  addRow(t("本地目录"), state.localPath);
  addRow(t("目标端目录"), state.remotePath);
  body.append(summary);

  if (state.createError) {
    body.append(el("div", "error-box", state.createError));
  }

  foot.append(button(t("上一步"), "btn ghost", () => {
    state.view = "remote";
    renderWizard();
  }));
  const finish = button(state.creating ? t("正在写入…") : t("完成"), "btn primary", () => createItem());
  finish.disabled = state.creating;
  foot.append(finish);
}

async function createItem() {
  if (state.creating) return;
  state.creating = true;
  state.createError = "";
  renderWizard();
  try {
    await invoke("create_sync_item", {
      localPath: state.localPath,
      remotePath: state.remotePath,
      mode: state.mode,
      direction: state.mode === "mirror" ? state.direction : null,
    });
    closeWizard(true);
    await loadDashboard();
    toast(t("同步项已添加"));
  } catch (err) {
    state.creating = false;
    state.createError = String(err);
    renderWizard();
  }
}

/* ---------- 全局按钮 ---------- */

$("closeBtn").addEventListener("click", () => invoke("hide_flyout"));
$("openLogs").addEventListener("click", () => {
  invoke("open_logs_dir").catch((err) => toast(String(err)));
});
const updateState = {
  view: "about", // about | update
  phase: "idle", // idle | downloading | verifying | launching | failed
  info: null,
  lastPercent: null,
  lastError: "",
};

function setUpdateBar(percent, indeterminate) {
  const bar = $("updateBar");
  const fill = $("updateFill");
  bar.hidden = false;
  bar.classList.toggle("indeterminate", !!indeterminate);
  fill.style.width = indeterminate ? "" : `${Math.max(0, Math.min(100, percent ?? 0))}%`;
}

function hideUpdateBar() {
  const bar = $("updateBar");
  bar.hidden = true;
  bar.classList.remove("indeterminate");
}

function setUpdateStatus(text, isError) {
  const node = $("updateStatus");
  node.textContent = text;
  node.classList.toggle("error", !!isError);
}

function renderUpdateLog() {
  const log = $("updateLog");
  clear(log);
  const items = updateState.info?.changelog || [];
  if (!items.length) {
    log.append(el("div", "update-log-empty", t("暂无更新说明")));
    return;
  }
  for (const item of items) {
    log.append(el("div", "update-log-item", item));
  }
}

function refreshUpdateControls() {
  const dlBtn = $("updateDownload");
  const cancelBtn = $("updateCancel");
  if (!dlBtn || !cancelBtn) return;
  const phase = updateState.phase;
  const busy = phase === "downloading" || phase === "verifying" || phase === "launching";
  dlBtn.disabled = busy;
  dlBtn.textContent = phase === "failed" ? t("重试") : t("更新");
  cancelBtn.disabled = phase === "launching";
  cancelBtn.textContent = t("取消");
  if (phase === "downloading") {
    if (updateState.lastPercent != null) {
      setUpdateBar(updateState.lastPercent, false);
      setUpdateStatus(t("正在下载… {percent}%", { percent: updateState.lastPercent }), false);
    } else {
      setUpdateBar(0, true);
      setUpdateStatus(t("正在下载…"), false);
    }
  } else if (phase === "verifying") {
    setUpdateBar(100, false);
    setUpdateStatus(t("正在校验安装包…"), false);
  } else if (phase === "launching") {
    setUpdateBar(100, false);
    setUpdateStatus(t("校验通过，即将退出并安装更新"), false);
  } else if (phase === "failed") {
    hideUpdateBar();
    setUpdateStatus(t("更新失败：{error}", { error: updateState.lastError }), true);
  } else {
    hideUpdateBar();
    setUpdateStatus("", false);
  }
}

function refreshUpdateTexts() {
  const inUpdate = updateState.view === "update";
  $("aboutTitle").textContent = t(inUpdate ? "软件更新" : "关于");
  if (!inUpdate || !updateState.info) return;
  $("updateTitle").textContent = t("发现新版本 {version}", { version: updateState.info.version });
  $("updateCurrent").textContent = t("当前版本 {version}", { version: updateState.info.current_version });
  renderUpdateLog();
  refreshUpdateControls();
}

function showAboutBody() {
  updateState.view = "about";
  $("updateBody").hidden = true;
  $("aboutBody").hidden = false;
  $("aboutTitle").textContent = t("关于");
}

function showUpdateView(data) {
  updateState.view = "update";
  updateState.phase = "idle";
  updateState.info = data;
  updateState.lastPercent = null;
  updateState.lastError = "";
  $("aboutBody").hidden = true;
  $("updateBody").hidden = false;
  refreshUpdateTexts();
}

function backFromUpdate() {
  if (updateState.phase === "downloading" || updateState.phase === "verifying") {
    invoke("cancel_update").catch(() => {});
  }
  updateState.phase = "idle";
  updateState.info = null;
  updateState.lastPercent = null;
  updateState.lastError = "";
  hideUpdateBar();
  setUpdateStatus("", false);
  showAboutBody();
}

async function startDownload() {
  if (!updateState.info) return;
  if (["downloading", "verifying", "launching"].includes(updateState.phase)) return;
  updateState.phase = "downloading";
  updateState.lastPercent = null;
  updateState.lastError = "";
  refreshUpdateControls();
  try {
    await invoke("download_update", { language: currentLang });
    if (updateState.view !== "update" || updateState.phase === "idle" || updateState.phase === "failed") return;
    updateState.phase = "launching";
    refreshUpdateControls();
    await invoke("install_update");
  } catch (err) {
    if (updateState.view !== "update" || updateState.phase === "idle") return;
    updateState.phase = "failed";
    updateState.lastError = String(err);
    refreshUpdateControls();
  }
}

function openAbout() {
  const view = $("aboutView");
  if (lastDashboard) $("aboutVersion").textContent = lastDashboard.version || "";
  showAboutBody();
  view.hidden = false;
  requestAnimationFrame(() => view.classList.add("open"));
}

function closeAbout() {
  if (updateState.view === "update") {
    if (updateState.phase === "downloading" || updateState.phase === "verifying") {
      invoke("cancel_update").catch(() => {});
    }
    updateState.phase = "idle";
    updateState.info = null;
    updateState.lastPercent = null;
    updateState.lastError = "";
    showAboutBody();
  }
  const view = $("aboutView");
  view.classList.remove("open");
  setTimeout(() => {
    if (!view.classList.contains("open")) view.hidden = true;
  }, 230);
}

window.__TAURI__.event.listen("update-progress", (event) => {
  if (updateState.view !== "update") return;
  if (updateState.phase !== "downloading" && updateState.phase !== "verifying") return;
  const payload = event.payload || {};
  if (payload.phase === "verifying") {
    updateState.phase = "verifying";
    refreshUpdateControls();
    return;
  }
  if (payload.phase === "downloading") {
    updateState.phase = "downloading";
    updateState.lastPercent = payload.percent != null ? payload.percent : null;
    refreshUpdateControls();
  }
});

window.__TAURI__.event.listen("open-settings", () => {
  if (!$("aboutView").hidden) closeAbout();
  openSettings();
});

$("openAbout").addEventListener("click", openAbout);
$("aboutBack").addEventListener("click", () => {
  if (updateState.view === "update") backFromUpdate();
  else closeAbout();
});
$("aboutClose").addEventListener("click", closeAbout);
$("aboutCheckUpdate").addEventListener("click", async () => {
  const btn = $("aboutCheckUpdate");
  if (btn.disabled) return;
  btn.disabled = true;
  btn.textContent = t("检查中…");
  try {
    const data = await invoke("check_update");
    if (data.available) {
      showUpdateView(data);
    } else {
      toast(t("已是最新版本"));
    }
  } catch (err) {
    toast(String(err));
  } finally {
    btn.disabled = false;
    btn.textContent = t("检查更新");
  }
});
$("updateCancel").addEventListener("click", backFromUpdate);
$("updateDownload").addEventListener("click", startDownload);
document.querySelectorAll(".about-link[data-url]").forEach((link) => {
  link.addEventListener("click", () => {
    invoke("open_url", { url: link.dataset.url }).catch((err) => toast(String(err)));
  });
});

function openSettings() {
  const view = $("settingsView");
  closeLanguageMenu();
  if (lastDashboard) {
    updateAutostartSwitch(!!lastDashboard.autostart);
    updateNotificationsSwitch(!!lastDashboard.notifications);
  }
  view.hidden = false;
  requestAnimationFrame(() => view.classList.add("open"));
}

function closeSettings() {
  const view = $("settingsView");
  closeLanguageMenu();
  view.classList.remove("open");
  setTimeout(() => {
    if (!view.classList.contains("open")) view.hidden = true;
  }, 230);
}

$("openSettings").addEventListener("click", openSettings);
$("settingsBack").addEventListener("click", closeSettings);
$("autostartSwitch").addEventListener("click", async () => {
  const sw = $("autostartSwitch");
  const enabled = sw.dataset.enabled !== "1";
  try {
    const data = await invoke("set_autostart", { enabled });
    applyDashboard(data);
    toast(t(enabled ? "已开启开机自启" : "已关闭开机自启"));
  } catch (err) {
    toast(String(err));
  }
});
$("notificationsSwitch").addEventListener("click", async () => {
  const sw = $("notificationsSwitch");
  const enabled = sw.dataset.enabled !== "1";
  try {
    const data = await invoke("set_notifications", { enabled });
    applyDashboard(data);
    toast(t(enabled ? "已开启系统通知" : "已关闭系统通知"));
  } catch (err) {
    toast(String(err));
  }
});
$("syncSwitch").addEventListener("click", async () => {
  const sw = $("syncSwitch");
  const enabled = sw.dataset.enabled !== "1";
  try {
    const data = await invoke("set_sync_enabled", { enabled });
    applyDashboard(data);
    toast(t(enabled ? "已开启同步" : "已关闭同步"));
  } catch (err) {
    toast(String(err));
  }
});
$("langTrigger").addEventListener("click", (event) => {
  event.stopPropagation();
  const menu = $("langMenu");
  const open = menu.hidden;
  menu.hidden = !open;
  $("langTrigger").setAttribute("aria-expanded", open ? "true" : "false");
});
$("langMenu").addEventListener("click", async (event) => {
  const option = event.target.closest(".lang-option");
  if (!option) return;
  const language = option.dataset.value;
  closeLanguageMenu();
  if (language === currentLang) return;
  try {
    const data = await invoke("set_language", { language });
    applyDashboard(data);
    toast(t("语言已切换"));
  } catch (err) {
    toast(String(err));
  }
});
document.addEventListener("click", (event) => {
  if (!event.target.closest("#langDropdown")) closeLanguageMenu();
});

loadDashboard();
setInterval(() => {
  if (state.view === "dashboard" && $("wizard").hidden && $("sheet").hidden && $("confirm").hidden) {
    loadDashboard();
  }
}, 2000);
