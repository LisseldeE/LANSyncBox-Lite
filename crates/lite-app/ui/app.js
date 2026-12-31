// LANSyncBox Lite 浮窗交互脚本
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

const $ = (id) => document.getElementById(id);
let toastTimer = null;
let pollTimer = null;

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

const WIZARD_TITLES = {
  target: "进入连接模式",
  discover: "添加目标端",
  code: "输入校验码",
  mode: "同步方式",
  local: "本地目录",
  remote: "目标端目录",
  confirm: "确认同步项",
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
  if (item.mode === "two_way") return "双向";
  if (item.mode === "mirror") {
    return item.direction === "remote_to_local" ? "镜像 · 目标端到本机" : "镜像 · 本机到目标端";
  }
  return item.mode;
}

function modeDescription() {
  if (state.mode === "mirror") {
    return state.direction === "remote_to_local" ? "目标端 → 本机" : "本机 → 目标端";
  }
  return "双向";
}

function renderItems(items) {
  const list = $("itemList");
  clear(list);
  if (!items.length) {
    const empty = el("div", "empty");
    empty.append(
      el("div", "empty-title", "还没有同步项"),
      el("div", "empty-desc", "点击右上角「添加同步项」，配对设备并选择要同步或镜像的目录。")
    );
    list.append(empty);
    return;
  }
  for (const item of items) {
    const card = el("div", "item");
    const top = el("div", "item-top");
    top.append(el("div", "item-peer", item.peer_name || "未命名设备"));
    const statusClass = item.status_code || (item.enabled ? "" : "off");
    const statusEl = el("div", "item-status" + (statusClass ? " " + statusClass : ""), item.status);
    statusEl.title = item.status_message || item.status;
    top.append(statusEl);
    card.append(top);

    const path = el("div", "item-path");
    path.append(el("span", "", "本机：" + item.local_path));
    path.append(el("span", "", "目标：" + item.remote_path));
    card.append(path);

    const foot = el("div", "item-foot");
    foot.append(el("span", "tag", modeLabel(item)));
    if (!item.enabled) foot.append(el("span", "tag", "已停用"));
    const actions = el("div", "item-actions");
    actions.append(button(item.enabled ? "暂停" : "启用", "item-action", (event) => {
      event.stopPropagation();
      toggleItem(item);
    }));
    actions.append(button("删除", "item-action danger", (event) => {
      event.stopPropagation();
      askRemoveItem(item);
    }));
    foot.append(actions);
    card.append(foot);
    list.append(card);
  }
}

function applyDashboard(data) {
  $("appVersion").textContent = "Lite " + (data.version || "");
  $("deviceName").textContent = data.device_name || "未命名设备";
  $("listenPort").textContent = "端口 " + data.listen_port;
  const fp = data.fingerprint || "";
  $("fingerprint").textContent = "指纹 " + fp.slice(0, 12) + "…";
  $("fingerprint").title = fp;
  const autoBtn = $("autostartBtn");
  autoBtn.textContent = "自启：" + (data.autostart ? "开" : "关");
  autoBtn.dataset.enabled = data.autostart ? "1" : "0";
  renderItems(data.sync_items || []);
}

async function loadDashboard() {
  try {
    const data = await invoke("dashboard");
    applyDashboard(data);
  } catch (err) {
    $("deviceName").textContent = "读取设备信息失败";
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
    toast(item.enabled ? "同步项已暂停" : "同步项已启用");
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
    "删除同步项",
    "将从本机移除「" + (item.peer_name || "目标端") + "」的同步项，并清理本地同步状态；不会删除两端目录中的文件。",
    "删除",
    async () => {
      try {
        const data = await invoke("remove_sync_item", { itemId: item.id });
        applyDashboard(data);
        toast("同步项已删除");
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

function renderWizard() {
  const view = state.view;
  $("wizardTitle").textContent = WIZARD_TITLES[view] || "添加同步项";
  $("wizardBack").hidden = !["code", "local", "remote", "confirm"].includes(view);
  const body = $("wizardBody");
  const foot = $("wizardFoot");
  clear(body);
  clear(foot);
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
}

/* ---------- 目标端：进入连接模式 ---------- */

function renderTarget(body, foot) {
  body.append(el("p", "step-desc", "请让另一台电脑选择「添加目标端」，搜索到本机后输入下面的 4 位校验码。"));
  body.append(el("div", "big-code", state.targetCode || "----"));

  const status = el("div", "target-status");
  status.id = "targetStatus";
  status.append(el("span", "status-dot"));
  status.append(el("span", "", ""));
  body.append(status);

  const hint = el("p", "step-hint", "校验码仅在本次连接模式期间有效，关闭后立即失效。");
  body.append(hint);

  const info = state.targetInfo;
  if (info) {
    body.append(el("div", "path-box", "本机：" + info.device_name + "\n端口：" + info.tcp_port));
  }

  foot.append(button("结束连接模式", "btn ghost", () => closeWizard(false)));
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
    text.textContent = "已添加 " + status.created_count + " 个同步项，可以结束连接模式";
  } else if (status && status.paired_peer_name) {
    statusEl.classList.add("connected");
    text.textContent = "已与「" + status.paired_peer_name + "」配对，等待对方完成配置…";
  } else {
    text.textContent = "等待连接端输入校验码…";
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
      const body = $("wizardBody");
      let success = body.querySelector(".success-box");
      if (status.created_count > 0) {
        if (!success) {
          success = el("div", "success-box", "");
          body.append(success);
        }
        success.textContent = "同步项已写入目标端，等待连接端完成向导即可。";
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
  body.append(el("p", "step-desc", "确保另一台电脑已选择「进入连接模式」，然后从下面的列表中选择它。"));

  if (state.discovering) {
    const row = el("div", "loading-row");
    row.append(el("span", "spinner"), el("span", "", "正在搜索局域网内的设备…"));
    body.append(row);
    foot.append(button("搜索中…", "btn ghost", () => {}));
    foot.firstChild.disabled = true;
    return;
  }
  if (state.discoverError) {
    body.append(el("div", "error-box", state.discoverError));
  }
  if (!state.peers.length) {
    const empty = el("div", "empty");
    empty.append(
      el("div", "empty-title", "未找到设备"),
      el("div", "empty-desc", "请确认两台电脑在同一局域网，且目标端已经进入连接模式。")
    );
    body.append(empty);
  } else {
    const list = el("div", "peer-list");
    for (const peer of state.peers) {
      const card = el("button", "peer-card");
      const main = el("div", "peer-main");
      main.append(el("div", "peer-name", peer.name || "未命名设备"));
      main.append(el("div", "peer-sub", peer.host + ":" + peer.port + " · 指纹 " + peer.fingerprint.slice(0, 10) + "…"));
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
  foot.append(button("重新搜索", "btn primary", () => runDiscovery()));
}

/* ---------- 连接端：校验码 ---------- */

function renderCode(body, foot) {
  const peer = state.selectedPeer;
  if (!peer) {
    state.view = "discover";
    renderWizard();
    return;
  }
  body.append(el("p", "step-desc", "正在连接「" + peer.name + "」(" + peer.host + ")。请输入目标端屏幕上显示的 4 位校验码。"));

  const input = el("input", "code-input");
  input.id = "codeInput";
  input.type = "text";
  input.inputMode = "numeric";
  input.maxLength = 4;
  input.autocomplete = "off";
  input.placeholder = "0000";
  input.value = state.code;
  input.addEventListener("input", () => {
    state.code = input.value.replace(/\D/g, "").slice(0, 4);
    input.value = state.code;
    const submit = $("codeSubmit");
    if (submit) submit.disabled = state.code.length !== 4 || state.connecting;
    if (state.codeError) {
      state.codeError = "";
      const err = $("codeError");
      if (err) err.remove();
    }
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && state.code.length === 4 && !state.connecting) connectPeer();
  });
  body.append(input);

  if (state.codeError) {
    body.append(el("div", "error-box", state.codeError));
  }

  const submit = button(state.connecting ? "连接中…" : "连接", "btn primary", () => connectPeer());
  submit.id = "codeSubmit";
  submit.disabled = state.code.length !== 4 || state.connecting;
  foot.append(submit);
  setTimeout(() => input.focus(), 0);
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
  body.append(el("p", "step-desc", "选择两个目录之间的同步方式。"));

  const grid = el("div", "mode-grid");
  const makeCard = (value, title, desc) => {
    const card = el("button", "mode-card" + (state.mode === value ? " active" : ""));
    card.append(el("div", "mode-title", title), el("div", "mode-desc", desc));
    card.addEventListener("click", () => {
      state.mode = value;
      renderWizard();
    });
    return card;
  };
  grid.append(
    makeCard("two_way", "双向同步", "两边修改都会同步到另一边"),
    makeCard("mirror", "镜像同步", "按指定方向单向同步")
  );
  body.append(grid);

  if (state.mode === "mirror") {
    body.append(el("p", "step-hint", "镜像模式下，目标端多出的文件会被删除，请确认方向。"));
    const list = el("div", "direction-list");
    const makeDirection = (value, label) => {
      const row = el("button", "direction-row" + (state.direction === value ? " active" : ""));
      row.append(el("span", "", label));
      row.addEventListener("click", () => {
        state.direction = value;
        renderWizard();
      });
      return row;
    };
    list.append(
      makeDirection("local_to_remote", "本机 → 目标端（本机为准）"),
      makeDirection("remote_to_local", "目标端 → 本机（目标端为准）")
    );
    body.append(list);
  }

  foot.append(button("下一步", "btn primary", () => {
    state.view = "local";
    renderWizard();
  }));
}

/* ---------- 连接端：本地目录 ---------- */

function renderLocal(body, foot) {
  body.append(el("p", "step-desc", "选择本机上要同步或镜像的文件夹。"));

  const pathBox = el("div", "path-box" + (state.localPath ? "" : " placeholder"), state.localPath || "尚未选择目录");
  body.append(pathBox);

  const actions = el("div", "path-actions");
  actions.append(button(state.localPath ? "重新选择文件夹" : "选择文件夹", "btn ghost", async () => {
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

  foot.append(button("上一步", "btn ghost", () => {
    state.view = "mode";
    renderWizard();
  }));
  const next = button("下一步", "btn primary", () => {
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
  body.append(el("p", "step-desc", "浏览目标端目录，选择要同步的目标文件夹。"));

  if (state.remoteLoading) {
    const row = el("div", "loading-row");
    row.append(el("span", "spinner"), el("span", "", "正在读取目标端目录…"));
    body.append(row);
    foot.append(button("上一步", "btn ghost", () => {
      state.view = "local";
      renderWizard();
    }));
    const next = button("选择当前目录", "btn primary", () => {});
    next.disabled = true;
    foot.append(next);
    return;
  }

  if (state.remoteError) {
    body.append(el("div", "error-box", state.remoteError));
    const retry = el("div", "path-actions");
    retry.append(button("重试", "btn ghost", () => loadRemote(state.remotePath || "")));
    body.append(retry);
    foot.append(button("上一步", "btn ghost", () => {
      state.view = "local";
      renderWizard();
    }));
    const next = button("选择当前目录", "btn primary", () => {});
    next.disabled = true;
    foot.append(next);
    return;
  }

  const listing = state.remoteListing;
  if (!listing) return;

  body.append(el("div", "path-box", listing.path));

  const nav = el("div", "path-actions");
  if (listing.parent) {
    nav.append(button("上一级", "btn ghost", () => loadRemote(listing.parent)));
  }
  body.append(nav);

  const list = el("div", "dir-list");
  if (!listing.dirs.length) {
    list.append(el("p", "step-hint", "此目录下没有子文件夹。"));
  }
  for (const name of listing.dirs) {
    const row = el("button", "dir-row");
    row.append(folderIcon(), el("span", "dir-name", name), arrowIcon());
    row.addEventListener("click", () => loadRemote(joinRemotePath(listing.path, name)));
    list.append(row);
  }
  body.append(list);

  if (listing.files.length) {
    body.append(el("p", "step-hint", "此目录下另有 " + listing.files.length + " 个文件；同步项只选择文件夹。"));
  }

  foot.append(button("上一步", "btn ghost", () => {
    state.view = "local";
    renderWizard();
  }));
  foot.append(button("选择当前目录", "btn primary", () => {
    state.remotePath = listing.path;
    state.createError = "";
    state.view = "confirm";
    renderWizard();
  }));
}

/* ---------- 连接端：确认 ---------- */

function renderConfirm(body, foot) {
  body.append(el("p", "step-desc", "确认无误后点击完成，两端会同时写入同步项。"));

  const summary = el("div", "summary");
  const addRow = (label, value) => {
    const row = el("div", "summary-row");
    row.append(el("div", "summary-label", label), el("div", "summary-value", value));
    summary.append(row);
  };
  addRow("目标端", state.connectedPeer ? state.connectedPeer.name : "未知设备");
  addRow("同步方式", modeDescription());
  addRow("本地目录", state.localPath);
  addRow("目标端目录", state.remotePath);
  body.append(summary);

  if (state.createError) {
    body.append(el("div", "error-box", state.createError));
  }

  foot.append(button("上一步", "btn ghost", () => {
    state.view = "remote";
    renderWizard();
  }));
  const finish = button(state.creating ? "正在写入…" : "完成", "btn primary", () => createItem());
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
    toast("同步项已添加");
  } catch (err) {
    state.creating = false;
    state.createError = String(err);
    renderWizard();
  }
}

/* ---------- 全局按钮 ---------- */

$("closeBtn").addEventListener("click", () => invoke("hide_flyout"));
$("openConfig").addEventListener("click", () => {
  invoke("open_config_dir").catch((err) => toast(String(err)));
});
$("openLogs").addEventListener("click", () => {
  invoke("open_logs_dir").catch((err) => toast(String(err)));
});
$("syncNow").addEventListener("click", async () => {
  try {
    await invoke("sync_now");
    toast("已触发同步");
    setTimeout(loadDashboard, 400);
  } catch (err) {
    toast(String(err));
  }
});
$("autostartBtn").addEventListener("click", async () => {
  const enabled = $("autostartBtn").dataset.enabled !== "1";
  try {
    const data = await invoke("set_autostart", { enabled });
    applyDashboard(data);
    toast(enabled ? "已开启开机自启" : "已关闭开机自启");
  } catch (err) {
    toast(String(err));
  }
});

loadDashboard();
setInterval(() => {
  if (state.view === "dashboard" && $("wizard").hidden && $("sheet").hidden && $("confirm").hidden) {
    loadDashboard();
  }
}, 2000);
