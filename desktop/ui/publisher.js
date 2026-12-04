"use strict";

const $ = (id) => document.getElementById(id);
const tauri = window.__TAURI__;
const batchSize = 90;
const fullDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const timeOfDay = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const weekday = new Intl.DateTimeFormat(undefined, { weekday: "long" });
const monthDay = new Intl.DateTimeFormat(undefined, { month: "long", day: "numeric" });
const monthDayYear = new Intl.DateTimeFormat(undefined, { month: "long", day: "numeric", year: "numeric" });
const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const zoomSteps = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const hoverVolume = 0.6;

const prefs = {
  hoverPlay: storageGet("wisp.hoverPlay") !== "0",
  hoverSound: storageGet("wisp.hoverSound") === "1",
  autoplay: storageGet("wisp.autoplay") !== "0",
  autoIcons: storageGet("wisp.autoIcons") !== "0",
  zoom: clampZoom(Number(storageGet("wisp.zoom") || 1)),
};

const state = {
  snapshot: null,
  icons: new Map(),
  iconsTried: new Set(),
  findingIcons: false,
  initialized: false,
  epoch: 0,
  refresh: 0,
  view: "recent",
  kind: "",
  game: "",
  limit: batchSize,
  visible: [],
  days: new Map(),
  selection: new Set(),
  anchor: null,
  focus: null,
  open: null,
  openIsHdr: false,
  transcode: null,
  folder: null,
  draft: false,
  chosenVisibility: null,
  scanning: false,
  scanProblem: "",
  bulkBusy: false,
  busy: new Map(),
  progress: new Map(),
  stale: new Set(),
  details: new Map(),
  confirm: null,
  settingsSection: "general",
  player: { volume: 1, muted: false },
};

const labels = { recent: "Library", published: "Published", trash: "Trash" };
const phases = {
  checking: "Checking capture and connection…",
  preparing: "Preparing the thumbnail…",
  encoding: "Encoding lower-quality versions…",
  transcoding: "Encoding a new copy…",
  uploading: "Uploading",
  committing: "Committing the change…",
  confirming: "Checking the hosted copy…",
  cleanup: "Cleaning the staging directory…",
};
const pendingLabels = {
  publish: "Publication pending",
  update: "Publication update pending",
  unpublish: "Unpublish pending. The link may still open.",
};
const shortcuts = window.WispShortcuts;

/* ---------- Helpers ---------- */

function api(command, args) {
  return tauri.core.invoke(command, args);
}

function node(tag, className, content) {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (content !== undefined) element.textContent = content;
  return element;
}

function icon(name, className = "icon") {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", className + (name === "play" ? " icon-filled" : ""));
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", "#i-" + name);
  svg.append(use);
  return svg;
}

function setIcon(useId, name) {
  $(useId).setAttribute("href", "#i-" + name);
}

function keyName(key) {
  return key === "Mod" ? (isMac ? "⌘" : "Ctrl") : key;
}

function kbd(keys) {
  const group = node("span", "kbd-group");
  for (const key of Array.isArray(keys) ? keys : keys.split("+")) group.append(node("kbd", "", keyName(key)));
  return group;
}

function shortcutText(id) {
  return shortcuts.keys(id).map(keyName).join("+");
}

function textButton(label, { variant = "secondary", size = "small", iconName, run } = {}) {
  const button = node("button", "dl-button");
  button.type = "button";
  button.dataset.variant = variant;
  button.dataset.size = size;
  if (iconName) button.append(icon(iconName));
  button.append(document.createTextNode(label));
  if (run) button.addEventListener("click", run);
  return button;
}

function setChoice(id, value) {
  const field = $(id);
  field.value = value;
  window.WispSelect?.refresh(field);
}

function feedback(id, message) {
  const target = $(id);
  target.textContent = message || "";
  target.hidden = !message;
}

function errorMessage(error) {
  return typeof error === "string" ? error : error?.message || "Wisp could not complete the action.";
}

function mediaUrl(item, variant) {
  return tauri.core.convertFileSrc(state.snapshot.token + "-" + item.id + "-" + variant, "wispmedia");
}

function byId(id) {
  return id ? state.snapshot?.items.find((item) => item.id === id) : undefined;
}

function opened() {
  return byId(state.open);
}

function selectedItems() {
  return [...state.selection].map(byId).filter(Boolean);
}

function capitalize(text) {
  return text ? text[0].toUpperCase() + text.slice(1) : "";
}

function plural(count, word) {
  return count + " " + word + (count === 1 ? "" : "s");
}

function displayLink(link) {
  return (link || "").replace(/^https?:\/\//, "");
}

function typing(target) {
  return target instanceof HTMLElement && Boolean(target.closest("input, textarea, select, [contenteditable='true']"));
}

function storageGet(key) {
  try { return window.localStorage.getItem(key); } catch { return null; }
}

function storageSet(key, value) {
  try { window.localStorage.setItem(key, value); } catch { /* Storage can be unavailable. */ }
}

async function copyText(text, message) {
  let copied = false;
  try {
    await navigator.clipboard.writeText(text);
    copied = true;
  } catch {
    const field = node("textarea");
    field.value = text;
    field.setAttribute("readonly", "");
    field.className = "visually-hidden";
    layerHost().append(field);
    field.select();
    try { copied = document.execCommand("copy"); } catch { copied = false; }
    field.remove();
  }
  toast(copied ? message : "Wisp couldn’t copy. Select the text and copy it yourself.", { tone: copied ? "success" : "error" });
}

/* ---------- Dates and games ---------- */

function dayKey(value) {
  const date = new Date(value);
  return date.getFullYear() + "-" + (date.getMonth() + 1) + "-" + date.getDate();
}

function dayLabel(value) {
  const date = new Date(value);
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const day = new Date(date.getFullYear(), date.getMonth(), date.getDate());
  const diff = Math.round((today - day) / 86400000);
  if (diff === 0) return "Today";
  if (diff === 1) return "Yesterday";
  if (diff > 1 && diff < 7) return weekday.format(date);
  return date.getFullYear() === now.getFullYear() ? monthDay.format(date) : monthDayYear.format(date);
}

function gameKey(name) {
  return (name || "").trim().toLowerCase();
}

function hue(text) {
  let hash = 0;
  for (const char of text) hash = (hash * 31 + char.codePointAt(0)) >>> 0;
  return hash % 360;
}

function monogram(name) {
  const words = name.trim().split(/[\s\-_:.]+/).filter(Boolean);
  const letters = words.slice(0, 2).map((word) => [...word][0]).join("");
  return (letters || "#").toUpperCase();
}

function iconUrl(name) {
  const id = state.icons.get(gameKey(name));
  return id && state.snapshot ? tauri.core.convertFileSrc(state.snapshot.token + "-" + id + "-icon", "wispmedia") : null;
}

function fillGameMark(mark, name) {
  mark.replaceChildren();
  mark.style.setProperty("--hue", String(hue(gameKey(name))));
  const source = iconUrl(name);
  if (!source) {
    delete mark.dataset.icon;
    mark.textContent = monogram(name);
    return;
  }
  const image = node("img");
  image.alt = "";
  image.decoding = "async";
  image.addEventListener("error", () => {
    delete mark.dataset.icon;
    mark.textContent = monogram(name);
  }, { once: true });
  image.src = source;
  mark.dataset.icon = "";
  mark.append(image);
}

function gameMark(name, size = "") {
  const mark = node("span", "game-mark" + (size ? " game-mark-" + size : ""));
  mark.setAttribute("aria-hidden", "true");
  fillGameMark(mark, name);
  return mark;
}

function gameStats(items) {
  const games = new Map();
  for (const item of items) {
    if (!item.game) continue;
    const key = gameKey(item.game);
    const entry = games.get(key) || { key, name: item.game, count: 0 };
    entry.count++;
    games.set(key, entry);
  }
  return [...games.values()].sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
}

/* ---------- Layers above modal dialogs ---------- */

function layerHost() {
  return [...document.querySelectorAll("dialog[open]")].at(-1) ?? document.body;
}

function rehomeLayers() {
  const host = layerHost();
  for (const id of ["toasts", "zoomBadge"]) {
    if ($(id).parentElement !== host) host.append($(id));
  }
}

function showDialog(id) {
  if (!$(id).open) $(id).showModal();
  rehomeLayers();
}

/* ---------- Toasts ---------- */

function toast(message, { tone = "info", action } = {}) {
  rehomeLayers();
  const host = $("toasts");
  const entry = node("div", "toast");
  entry.dataset.tone = tone;
  entry.append(icon(tone === "error" ? "alert" : tone === "success" ? "check" : "info"));
  entry.append(node("span", "", message));
  if (action) {
    const button = node("button", "dl-button", action.label);
    button.dataset.variant = "ghost";
    button.dataset.size = "small";
    button.type = "button";
    button.addEventListener("click", () => { dismiss(); action.run(); });
    entry.append(button);
  }
  host.append(entry);
  while (host.children.length > 3) host.firstElementChild.remove();
  let timer = window.setTimeout(dismiss, action ? 6000 : 3200);
  entry.addEventListener("pointerenter", () => window.clearTimeout(timer));
  entry.addEventListener("pointerleave", () => { timer = window.setTimeout(dismiss, 1800); });
  function dismiss() {
    window.clearTimeout(timer);
    entry.dataset.leaving = "";
    window.setTimeout(() => entry.remove(), 200);
  }
}

/* ---------- Zoom ---------- */

function clampZoom(value) {
  return Number.isFinite(value) ? Math.min(zoomSteps.at(-1), Math.max(zoomSteps[0], Math.round(value * 100) / 100)) : 1;
}

let zoomBadgeTimer = 0;

async function applyZoom(value, announce = true) {
  prefs.zoom = clampZoom(value);
  storageSet("wisp.zoom", String(prefs.zoom));
  let native = false;
  try {
    const webview = tauri?.webview?.getCurrentWebview?.();
    if (webview?.setZoom) {
      await webview.setZoom(prefs.zoom);
      native = true;
    }
  } catch {
    native = false;
  }
  if (native) document.documentElement.style.removeProperty("zoom");
  else document.documentElement.style.setProperty("zoom", String(prefs.zoom));
  const percent = Math.round(prefs.zoom * 100) + "%";
  $("zoomValue").textContent = percent;
  $("zoomOut").disabled = prefs.zoom <= zoomSteps[0];
  $("zoomIn").disabled = prefs.zoom >= zoomSteps.at(-1);
  $("zoomReset").disabled = prefs.zoom === 1;
  if (!announce) return;
  rehomeLayers();
  $("zoomBadge").textContent = percent;
  $("zoomBadge").hidden = false;
  window.clearTimeout(zoomBadgeTimer);
  zoomBadgeTimer = window.setTimeout(() => { $("zoomBadge").hidden = true; }, 1200);
}

function stepZoom(direction) {
  const next = direction > 0
    ? zoomSteps.find((step) => step > prefs.zoom + 0.001)
    : zoomSteps.findLast((step) => step < prefs.zoom - 0.001);
  void applyZoom(next ?? prefs.zoom);
}

function zoomKey(event) {
  if (event.key === "+" || event.key === "=" || event.code === "NumpadAdd") return 1;
  if (event.key === "-" || event.key === "_" || event.code === "NumpadSubtract") return -1;
  if (event.key === "0" || event.code === "Digit0" || event.code === "Numpad0") return 0;
  return null;
}

/* ---------- Preferences ---------- */

function syncPrefs() {
  $("prefHoverPlay").checked = prefs.hoverPlay;
  $("prefHoverSound").checked = prefs.hoverSound;
  $("prefAutoplay").checked = prefs.autoplay;
  $("prefAutoIcons").checked = prefs.autoIcons;
  $("soundToggle").setAttribute("aria-pressed", String(prefs.hoverSound));
  $("soundToggle").title = (prefs.hoverSound ? "Mute hover previews" : "Play hover previews with sound") + " (" + shortcutText("sound") + ")";
  setIcon("soundToggleIcon", prefs.hoverSound ? "volume" : "volume-off");
  for (const button of document.querySelectorAll(".tile-sound")) paintSoundButton(button);
}

function paintSoundButton(button) {
  button.setAttribute("aria-pressed", String(prefs.hoverSound));
  button.title = (prefs.hoverSound ? "Mute previews" : "Preview with sound") + " (" + shortcutText("sound") + ")";
  button.setAttribute("aria-label", "Preview sound");
  button.querySelector("use")?.setAttribute("href", "#i-" + (prefs.hoverSound ? "volume" : "volume-off"));
}

function setHoverSound(on, announce = false) {
  prefs.hoverSound = on;
  storageSet("wisp.hoverSound", on ? "1" : "0");
  syncPrefs();
  if (hover.video) {
    hover.video.muted = !on;
    if (on) void playHover(hover.video);
  }
  if (announce) toast(on ? "Hover previews play with sound." : "Hover previews are muted.");
}

/* ---------- Library data ---------- */

function marked(items) {
  return items.filter((item) => {
    if (state.view === "trash") return item.trashed;
    if (item.trashed) return false;
    return state.view !== "published" || item.visible || item.pending;
  });
}

function query() {
  return $("search").value.trim().toLowerCase();
}

function filtered() {
  if (!state.snapshot) return [];
  const q = query();
  const items = marked(state.snapshot.items).filter((item) => {
    const kindMatches = !state.kind || (item.video ? state.kind === "video" : state.kind === "image");
    return kindMatches && (!state.game || gameKey(item.game) === state.game)
      && (!q || [item.title, item.game || "", ...item.tags].some((text) => text.toLowerCase().includes(q)));
  });
  if ($("sortFilter").value === "oldest") items.reverse();
  return items;
}

function isFiltered() {
  return Boolean(query() || state.kind || state.game);
}

function canCopyLink(item) {
  return Boolean(item?.link && !item.pending && !state.busy.has(item.id));
}

function inspect(id) {
  if (!state.details.has(id)) {
    const request = api("inspect", { id });
    request.catch(() => state.details.delete(id));
    state.details.set(id, request);
  }
  return state.details.get(id);
}

/* ---------- Owner screen ---------- */

function showOwner(message) {
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  closeMenu(false);
  $("workspace").hidden = true;
  $("ownerScreen").hidden = false;
  $("ownerFields").hidden = false;
  $("ownerFields").disabled = false;
  const creating = !state.initialized;
  $("ownerScreen").dataset.mode = creating ? "create" : "unlock";
  $("ownerTitle").textContent = creating ? "Create your password" : "Unlock your library";
  feedback("ownerHelp", creating
    ? "It locks your library, publisher key and gallery connection on this PC."
    : "Enter your password to open your captures.");
  $("ownerSubmit").textContent = creating ? "Create password" : "Unlock";
  $("confirmGroup").hidden = !creating;
  $("confirmPassword").required = creating;
  $("password").autocomplete = creating ? "new-password" : "current-password";
  $("password").value = "";
  $("confirmPassword").value = "";
  setReveal(false);
  updateLengthRule();
  $("capsHint").hidden = true;
  feedback("ownerError", message);
  $("password").focus();
}

function setReveal(on) {
  for (const id of ["password", "confirmPassword"]) $(id).type = on ? "text" : "password";
  const button = $("revealPassword");
  const label = on ? "Hide password" : "Show password";
  button.setAttribute("aria-pressed", String(on));
  button.setAttribute("aria-label", label);
  button.title = label;
  button.querySelector("use").setAttribute("href", on ? "#i-eye-off" : "#i-eye");
}

function updateLengthRule() {
  const ok = $("password").value.length >= 12;
  $("lengthRule").toggleAttribute("data-ok", ok);
}

function updateCaps(event) {
  if (typeof event.getModifierState === "function") $("capsHint").hidden = !event.getModifierState("CapsLock");
}

async function start() {
  const size = Number(storageGet("wisp.tileSize"));
  if (size >= 10 && size <= 26) $("tileSize").value = String(size);
  applyTileSize();
  syncPrefs();
  renderShortcuts();
  void applyZoom(prefs.zoom, false);
  if (!tauri?.core) {
    $("ownerTitle").textContent = "Open Wisp Publisher";
    feedback("ownerError", "Launch the installed desktop application to open your library.");
    return;
  }
  try {
    const status = await api("owner_status");
    state.initialized = status.initialized;
    await tauri.event.listen("transfer", ({ payload }) => {
      if (!state.snapshot || !state.busy.has(payload.id)) return;
      state.progress.set(payload.id, payload.progress);
      updateTileProgress(payload.id);
      if (state.open === payload.id) renderShare(opened());
    });
    if (status.unlocked) await openLibrary();
    else showOwner();
  } catch (error) {
    $("ownerTitle").textContent = "Wisp could not open";
    feedback("ownerError", errorMessage(error));
  }
}

async function openLibrary() {
  await refresh();
  if (!state.snapshot) return;
  $("ownerScreen").hidden = true;
  $("workspace").hidden = false;
  $("library").focus({ preventScroll: true });
  void scan(false);
}

async function refresh() {
  const epoch = state.epoch;
  const request = ++state.refresh;
  const snapshot = await api("snapshot");
  if (state.epoch !== epoch || state.refresh !== request) return;
  state.snapshot = snapshot;
  state.icons = new Map((snapshot.game_icons || []).map((entry) => [entry.game, entry.id]));
  render();
  void findMissingIcons();
}

function render() {
  if (!state.snapshot) return;
  renderSidebar();
  renderGrid();
  renderSetupBanner();
  renderGameSuggestions();
  if ($("clipDialog").open) renderClip(!state.draft);
  if ($("settingsDialog").open) renderSettingsLists();
}

/* ---------- Sidebar ---------- */

function folderName(folder) {
  return folder.path.split(/[/\\]/).filter(Boolean).at(-1) || folder.path;
}

function renderSidebar() {
  const { items, folders, host } = state.snapshot;
  $("recentCount").textContent = items.filter((item) => !item.trashed).length;
  $("publishedCount").textContent = items.filter((item) => !item.trashed && (item.visible || item.pending)).length;
  $("trashCount").textContent = items.filter((item) => item.trashed).length;

  for (const id of ["hostDot", "settingsHostDot"]) $(id).dataset.state = host ? "ok" : "off";
  $("hostLabel").textContent = host ? "Gallery" : "Set up gallery";
  let detail = "Needed to share captures";
  if (host) {
    try { detail = new URL(host.public_url).host; } catch { detail = host.host; }
  }
  $("hostDetail").textContent = detail;
  $("hostStatus").title = host ? "Gallery connection: " + (host.public_url || host.host) : "Set up the gallery connection";

  renderGames();

  $("folders").replaceChildren();
  if (!folders.length) {
    $("folders").append(node("p", "nav-empty", "No folders yet"));
    return;
  }
  for (const folder of folders) {
    const button = node("button", "nav-item");
    button.type = "button";
    button.title = folder.path;
    button.setAttribute("aria-haspopup", "dialog");
    const name = folderName(folder);
    button.append(icon("folder"), node("span", "nav-label", name));
    if (folder.game) button.append(node("span", "nav-sub", folder.game));
    button.addEventListener("click", () => showFolder(folder));
    button.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      openMenu(event.clientX, event.clientY, [
        { title: name },
        { label: "Edit default game…", icon: "pencil", run: () => showFolder(folder) },
        { label: "Rescan folders", icon: "refresh", run: () => scan(true) },
        "sep",
        { label: "Stop watching", icon: "x", tone: "danger", run: () => removeFolder(folder.id) },
      ]);
    });
    $("folders").append(button);
  }
}

function renderGames() {
  const games = gameStats(marked(state.snapshot?.items ?? []));
  if (state.game && !games.some((game) => game.key === state.game)) state.game = "";
  const list = $("gameList");
  list.replaceChildren();
  $("gamesGroup").hidden = !games.length;
  for (const game of games) {
    const button = node("button", "nav-item");
    button.type = "button";
    button.setAttribute("aria-pressed", String(state.game === game.key));
    button.title = "Show " + game.name;
    button.append(gameMark(game.name), node("span", "nav-label", game.name), node("span", "nav-count", String(game.count)));
    button.addEventListener("click", () => setGame(state.game === game.key ? "" : game.key));
    button.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      const hasIcon = state.icons.has(game.key);
      openMenu(event.clientX, event.clientY, [
        { title: game.name },
        { label: state.game === game.key ? "Show all games" : "Show only " + game.name, icon: "gamepad", run: () => setGame(state.game === game.key ? "" : game.key) },
        { label: hasIcon ? "Change icon…" : "Choose icon…", icon: "image", run: () => pickGameIcon(game.name) },
        { label: "Find icon on Steam", icon: "search", run: () => findGameIcon(game.name) },
        hasIcon && { label: "Remove icon", icon: "x", run: () => removeGameIcon(game.name) },
      ]);
    });
    list.append(button);
  }
}

function renderGameSuggestions() {
  const games = gameStats((state.snapshot?.items ?? []).filter((item) => !item.trashed));
  $("gameSuggestions").replaceChildren(...games.map((game) => {
    const option = node("option");
    option.value = game.name;
    return option;
  }));
}

function renderSetupBanner() {
  const hasCaptures = state.snapshot.items.some((item) => !item.trashed);
  $("setupBanner").hidden = Boolean(state.snapshot.host) || !hasCaptures || state.view !== "recent"
    || storageGet("wisp.setupBannerHidden") === "1";
}

function setView(view) {
  if (state.view === view) return;
  state.view = view;
  state.game = "";
  state.kind = "";
  $("search").value = "";
  clearSelection();
  for (const control of $("sections").querySelectorAll("[data-view]")) {
    if (control.dataset.view === view) control.setAttribute("aria-current", "page");
    else control.removeAttribute("aria-current");
  }
  syncKind();
  renderGames();
  changeFilters();
  renderSetupBanner();
}

function setGame(key) {
  state.game = key;
  renderGames();
  changeFilters();
}

function setKind(kind) {
  state.kind = kind;
  syncKind();
  changeFilters();
}

function syncKind() {
  for (const button of $("kindFilter").querySelectorAll("[data-kind]")) {
    button.setAttribute("aria-pressed", String(button.dataset.kind === state.kind));
  }
}

/* ---------- Grid ---------- */

function applyTileSize() {
  $("captureCards").style.setProperty("--tile-min", $("tileSize").value + "rem");
}

function renderGrid() {
  if (!state.snapshot) return;
  const items = filtered();
  state.visible = items.map((item) => item.id);
  const filteredNow = isFiltered();
  $("libraryTitle").textContent = labels[state.view];
  const caption = String(items.length);
  if ($("captionCount").textContent !== caption) $("captionCount").textContent = caption;
  $("captionCount").setAttribute("aria-label", plural(items.length, "capture"));

  const gameName = state.game ? state.snapshot.items.find((item) => gameKey(item.game) === state.game)?.game : "";
  $("gameChip").hidden = !gameName;
  if (gameName) fillGameMark($("gameChipMark"), gameName);
  $("gameChipLabel").textContent = gameName || "";
  $("gameChip").setAttribute("aria-label", "Remove filter: " + (gameName || ""));
  $("clearFilters").hidden = !(query() || (state.kind && state.game));
  $("searchClear").hidden = !$("search").value;

  const visible = new Set(state.visible);
  for (const id of [...state.selection]) if (!visible.has(id)) state.selection.delete(id);
  if (!visible.has(state.focus)) state.focus = state.visible[0] ?? null;

  const active = document.activeElement;
  const activeTile = active?.closest?.("#captureCards .tile");
  const focusId = activeTile?.dataset.id;
  const focusCheck = active?.classList?.contains("tile-check");

  state.days = new Map();
  for (const item of items) {
    const key = dayKey(item.captured_at);
    if (!state.days.has(key)) state.days.set(key, []);
    state.days.get(key).push(item.id);
  }
  const groups = [];
  for (const item of items.slice(0, state.limit)) {
    const key = dayKey(item.captured_at);
    if (groups.at(-1)?.key === key) groups.at(-1).items.push(item);
    else groups.push({ key, label: dayLabel(item.captured_at), items: [item] });
  }
  $("captureCards").replaceChildren(...groups.map(groupSection));
  if (focusId) {
    const entry = $("captureCards").querySelector('.tile[data-id="' + focusId + '"]');
    (focusCheck ? entry?.querySelector(".tile-check") : entry?.querySelector(".tile-hit"))?.focus({ preventScroll: true });
  }

  $("libraryEmpty").hidden = items.length !== 0;
  $("panelFilters").hidden = items.length === 0 && !filteredNow;
  if (items.length === 0) renderEmpty(filteredNow);
  $("loadMore").hidden = items.length <= state.limit;
  syncSelection();
}

function groupSection(group) {
  const section = node("section", "tile-group");
  const head = node("header", "tile-group-head");
  const title = node("h2", "tile-group-title", group.label);
  title.id = "day-" + group.key;
  section.setAttribute("aria-labelledby", title.id);
  const select = node("button", "tile-group-select", "Select");
  select.type = "button";
  select.tabIndex = -1;
  select.dataset.day = group.key;
  head.append(title, node("span", "tile-group-count tabular", String(state.days.get(group.key)?.length ?? group.items.length)), select);
  const list = node("ul", "tiles");
  list.setAttribute("role", "list");
  list.append(...group.items.map(tile));
  section.append(head, list);
  return section;
}

function renderEmpty(filteredNow) {
  const action = $("emptyAction");
  action.hidden = false;
  if (filteredNow) {
    setIcon("emptyIcon", "search");
    $("emptyTitle").textContent = "No matching captures";
    $("emptyHelp").textContent = "Try a different title, game or tag, or clear the filters.";
    action.textContent = "Clear filters";
    action.onclick = clearFilters;
  } else if (state.view === "recent") {
    setIcon("emptyIcon", "folder");
    $("emptyTitle").textContent = "Your library is empty";
    $("emptyHelp").textContent = "Add the folder your game recorder saves to. New clips and screenshots appear here automatically.";
    action.textContent = "Add a capture folder";
    action.onclick = askFolder;
  } else {
    action.hidden = true;
    setIcon("emptyIcon", state.view === "trash" ? "trash" : "globe");
    $("emptyTitle").textContent = state.view === "trash" ? "Trash is empty" : "Nothing shared yet";
    $("emptyHelp").textContent = state.view === "trash"
      ? "Captures you move to Trash can be restored from here."
      : "Open a capture and choose Public or Unlisted to share it.";
  }
}

function tileStatus(item) {
  if (state.busy.has(item.id)) {
    const progress = state.progress.get(item.id);
    if (progress?.phase === "uploading" && progress.total > 0) {
      return "Uploading " + Math.min(100, Math.floor(progress.bytes / progress.total * 100)) + "%";
    }
    return state.busy.get(item.id) === "unpublish" ? "Unpublishing…" : "Working…";
  }
  if (item.pending) return item.pending === "unpublish" ? "Unpublish pending" : "Pending";
  return null;
}

function tile(item) {
  const entry = node("li", "tile");
  entry.dataset.id = item.id;
  if (state.selection.has(item.id)) entry.dataset.selected = "";
  if (item.trashed) entry.dataset.trashed = "";

  const hit = node("button", "tile-hit");
  hit.type = "button";
  hit.dataset.capture = item.id;
  hit.tabIndex = item.id === state.focus ? 0 : -1;
  hit.setAttribute("aria-haspopup", "dialog");

  const media = node("span", "tile-media");
  const image = node("img");
  image.alt = "";
  image.loading = "lazy";
  image.decoding = "async";
  image.src = mediaUrl(item, "poster");
  image.addEventListener("error", () => { image.hidden = true; });
  media.append(image);
  if (item.video) {
    const play = node("span", "tile-play");
    play.append(icon("play"));
    media.append(play);
  }

  const marks = node("span", "tile-marks");
  const busy = state.busy.has(item.id);
  if (item.pending && !busy) marks.append(mark("pending", "alert", "Pending"));
  else if (item.visible === "public") marks.append(mark("public", "globe", "Public"));
  else if (item.visible === "unlisted") marks.append(mark("unlisted", "link", "Unlisted"));
  if (marks.childElementCount) media.append(marks);

  if (busy) {
    const bar = node("span", "tile-progress");
    bar.append(node("span"));
    media.append(bar);
  }

  const text = node("span", "tile-text");
  const meta = node("span", "tile-meta");
  const status = tileStatus(item);
  const lead = node("span", "tile-lead");
  if (status) {
    lead.dataset.state = "pending";
    lead.textContent = status;
  } else if (item.game) {
    lead.append(gameMark(item.game, "small"), node("span", "tile-game", item.game));
  } else {
    lead.textContent = item.video ? "Clip" : "Screenshot";
  }
  const date = node("time", "", timeOfDay.format(new Date(item.captured_at)));
  date.dateTime = item.captured_at;
  date.title = fullDate.format(new Date(item.captured_at));
  meta.append(lead, date);
  text.append(node("span", "tile-title", item.title), meta);
  hit.append(media, text);

  const check = node("button", "tile-check");
  check.type = "button";
  check.dataset.check = item.id;
  check.tabIndex = -1;
  check.append(icon("check"));
  entry.append(hit, check);

  if (item.video) {
    const sound = node("button", "tile-sound");
    sound.type = "button";
    sound.tabIndex = -1;
    sound.dataset.sound = "";
    sound.append(icon("volume-off"));
    paintSoundButton(sound);
    entry.append(sound);
  }
  if (busy) paintProgress(entry, item.id);
  return entry;
}

function mark(stateName, iconName, label) {
  const element = node("span", "tile-mark");
  element.dataset.state = stateName;
  element.title = label;
  element.append(icon(iconName), node("span", "visually-hidden", label));
  return element;
}

function paintProgress(entry, id) {
  const bar = entry.querySelector(".tile-progress");
  if (!bar) return;
  const progress = state.progress.get(id);
  const percentage = progress?.total > 0 ? Math.min(100, progress.bytes / progress.total * 100) : null;
  bar.toggleAttribute("data-indeterminate", percentage === null);
  if (percentage !== null) bar.style.setProperty("--progress", percentage + "%");
  const lead = entry.querySelector(".tile-lead");
  const item = byId(id);
  const status = item && tileStatus(item);
  if (lead && status) lead.textContent = status;
}

function updateTileProgress(id) {
  const entry = $("captureCards").querySelector('.tile[data-id="' + id + '"]');
  if (entry) paintProgress(entry, id);
}

function changeFilters() {
  state.limit = batchSize;
  renderGrid();
  $("library").scrollTop = 0;
}

function clearFilters() {
  $("search").value = "";
  state.kind = "";
  state.game = "";
  syncKind();
  renderGames();
  changeFilters();
  $("search").focus();
}

function ensureRendered(id) {
  const index = state.visible.indexOf(id);
  if (index >= state.limit) {
    state.limit = Math.ceil((index + 1) / batchSize) * batchSize;
    renderGrid();
  }
}

function tileFor(id) {
  return $("captureCards").querySelector('[data-capture="' + id + '"]');
}

function focusedTileId() {
  return document.activeElement?.closest?.("#captureCards .tile")?.dataset.id ?? null;
}

function focusTile(id, { focus = true } = {}) {
  if (!id) return;
  ensureRendered(id);
  state.focus = id;
  for (const hit of $("captureCards").querySelectorAll('.tile-hit[tabindex="0"]')) {
    if (hit.dataset.capture !== id) hit.tabIndex = -1;
  }
  const target = tileFor(id);
  if (!target) return;
  target.tabIndex = 0;
  if (focus) target.focus({ preventScroll: true });
  target.scrollIntoView({ block: "nearest" });
}

function verticalNeighbor(id, direction) {
  const from = tileFor(id)?.getBoundingClientRect();
  if (!from) return null;
  const candidates = [...$("captureCards").querySelectorAll(".tile-hit")]
    .map((element) => ({ id: element.dataset.capture, rect: element.getBoundingClientRect() }))
    .filter(({ rect }) => direction > 0 ? rect.top > from.top + 4 : rect.top < from.top - 4);
  if (!candidates.length) {
    if (direction > 0 && state.visible.length > state.limit) {
      state.limit += batchSize;
      renderGrid();
      return verticalNeighbor(id, direction);
    }
    return null;
  }
  const tops = candidates.map(({ rect }) => rect.top);
  const row = direction > 0 ? Math.min(...tops) : Math.max(...tops);
  const center = from.left + from.width / 2;
  let best = null;
  let distance = Infinity;
  for (const candidate of candidates) {
    if (Math.abs(candidate.rect.top - row) > 4) continue;
    const gap = Math.abs(candidate.rect.left + candidate.rect.width / 2 - center);
    if (gap < distance) {
      distance = gap;
      best = candidate.id;
    }
  }
  return best;
}

function moveFocus(key, extend) {
  if (!state.visible.length) return;
  const current = state.visible.includes(state.focus) && tileFor(state.focus) ? state.focus : null;
  const index = state.visible.indexOf(current);
  let target = state.visible[0];
  if (current) {
    if (key === "ArrowRight") target = state.visible[Math.min(index + 1, state.visible.length - 1)];
    else if (key === "ArrowLeft") target = state.visible[Math.max(index - 1, 0)];
    else if (key === "Home") target = state.visible[0];
    else if (key === "End") target = state.visible.at(-1);
    else target = verticalNeighbor(current, key === "ArrowDown" ? 1 : -1) ?? current;
  }
  if (extend) {
    if (!state.selection.size || !state.anchor) state.anchor = current ?? target;
    rangeSelect(target, false);
  }
  focusTile(target);
}

/* ---------- Selection ---------- */

function syncSelection() {
  const host = $("captureCards");
  host.toggleAttribute("data-selecting", state.selection.size > 0);
  for (const entry of host.querySelectorAll(".tile")) {
    const on = state.selection.has(entry.dataset.id);
    entry.toggleAttribute("data-selected", on);
    const check = entry.querySelector(".tile-check");
    const title = byId(entry.dataset.id)?.title || "";
    check?.setAttribute("aria-pressed", String(on));
    check?.setAttribute("aria-label", (on ? "Deselect " : "Select ") + title);
  }
  for (const button of host.querySelectorAll("[data-day]")) {
    const ids = state.days.get(button.dataset.day) ?? [];
    const all = ids.length > 0 && ids.every((id) => state.selection.has(id));
    button.textContent = all ? "Deselect" : "Select";
    button.setAttribute("aria-label", (all ? "Deselect " : "Select ") + "captures from " + button.closest(".tile-group").querySelector("h2").textContent);
  }
  renderSelectionBar();
}

function toggleSelect(id) {
  if (!byId(id)) return;
  if (state.selection.has(id)) state.selection.delete(id);
  else state.selection.add(id);
  state.anchor = id;
  syncSelection();
}

function rangeSelect(id, moveAnchor = true) {
  const anchor = state.anchor && state.visible.includes(state.anchor) ? state.anchor : state.focus ?? id;
  const from = state.visible.indexOf(anchor);
  const to = state.visible.indexOf(id);
  if (from < 0 || to < 0) {
    toggleSelect(id);
    return;
  }
  const [low, high] = from < to ? [from, to] : [to, from];
  for (const value of state.visible.slice(low, high + 1)) state.selection.add(value);
  if (moveAnchor) state.anchor = id;
  ensureRendered(state.visible[high]);
  syncSelection();
}

function toggleDay(key) {
  const ids = state.days.get(key) ?? [];
  const all = ids.every((id) => state.selection.has(id));
  for (const id of ids) {
    if (all) state.selection.delete(id);
    else state.selection.add(id);
  }
  syncSelection();
}

function selectAll() {
  if (!state.visible.length) return;
  state.limit = Math.max(state.limit, state.visible.length);
  renderGrid();
  state.selection = new Set(state.visible);
  state.anchor = state.visible[0];
  syncSelection();
}

function clearSelection() {
  if (!state.selection.size) return;
  state.selection.clear();
  state.anchor = null;
  syncSelection();
}

function renderSelectionBar() {
  const items = selectedItems();
  const count = items.length;
  $("selectionBar").hidden = count === 0 && !state.bulkBusy;
  if ($("selectionBar").hidden) return;
  const inTrash = state.view === "trash";
  const shareable = items.filter((item) => !item.visible && !item.pending && !item.trashed);
  const published = items.filter((item) => item.visible && !item.pending);
  $("selectionCount").textContent = count + " selected";
  $("selectionActions").hidden = state.bulkBusy;
  $("bulkShare").hidden = inTrash || !shareable.length;
  $("bulkOrganize").hidden = inTrash;
  $("bulkUnpublish").hidden = inTrash || !published.length;
  $("bulkTrashLabel").textContent = inTrash ? "Restore" : "Trash";
  setIcon("bulkTrashIcon", inTrash ? "restore" : "trash");
  $("bulkTrash").dataset.tone = inTrash ? "" : "danger";
  $("selectionClear").disabled = state.bulkBusy;
}

function bulkProgress(text, done, total) {
  $("bulkTransfer").hidden = !text;
  $("bulkTransferStatus").textContent = text || "";
  const bar = $("bulkTransferFill").parentElement;
  bar.toggleAttribute("data-indeterminate", !total);
  if (total) bar.style.setProperty("--progress", Math.round(done / total * 100) + "%");
}

async function bulkShare(visibility) {
  const items = selectedItems().filter((item) => !item.visible && !item.pending && !item.trashed);
  if (!items.length || state.bulkBusy) return;
  if (!state.snapshot.host) {
    toast("Set up your gallery connection to share captures.", { tone: "error" });
    openSettings("gallery");
    return;
  }
  state.bulkBusy = true;
  renderSelectionBar();
  const epoch = state.epoch;
  let shared = 0;
  for (const [index, item] of items.entries()) {
    if (state.epoch !== epoch) return;
    bulkProgress("Sharing " + (index + 1) + " of " + items.length + "…", index, items.length);
    if (await run("publish", item.id, { visibility, silent: true })) shared++;
  }
  if (state.epoch !== epoch) return;
  state.bulkBusy = false;
  bulkProgress("");
  const links = items.map((item) => byId(item.id)?.link).filter(Boolean);
  let copied = false;
  if (links.length && navigator.clipboard?.writeText) {
    try { await navigator.clipboard.writeText(links.join("\n")); copied = true; } catch { copied = false; }
  }
  if (shared === items.length) clearSelection();
  else renderSelectionBar();
  toast(shared === items.length
    ? "Shared " + plural(shared, "capture") + (copied ? ". Links copied." : ".")
    : "Shared " + shared + " of " + items.length + ". Open the others to see what went wrong.", { tone: shared === items.length ? "success" : "error" });
}

function bulkShareMenu() {
  const items = selectedItems().filter((item) => !item.visible && !item.pending && !item.trashed);
  if (!items.length || state.bulkBusy) return;
  const rect = $("bulkShare").getBoundingClientRect();
  openMenu(rect.left, rect.top - 6, [
    { title: "Share " + plural(items.length, "capture") },
    { label: "Public, listed in your gallery", icon: "globe", run: () => bulkShare("public") },
    { label: "Unlisted, link only", icon: "link", run: () => bulkShare("unlisted") },
  ], { focusFirst: true, above: true });
}

function openBulkDialog() {
  const items = selectedItems();
  if (!items.length || state.bulkBusy) return;
  const games = new Set(items.map((item) => item.game || ""));
  $("bulkSummary").textContent = "Changes apply to " + plural(items.length, "capture") + ".";
  $("bulkGame").value = "";
  $("bulkGame").placeholder = games.size === 1 && items[0].game ? items[0].game : "Keep each capture’s game";
  $("bulkTags").value = "";
  feedback("bulkError", "");
  showDialog("bulkDialog");
}

async function bulkOrganize(event) {
  event.preventDefault();
  const game = $("bulkGame").value.trim();
  const add = $("bulkTags").value.split(",").map((tag) => tag.trim()).filter(Boolean);
  if (!game && !add.length) {
    feedback("bulkError", "Enter a game or at least one tag.");
    $("bulkGame").focus();
    return;
  }
  const items = selectedItems();
  const epoch = state.epoch;
  $("bulkApply").disabled = true;
  state.bulkBusy = true;
  renderSelectionBar();
  bulkProgress("Updating " + plural(items.length, "capture") + "…");
  let failed = 0;
  let problem = "";
  for (const item of items) {
    const tags = [...item.extra_tags];
    for (const tag of add) if (!tags.some((existing) => existing.toLowerCase() === tag.toLowerCase())) tags.push(tag);
    try {
      await api("edit", { id: item.id, edit: { title: item.title, game: game || item.game_override || "", tags } });
      if (item.visible) state.stale.add(item.id);
    } catch (error) {
      failed++;
      problem = errorMessage(error);
    }
  }
  if (state.epoch !== epoch) return;
  state.bulkBusy = false;
  bulkProgress("");
  $("bulkApply").disabled = false;
  if (failed === items.length) {
    feedback("bulkError", problem);
    renderSelectionBar();
    return;
  }
  $("bulkDialog").close();
  await refresh();
  if (!failed) clearSelection();
  toast(failed ? "Updated " + (items.length - failed) + " of " + items.length + " captures. " + problem : "Updated " + plural(items.length, "capture") + ".", { tone: failed ? "error" : "success" });
}

/* ---------- Clip window ---------- */

async function openClip(id) {
  const item = byId(id);
  if (!item) return;
  closeMenu(false);
  stopHover();
  const changed = state.open !== id;
  if (changed && state.open && state.draft) await saveLocal();
  state.open = id;
  if (changed) {
    state.draft = false;
    state.chosenVisibility = null;
    feedback("detailError", "");
    $("saveState").textContent = "";
    $("qualityControls").open = false;
  }
  renderDetails(true);
  renderPosition();
  const stepping = $("clipDialog").open;
  showDialog("clipDialog");
  if (changed || !$("preview").firstElementChild) {
    clearPreview();
    void loadPreview(id);
    $("clipDialog").querySelector(".clip-scroll").scrollTop = 0;
  }
  const active = document.activeElement;
  // The previous and next buttons keep focus while stepping, but not on opening, where Space would press one.
  if (!$("captureView").contains(active) && !(stepping && active?.closest?.(".clip-nav"))) $("captureView").focus({ preventScroll: true });
  if (state.visible.includes(id)) focusTile(id, { focus: false });
}

function renderClip(fill) {
  const item = opened();
  if (!item) {
    closeClip();
    return;
  }
  renderDetails(fill);
  renderPosition();
}

function renderPosition() {
  const index = state.visible.indexOf(state.open);
  $("clipPosition").textContent = index >= 0 ? (index + 1) + " of " + state.visible.length : "";
  $("clipPrev").disabled = index <= 0;
  $("clipNext").disabled = index < 0 || index >= state.visible.length - 1;
}

function stepClip(offset) {
  const index = state.visible.indexOf(state.open);
  const next = index >= 0 ? state.visible[index + offset] : null;
  if (!next) return;
  ensureRendered(next);
  void openClip(next);
}

function closeClip() {
  if (state.draft) void saveLocal();
  if ($("clipDialog").open) $("clipDialog").close();
}

function clearPreview() {
  state.openIsHdr = false;
  const media = $("preview").querySelector("video, img");
  if (media instanceof HTMLVideoElement) {
    window.WispPlayer?.unmount(media);
    media.pause();
    media.removeAttribute("src");
    media.removeAttribute("poster");
    media.load();
  } else if (media) {
    media.removeAttribute("src");
  }
  $("preview").replaceChildren();
}

function previewMessage(text) {
  const video = $("preview").querySelector("video");
  if (video) window.WispPlayer?.unmount(video);
  $("preview").replaceChildren(node("p", "preview-message", text));
}

async function loadPreview(id) {
  const epoch = state.epoch;
  const item = byId(id);
  if (!item) return;
  const poster = node("img", "preview-poster");
  poster.alt = "";
  poster.src = mediaUrl(item, "poster");
  poster.addEventListener("error", () => { if (poster.isConnected) previewMessage("Preparing preview…"); });
  $("preview").replaceChildren(poster);
  try {
    const details = await inspect(id);
    const current = opened();
    if (state.epoch !== epoch || current?.id !== id || !$("clipDialog").open) return;
    state.openIsHdr = details.hdr;
    const media = node(details.video ? "video" : "img");
    if (details.video) {
      media.playsInline = true;
      media.preload = "auto";
      media.poster = mediaUrl(current, "poster");
      media.volume = state.player.volume;
      media.muted = state.player.muted;
      media.setAttribute("aria-label", current.title);
      nudgeOnStart(media);
      media.addEventListener("volumechange", () => {
        state.player.volume = media.volume;
        state.player.muted = media.muted;
      });
    } else {
      media.alt = current.title;
    }
    media.addEventListener("error", () => {
      if (state.epoch === epoch && state.open === id && media.isConnected) {
        previewMessage(details.video
          ? "This video can’t play here. Use Transcode video to make a compatible copy."
          : "This image can’t be shown here.");
      }
    });
    media.src = details.video_url ?? mediaUrl(current, "media");
    $("preview").replaceChildren(media);
    if (details.video) {
      window.WispPlayer?.mount(media);
      if (prefs.autoplay) media.play().catch(() => { /* The play button stays visible. */ });
    }
  } catch (error) {
    if (state.epoch === epoch && state.open === id) previewMessage(errorMessage(error));
  }
}

function renderDetails(fill) {
  const item = opened();
  if (!item) return;
  setIcon("recordKindIcon", item.video ? "film" : "image");
  $("recordKind").textContent = item.video ? "Clip" : "Screenshot";
  $("recordDate").dateTime = item.captured_at;
  $("recordDate").textContent = fullDate.format(new Date(item.captured_at));
  $("filename").textContent = item.filename;
  $("filename").title = item.filename;
  $("game").placeholder = item.game_hint || "None";
  $("gameHint").textContent = item.game_hint && !item.game_override
    ? "From the " + (item.hint_source === "folder" ? "folder’s default game." : "file name.")
    : "";
  $("gameMarkButton").hidden = !item.game;
  if (item.game) {
    fillGameMark($("gameMark"), item.game);
    const label = (state.icons.has(gameKey(item.game)) ? "Change the icon for " : "Choose an icon for ") + item.game;
    $("gameMarkButton").setAttribute("aria-label", label);
    $("gameMarkButton").title = label;
  }
  if (fill) {
    $("displayTitle").value = item.title;
    $("displayTitle").removeAttribute("aria-invalid");
    $("game").value = item.game_override || "";
    $("tags").value = item.extra_tags.join(", ");
    $("generateQualities").checked = false;
    $("qualityEncoderGroup").hidden = true;
    setChoice("qualityEncoder", "auto");
  }
  for (const id of ["displayTitle", "game", "tags"]) $(id).readOnly = item.trashed;
  renderShare(item);
  $("trashLabel").textContent = item.trashed ? "Restore capture" : "Move to Trash";
  setIcon("trashIcon", item.trashed ? "restore" : "trash");
  $("trashButton").dataset.tone = item.trashed ? "" : "danger";
  $("trashHint").textContent = item.trashed
    ? "Puts the capture back in your library."
    : item.visible || item.pending
      ? "Only the entry on this PC moves to Trash. The shared copy stays online until you unpublish it."
      : "The original file stays in its folder.";
}

function chosenVisibility(item) {
  return state.chosenVisibility || item.visible || "public";
}

function renderShare(item) {
  if (!item || item.id !== state.open) return;
  const busy = state.busy.has(item.id);
  const pending = Boolean(item.pending);
  const published = Boolean(item.visible);
  const progress = state.progress.get(item.id);
  const chosen = chosenVisibility(item);

  $("shareSection").hidden = item.trashed && !published && !pending && !item.needs_cleanup && !busy;
  $("shareControls").hidden = item.trashed || pending || published || busy;
  $("sharedControls").hidden = !published || pending;
  $("qualityControls").hidden = !item.video;
  $("qualityEncoderGroup").hidden = !$("generateQualities").checked;
  for (const id of ["sharePublic", "shareUnlisted", "generateQualities", "qualityEncoder", "publishButton", "copyButton"]) $(id).disabled = busy;
  $("shareNote").textContent = state.snapshot.host
    ? "The link is copied when the upload finishes."
    : "Set up your gallery connection first. Wisp opens the steps when you choose one.";
  $("transcodeButton").hidden = !item.video || item.trashed;
  $("transcodeButton").disabled = busy;
  $("trashButton").disabled = busy;

  const shareState = $("recordVisibility");
  shareState.replaceChildren();
  let stateName = item.visible || "private";
  let stateText = item.visible ? capitalize(item.visible) : "Not shared";
  let stateIcon = item.visible === "unlisted" ? "link" : item.visible ? "globe" : "eye-off";
  if (busy) { stateName = "working"; stateText = "Working"; stateIcon = "refresh"; }
  else if (pending) { stateName = "pending"; stateText = "Pending"; stateIcon = "alert"; }
  shareState.dataset.visible = stateName;
  shareState.append(icon(stateIcon), node("span", "", stateText));

  $("shareLink").textContent = displayLink(item.link) || "Link appears after the upload";
  $("shareLink").title = item.link || "";
  $("copyButton").hidden = !item.link;
  $("copyButton").disabled = !canCopyLink(item);
  for (const radio of document.querySelectorAll('input[name="visibility"]')) {
    radio.checked = radio.value === chosen;
    radio.disabled = busy;
  }
  $("visibilityHelp").textContent = chosen === "unlisted"
    ? "Only people with the link can view it."
    : "Anyone can find it in your gallery.";
  const visibilityChanged = published && chosen !== item.visible;
  const stale = state.stale.has(item.id);
  $("updateRow").hidden = !published || pending || (!visibilityChanged && !stale);
  $("updateHint").textContent = visibilityChanged
    ? "Visibility changes when you update."
    : "Your edits are only on this PC.";
  $("unpublishButton").hidden = !published || pending || busy;
  $("retryButton").hidden = !pending || busy;

  $("transfer").hidden = !busy && !pending;
  if (busy || pending) {
    const percentage = busy && progress?.total > 0 ? Math.min(100, Math.floor(progress.bytes / progress.total * 100)) : null;
    const status = busy ? phases[progress?.phase] || "Working…" : pendingLabels[item.pending];
    if ($("transferStatus").textContent !== status) $("transferStatus").textContent = status;
    $("transferPercent").textContent = percentage === null ? "" : percentage + "%";
    $("transferBar").hidden = !busy;
    $("transferBar").toggleAttribute("data-indeterminate", percentage === null);
    if (percentage !== null) $("transferBar").style.setProperty("--progress", percentage + "%");
  }

  $("cleanup").hidden = !item.needs_cleanup;
  $("cleanupButton").disabled = busy;
  if (item.needs_cleanup) {
    $("cleanupText").textContent = item.cleanup_error
      ? "Cleaning up the server’s staging folder needs attention. " + item.cleanup_error
      : "Cleaning up the server’s staging folder is pending.";
  }
  if (item.error && !busy) feedback("detailError", item.error);
}

function focusTitle() {
  if (!state.open || opened()?.trashed) return;
  const field = $("displayTitle");
  field.focus();
  field.select();
}

function clipMenu() {
  const item = opened();
  if (!item) return;
  const busy = state.busy.has(item.id);
  const rect = $("clipMore").getBoundingClientRect();
  openMenu(rect.right - 220, rect.bottom + 6, [
    item.link && { label: "Copy link", icon: "copy", kbd: shortcuts.keys("copy"), disabled: !canCopyLink(item), run: () => copyLink(item.id) },
    !item.trashed && { label: "Rename", icon: "pencil", kbd: shortcuts.keys("rename"), run: focusTitle },
    item.game && { label: (state.icons.has(gameKey(item.game)) ? "Change icon for " : "Choose icon for ") + item.game + "…", icon: "image", run: () => pickGameIcon(item.game) },
    item.video && !item.trashed && { label: "Transcode video…", icon: "transcode", disabled: busy, run: () => openTranscode(item.id) },
    "sep",
    item.visible && !item.pending && { label: "Unpublish", icon: "eye-off", disabled: busy, run: () => confirmUnpublish([item.id]) },
    { label: item.trashed ? "Restore" : "Move to Trash", icon: item.trashed ? "restore" : "trash", tone: item.trashed ? "" : "danger", kbd: shortcuts.keys("trash"), disabled: busy, run: () => setTrashed([item.id], !item.trashed) },
  ], { focusFirst: true });
}

/* ---------- Editing ---------- */

function draftEdit() {
  return {
    title: $("displayTitle").value.trim(),
    game: $("game").value.trim(),
    tags: $("tags").value.split(",").map((tag) => tag.trim()).filter(Boolean),
  };
}

function sameEdit(item, edit) {
  return item.title === edit.title && (item.game_override || "") === edit.game
    && item.extra_tags.join("\u0000") === edit.tags.join("\u0000");
}

let savedTimer = 0;
let saving = null;
let saveQueued = false;

function saveLocal() {
  if (saving) {
    saveQueued = true;
    return saving;
  }
  saving = writeDetails().finally(() => {
    saving = null;
    if (saveQueued) {
      saveQueued = false;
      void saveLocal();
    }
  });
  return saving;
}

async function writeDetails() {
  const item = opened();
  if (!item || item.trashed) return;
  const edit = draftEdit();
  if (!edit.title) {
    $("displayTitle").setAttribute("aria-invalid", "true");
    $("saveState").dataset.tone = "error";
    $("saveState").textContent = "A title is required.";
    return;
  }
  $("displayTitle").removeAttribute("aria-invalid");
  if (sameEdit(item, edit)) {
    state.draft = false;
    return;
  }
  window.clearTimeout(savedTimer);
  $("saveState").dataset.tone = "";
  $("saveState").textContent = "Saving…";
  try {
    await api("edit", { id: item.id, edit });
    if (state.open === item.id) state.draft = false;
    if (item.visible) state.stale.add(item.id);
    await refresh();
    if (state.open === item.id) {
      $("saveState").textContent = "Saved";
      savedTimer = window.setTimeout(() => { $("saveState").textContent = ""; }, 1800);
    }
  } catch (error) {
    if (state.open === item.id) {
      $("saveState").dataset.tone = "error";
      $("saveState").textContent = errorMessage(error);
    } else {
      toast(errorMessage(error), { tone: "error" });
    }
  }
}

/* ---------- Actions ---------- */

async function copyLink(id) {
  const epoch = state.epoch;
  try {
    await api("copy_link", { id });
    if (state.epoch !== epoch) return;
    toast("Link copied", { tone: "success" });
    if (state.open === id) {
      const row = $("sharedControls").querySelector(".link-row");
      row.dataset.copied = "";
      window.setTimeout(() => delete row.dataset.copied, 1600);
    }
  } catch (error) {
    if (state.epoch === epoch) toast(errorMessage(error), { tone: "error" });
  }
}

async function run(command, id = state.open, { visibility, silent = false } = {}) {
  const item = byId(id);
  if (!item || state.busy.has(item.id)) return false;
  const fromClip = state.open === item.id && $("clipDialog").open;
  if (command === "publish" && fromClip && !draftEdit().title) {
    $("displayTitle").setAttribute("aria-invalid", "true");
    $("displayTitle").focus();
    return false;
  }
  if (command === "publish" && !state.snapshot.host) {
    if (!silent) openSettings("gallery");
    return false;
  }
  const epoch = state.epoch;
  const chosen = visibility || chosenVisibility(item);
  const renditionEncoder = fromClip && item.video && !item.visible && $("generateQualities").checked ? $("qualityEncoder").value : null;
  const edit = command === "publish" && fromClip ? draftEdit() : null;
  const firstShare = command === "publish" && !item.visible;
  state.busy.set(item.id, command);
  if (fromClip) feedback("detailError", "");
  renderGrid();
  if (fromClip) renderShare(item);
  let ok = false;
  try {
    if (edit && !sameEdit(item, edit)) {
      await api("edit", { id: item.id, edit });
      if (state.open === item.id && state.epoch === epoch) state.draft = false;
    }
    if (state.epoch !== epoch) return false;
    await api(command, { id: item.id, ...(command === "publish" ? { visibility: chosen, renditionEncoder } : {}) });
    if (state.epoch !== epoch) return false;
    ok = true;
    if (command === "publish") state.stale.delete(item.id);
    await refresh();
    const now = byId(item.id);
    if (state.open === item.id) state.chosenVisibility = null;
    if (silent) return true;
    if (command === "retry_cleanup") {
      if (!now?.needs_cleanup) toast("Server cleanup finished.", { tone: "success" });
    } else if (command === "publish" && now?.link) {
      if (firstShare) {
        try {
          await api("copy_link", { id: item.id });
          toast((chosen === "unlisted" ? "Unlisted link ready" : "Shared publicly") + ". Link copied.", { tone: "success" });
        } catch {
          toast("Shared. Copy the link from the capture.", { tone: "success" });
        }
      } else {
        toast("Shared copy updated.", { tone: "success" });
      }
    } else if (command === "unpublish" || (command === "retry" && item.pending === "unpublish")) {
      toast("Unpublished. The link no longer works.", { tone: "success" });
    } else if (now?.link) {
      toast("Publication confirmed. The link is ready.", { tone: "success" });
    }
  } catch (error) {
    if (state.epoch === epoch) {
      await refresh().catch(() => {});
      if (state.open === item.id && $("clipDialog").open) feedback("detailError", errorMessage(error));
      else if (!silent) toast(errorMessage(error), { tone: "error" });
    }
  } finally {
    if (state.epoch === epoch) {
      state.busy.delete(item.id);
      state.progress.delete(item.id);
      renderGrid();
      if (state.open === item.id) renderShare(opened());
    }
  }
  return ok;
}

function share(id, visibility) {
  return run("publish", id, { visibility });
}

function singleShareMenu(id) {
  const item = byId(id);
  if (!item) return;
  if (item.visible) {
    if (canCopyLink(item)) void copyLink(id);
    return;
  }
  if (item.trashed || item.pending || state.busy.has(id)) return;
  const rect = tileFor(id)?.getBoundingClientRect();
  openMenu(rect ? rect.left + 12 : window.innerWidth / 2 - 110, rect ? rect.top + 12 : window.innerHeight / 3, [
    { title: "Share " + item.title },
    { label: "Public, listed in your gallery", icon: "globe", run: () => share(id, "public") },
    { label: "Unlisted, link only", icon: "link", run: () => share(id, "unlisted") },
  ], { focusFirst: true });
}

async function setTrashed(ids, trashed) {
  const epoch = state.epoch;
  const openIndex = state.open && ids.includes(state.open) ? state.visible.indexOf(state.open) : -1;
  let done = 0;
  for (const id of ids) {
    try {
      await api("trash", { id, trashed });
      done++;
    } catch (error) {
      if (state.epoch === epoch) toast(errorMessage(error), { tone: "error" });
    }
  }
  if (state.epoch !== epoch) return;
  for (const id of ids) state.selection.delete(id);
  await refresh();
  if (openIndex >= 0 && $("clipDialog").open && !state.visible.includes(state.open)) {
    const next = state.visible[Math.min(openIndex, state.visible.length - 1)];
    if (next) void openClip(next);
    else closeClip();
  }
  syncSelection();
  if (!done) return;
  const noun = done === 1 ? "Capture" : plural(done, "capture");
  toast(trashed ? noun + " moved to Trash." : noun + " restored.", {
    tone: "success",
    action: { label: "Undo", run: () => setTrashed(ids, !trashed) },
  });
}

function trashSelection() {
  const items = selectedItems();
  if (!items.length || state.bulkBusy || items.some((item) => state.busy.has(item.id))) return;
  void setTrashed(items.map((item) => item.id), state.view !== "trash");
}

function confirmUnpublish(ids) {
  const items = ids.map(byId).filter((item) => item?.visible && !item.pending);
  if (!items.length) return;
  state.confirm = items.map((item) => item.id);
  $("unpublishTitle").textContent = items.length === 1 ? "Unpublish capture?" : "Unpublish " + plural(items.length, "capture") + "?";
  $("unpublishText").textContent = items.length === 1
    ? "The share link stops working. The capture and your edits stay on this PC."
    : "Their share links stop working. The captures and your edits stay on this PC.";
  showDialog("unpublishDialog");
}

async function unpublishConfirmed() {
  const ids = state.confirm || [];
  state.confirm = null;
  $("unpublishDialog").close();
  if (ids.length === 1) {
    await run("unpublish", ids[0]);
    return;
  }
  state.bulkBusy = true;
  renderSelectionBar();
  let done = 0;
  for (const [index, id] of ids.entries()) {
    bulkProgress("Unpublishing " + (index + 1) + " of " + ids.length + "…", index, ids.length);
    if (await run("unpublish", id, { silent: true })) done++;
  }
  state.bulkBusy = false;
  bulkProgress("");
  renderSelectionBar();
  toast("Unpublished " + done + " of " + plural(ids.length, "capture") + ".", { tone: done === ids.length ? "success" : "error" });
}

function openTranscode(id = state.open) {
  const item = byId(id);
  if (!item?.video) return;
  state.transcode = id;
  $("transcodeForm").reset();
  $("transcodeHdrHint").hidden = !(state.open === id && state.openIsHdr);
  inspect(id).then((details) => {
    if (state.transcode === id) $("transcodeHdrHint").hidden = !details.hdr;
  }).catch(() => {});
  showDialog("transcodeDialog");
}

async function transcodeSelected(event) {
  event.preventDefault();
  const item = byId(state.transcode);
  if (!item?.video || state.busy.has(item.id)) return;
  const epoch = state.epoch;
  const options = {
    codec: $("transcodeCodec").value,
    encoder: $("transcodeEncoder").value,
    hdr_to_sdr: $("transcodeHdr").checked,
    target_height: null,
    eight_bit: false,
  };
  $("transcodeDialog").close();
  state.busy.set(item.id, "transcode_capture");
  if (state.open === item.id) {
    feedback("detailError", "");
    renderShare(item);
  }
  renderGrid();
  try {
    const encoder = await api("transcode_capture", { id: item.id, options });
    state.details.delete(item.id);
    if (state.epoch === epoch && encoder) toast("Saved a new copy using " + encoder + ".", { tone: "success" });
  } catch (error) {
    if (state.epoch === epoch) {
      if (state.open === item.id) feedback("detailError", errorMessage(error));
      else toast(errorMessage(error), { tone: "error" });
    }
  } finally {
    if (state.epoch === epoch) {
      state.busy.delete(item.id);
      state.progress.delete(item.id);
      await refresh().catch(() => {});
      if (state.open === item.id) renderShare(opened());
    }
  }
}

/* ---------- Folders, files and scanning ---------- */

async function scan(manual) {
  if (state.scanning || !state.snapshot) return;
  state.scanning = true;
  const epoch = state.epoch;
  $("rescanButton").setAttribute("aria-busy", "true");
  try {
    const result = await api("scan");
    if (state.epoch !== epoch) return;
    if (result.discovered || manual) await refresh();
    const problems = [];
    if (result.skipped) problems.push(plural(result.skipped, "file") + " couldn’t be opened");
    if (result.unavailable_folders) problems.push(plural(result.unavailable_folders, "watched folder") + " unavailable");
    const problemText = problems.join(". ");
    const newProblem = problemText && problemText !== state.scanProblem;
    state.scanProblem = problemText;
    if (manual || result.discovered || newProblem) {
      const messages = [];
      if (result.discovered || manual) messages.push(result.discovered ? plural(result.discovered, "new capture") : "No new captures");
      if (manual || newProblem) messages.push(...problems);
      toast(messages.join(". ") + ".", { tone: problems.length && (manual || newProblem) ? "error" : "info" });
    }
  } catch (error) {
    if (state.epoch === epoch && manual) toast(errorMessage(error), { tone: "error" });
  } finally {
    if (state.epoch === epoch) {
      state.scanning = false;
      $("rescanButton").removeAttribute("aria-busy");
    }
  }
}

async function askFolder() {
  if (!state.snapshot) return;
  try {
    if (await api("pick_folder")) {
      await refresh();
      await scan(true);
    }
  } catch (error) {
    if (state.snapshot) toast(errorMessage(error), { tone: "error" });
  }
}

async function askFiles() {
  if (!state.snapshot) return;
  try {
    const result = await api("pick_files");
    if (!result || !state.snapshot) return;
    await refresh();
    let message = plural(result.discovered, "capture") + " added.";
    if (result.skipped) message += " " + plural(result.skipped, "file") + " couldn’t be added. Choose MP4, WebM, JPEG, PNG or WebP.";
    toast(message, { tone: result.skipped ? "error" : "success" });
  } catch (error) {
    if (state.snapshot) toast(errorMessage(error), { tone: "error" });
  }
}

function showFolder(folder) {
  state.folder = folder.id;
  $("folderPath").textContent = folder.path;
  $("folderGame").value = folder.game || "";
  feedback("folderError", "");
  showDialog("folderDialog");
}

async function removeFolder(id) {
  try {
    await api("remove_folder", { id });
    if ($("folderDialog").open) $("folderDialog").close();
    await refresh();
    toast("Stopped watching the folder.");
  } catch (error) {
    if ($("folderDialog").open) feedback("folderError", errorMessage(error));
    else toast(errorMessage(error), { tone: "error" });
  }
}

async function pickGameIcon(name) {
  try {
    if (await api("pick_game_icon", { game: name })) {
      await refresh();
      toast("Icon saved for " + name + ".", { tone: "success" });
    }
  } catch (error) {
    toast(errorMessage(error), { tone: "error" });
  }
}

/* Games without an icon are looked up on Steam once, unless that is turned off. */
async function findMissingIcons() {
  if (!prefs.autoIcons || state.findingIcons || !state.snapshot) return;
  const missing = gameStats(state.snapshot.items.filter((item) => !item.trashed))
    .filter((game) => !state.icons.has(game.key) && !state.iconsTried.has(game.key));
  if (!missing.length) return;
  for (const game of missing) state.iconsTried.add(game.key);
  const epoch = state.epoch;
  state.findingIcons = true;
  try {
    const result = await api("find_game_icons");
    if (state.epoch === epoch && result?.found) {
      await refresh();
      toast("Found " + plural(result.found, "game icon") + " on Steam.", { tone: "success" });
    }
  } catch {
    // Icons are optional, and each game's menu can look again.
  } finally {
    state.findingIcons = false;
  }
  // Games that appeared while Wisp was looking.
  if (state.epoch === epoch) void findMissingIcons();
}

async function findGameIcon(name) {
  try {
    if (await api("find_game_icon", { game: name })) {
      await refresh();
      toast("Added the Steam icon for " + name + ".", { tone: "success" });
    } else {
      toast("Steam has no game named " + name + ". You can choose an image instead.");
    }
  } catch (error) {
    toast(errorMessage(error), { tone: "error" });
  }
}

async function removeGameIcon(name) {
  try {
    await api("remove_game_icon", { game: name });
    await refresh();
    toast("Removed the icon for " + name + ".");
  } catch (error) {
    toast(errorMessage(error), { tone: "error" });
  }
}

async function lock() {
  state.epoch++;
  state.snapshot = null;
  state.icons = new Map();
  state.busy.clear();
  state.progress.clear();
  state.details.clear();
  state.stale.clear();
  state.selection.clear();
  state.days.clear();
  state.open = null;
  state.focus = null;
  state.anchor = null;
  state.transcode = null;
  state.scanning = false;
  state.bulkBusy = false;
  state.limit = batchSize;
  state.folder = null;
  state.game = "";
  state.kind = "";
  closeMenu(false);
  stopHover();
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  clearPreview();
  $("captureCards").replaceChildren();
  $("folders").replaceChildren();
  $("gameList").replaceChildren();
  $("gameSuggestions").replaceChildren();
  $("settingsFolders").replaceChildren();
  $("settingsGames").replaceChildren();
  $("toasts").replaceChildren();
  $("selectionBar").hidden = true;
  bulkProgress("");
  for (const id of ["editForm", "settingsForm", "folderForm", "bulkForm"]) $(id).reset();
  showKey("", "");
  $("search").value = "";
  syncKind();
  setChoice("sortFilter", "newest");
  for (const id of ["filename", "folderPath", "gameHint", "recordDate", "recordKind", "saveState"]) $(id).textContent = "";
  feedback("detailError", "");
  showOwner();
  $("ownerFields").disabled = true;
  try {
    await api("lock");
  } catch (error) {
    feedback("ownerError", errorMessage(error));
  } finally {
    $("ownerFields").disabled = false;
    $("password").focus();
  }
}

/* ---------- Hover previews ---------- */

const hover = { id: null, timer: 0, video: null };

function startHover(id, media) {
  stopHover();
  const item = byId(id);
  if (!item?.video || !prefs.hoverPlay || reducedMotion.matches || state.busy.has(id)) return;
  hover.id = id;
  const epoch = state.epoch;
  hover.timer = window.setTimeout(async () => {
    try {
      const details = await inspect(id);
      if (hover.id !== id || state.epoch !== epoch || !details.video_url || !media.isConnected) return;
      const video = node("video");
      video.muted = !prefs.hoverSound;
      video.volume = hoverVolume;
      video.playsInline = true;
      video.preload = "auto";
      video.setAttribute("aria-hidden", "true");
      video.addEventListener("playing", () => { video.dataset.playing = ""; }, { once: true });
      video.addEventListener("error", () => video.remove(), { once: true });
      loopByHand(video);
      video.src = details.video_url;
      const line = node("span", "tile-playline");
      line.append(node("span"));
      media.append(video, line);
      hover.video = video;
      trackPlayback(video, line);
      await playHover(video);
    } catch {
      /* The tile keeps its poster. */
    }
  }, 380);
}

/* WebKitGTK can freeze a short clip on its first frames unless it seeks once after starting. */
function nudgeOnStart(video) {
  video.addEventListener("playing", () => { video.currentTime += 0.001; }, { once: true });
}

/* WebKitGTK cuts its own loop short from the second pass on, so previews restart themselves. */
function loopByHand(video) {
  nudgeOnStart(video);
  video.addEventListener("ended", () => {
    video.currentTime = 0;
    void playHover(video);
  });
}

/* Draws how far a preview has played, until its video leaves the page. */
function trackPlayback(video, line) {
  const step = () => {
    if (!video.isConnected) return line.remove();
    const played = video.duration > 0 ? video.currentTime / video.duration : 0;
    line.style.setProperty("--played", String(Math.min(1, played)));
    requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

async function playHover(video) {
  try {
    await video.play();
  } catch (error) {
    // Without a recent click the webview can refuse sound, so keep the preview muted instead.
    if (error?.name === "NotAllowedError" && !video.muted && video === hover.video) {
      video.muted = true;
      await video.play().catch(() => {});
    }
  }
}

function stopHover() {
  window.clearTimeout(hover.timer);
  hover.id = null;
  if (hover.video) {
    hover.video.pause();
    hover.video.removeAttribute("src");
    hover.video.load();
    hover.video.remove();
    hover.video = null;
  }
}

/* ---------- Context menu ---------- */

let menuReturn = null;

function openMenu(x, y, entries, { focusFirst = false, above = false } = {}) {
  const menu = $("contextMenu");
  const host = layerHost();
  if (menu.parentElement !== host) host.append(menu);
  menuReturn = document.activeElement;
  menu.replaceChildren();
  for (const entry of entries) {
    if (!entry) continue;
    if (entry === "sep") {
      if (menu.lastElementChild && !menu.lastElementChild.classList.contains("menu-separator")) menu.append(node("div", "menu-separator"));
      continue;
    }
    if (entry.title) {
      menu.append(node("div", "menu-title", entry.title));
      continue;
    }
    const button = node("button", "menu-item");
    button.type = "button";
    button.setAttribute("role", "menuitem");
    button.tabIndex = -1;
    if (entry.tone) button.dataset.tone = entry.tone;
    button.disabled = Boolean(entry.disabled);
    button.append(icon(entry.icon || "chevron-right"), node("span", "menu-label", entry.label));
    if (entry.kbd) button.append(kbd(entry.kbd));
    button.addEventListener("click", () => { closeMenu(false); entry.run(); });
    menu.append(button);
  }
  if (menu.lastElementChild?.classList.contains("menu-separator")) menu.lastElementChild.remove();
  menu.hidden = false;
  const rect = menu.getBoundingClientRect();
  const left = Math.max(8, Math.min(x, window.innerWidth - rect.width - 8));
  let top = above ? y - rect.height : y;
  if (top + rect.height > window.innerHeight - 8) top = y - rect.height;
  menu.style.setProperty("left", left + "px");
  menu.style.setProperty("top", Math.max(8, top) + "px");
  const first = menu.querySelector(".menu-item:not(:disabled)");
  menu.tabIndex = -1;
  if (focusFirst && first) first.focus();
  else menu.focus({ preventScroll: true });
}

function closeMenu(restore = true) {
  const menu = $("contextMenu");
  if (menu.hidden) return;
  menu.hidden = true;
  menu.replaceChildren();
  if (restore && menuReturn?.isConnected) menuReturn.focus({ preventScroll: true });
  menuReturn = null;
}

function tileMenu(id, x, y, focusFirst = false) {
  if (state.selection.size > 1 && state.selection.has(id)) {
    selectionMenu(x, y, focusFirst);
    return;
  }
  const item = byId(id);
  if (!item) return;
  const busy = state.busy.has(id);
  const published = Boolean(item.visible);
  const shareable = !published && !item.trashed && !item.pending;
  openMenu(x, y, [
    { title: item.title },
    { label: "Open", icon: "eye", kbd: "Enter", run: () => openClip(id) },
    shareable && { label: "Share publicly", icon: "globe", kbd: shortcuts.keys("share"), disabled: busy, run: () => share(id, "public") },
    shareable && { label: "Share unlisted", icon: "link", disabled: busy, run: () => share(id, "unlisted") },
    item.link && { label: "Copy link", icon: "copy", kbd: shortcuts.keys("copy"), disabled: !canCopyLink(item), run: () => copyLink(id) },
    "sep",
    { label: state.selection.has(id) ? "Deselect" : "Select", icon: "select", kbd: shortcuts.keys("select"), run: () => toggleSelect(id) },
    !item.trashed && { label: "Rename", icon: "pencil", kbd: shortcuts.keys("rename"), run: () => openClip(id).then(focusTitle) },
    item.game && state.game !== gameKey(item.game) && { label: "Show only " + item.game, icon: "gamepad", run: () => setGame(gameKey(item.game)) },
    item.video && !item.trashed && { label: "Transcode video…", icon: "transcode", disabled: busy, run: () => openTranscode(id) },
    "sep",
    published && !item.pending && { label: "Unpublish", icon: "eye-off", disabled: busy, run: () => confirmUnpublish([id]) },
    { label: item.trashed ? "Restore" : "Move to Trash", icon: item.trashed ? "restore" : "trash", tone: item.trashed ? "" : "danger", kbd: shortcuts.keys("trash"), disabled: busy, run: () => setTrashed([id], !item.trashed) },
  ], { focusFirst });
}

function selectionMenu(x, y, focusFirst = false) {
  const items = selectedItems();
  if (!items.length || state.bulkBusy) return;
  const inTrash = state.view === "trash";
  const shareable = items.filter((item) => !item.visible && !item.pending && !item.trashed);
  const published = items.filter((item) => item.visible && !item.pending);
  openMenu(x, y, [
    { title: items.length + " selected" },
    !inTrash && shareable.length && { label: "Share publicly", icon: "globe", run: () => bulkShare("public") },
    !inTrash && shareable.length && { label: "Share unlisted", icon: "link", run: () => bulkShare("unlisted") },
    !inTrash && { label: "Set game and tags…", icon: "tag", run: openBulkDialog },
    "sep",
    published.length && !inTrash && { label: "Unpublish " + published.length, icon: "eye-off", run: () => confirmUnpublish(published.map((item) => item.id)) },
    { label: inTrash ? "Restore" : "Move to Trash", icon: inTrash ? "restore" : "trash", tone: inTrash ? "" : "danger", kbd: shortcuts.keys("trash"), run: trashSelection },
    "sep",
    { label: "Clear selection", icon: "x", kbd: "Esc", run: clearSelection },
  ], { focusFirst });
}

$("contextMenu").addEventListener("keydown", (event) => {
  const items = [...$("contextMenu").querySelectorAll(".menu-item:not(:disabled)")];
  const index = items.indexOf(document.activeElement);
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    items[(index + step + items.length) % items.length]?.focus();
  } else if (event.key === "Home") {
    event.preventDefault();
    items[0]?.focus();
  } else if (event.key === "End") {
    event.preventDefault();
    items.at(-1)?.focus();
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    closeMenu();
  } else if (event.key === "Tab") {
    event.preventDefault();
    closeMenu();
  }
  event.stopPropagation();
});

document.addEventListener("pointerdown", (event) => {
  if (!$("contextMenu").hidden && !$("contextMenu").contains(event.target)) closeMenu(false);
}, true);
window.addEventListener("blur", () => { closeMenu(false); stopHover(); });
window.addEventListener("resize", () => closeMenu(false));
document.addEventListener("scroll", () => closeMenu(false), true);

/* ---------- Settings ---------- */

function openSettings(section = state.settingsSection) {
  if (!state.snapshot) return;
  closeMenu(false);
  const wasOpen = $("settingsDialog").open;
  if (!wasOpen) fillGalleryForm();
  showSection(section);
  renderSettingsLists();
  showDialog("settingsDialog");
  if (!wasOpen) $("tab-" + section).focus();
}

function showSection(section) {
  state.settingsSection = section;
  for (const tab of $("settingsTabs").querySelectorAll('[role="tab"]')) {
    const on = tab.dataset.section === section;
    tab.setAttribute("aria-selected", String(on));
    tab.tabIndex = on ? 0 : -1;
    $(tab.getAttribute("aria-controls")).hidden = !on;
  }
}

function renderSettingsLists() {
  renderSettingsFolders();
  renderSettingsGames();
  renderConnectionState();
}

function renderSettingsFolders() {
  const list = $("settingsFolders");
  const folders = state.snapshot?.folders ?? [];
  list.replaceChildren();
  if (!folders.length) {
    list.append(node("li", "setting-empty", "No watched folders yet. Add the folder your recorder saves to."));
    return;
  }
  for (const folder of folders) {
    const row = node("li", "setting-item");
    const text = node("div", "setting-item-text");
    text.append(node("strong", "", folderName(folder)), node("small", "filename", folder.path));
    const meta = node("span", "setting-item-meta", folder.game ? "Default game: " + folder.game : "Game from file names");
    const remove = node("button", "icon-button");
    remove.type = "button";
    remove.setAttribute("aria-label", "Stop watching " + folderName(folder));
    remove.title = "Stop watching";
    remove.append(icon("x"));
    remove.addEventListener("click", () => removeFolder(folder.id));
    row.append(icon("folder"), text, meta, textButton("Edit", { variant: "ghost", run: () => showFolder(folder) }), remove);
    list.append(row);
  }
}

function renderSettingsGames() {
  const list = $("settingsGames");
  const games = gameStats((state.snapshot?.items ?? []).filter((item) => !item.trashed));
  list.replaceChildren();
  if (!games.length) {
    list.append(node("li", "setting-empty", "Games appear here once your captures have one. Wisp reads it from the file name or the folder’s default game."));
    return;
  }
  for (const game of games) {
    const hasIcon = state.icons.has(game.key);
    const row = node("li", "setting-item");
    const text = node("div", "setting-item-text");
    text.append(node("strong", "", game.name), node("small", "", plural(game.count, "capture")));
    row.append(gameMark(game.name, "large"), text);
    if (hasIcon) row.append(textButton("Remove", { variant: "ghost", run: () => removeGameIcon(game.name) }));
    else row.append(textButton("Find on Steam", { variant: "ghost", run: () => findGameIcon(game.name) }));
    row.append(textButton(hasIcon ? "Change icon" : "Choose icon", { iconName: "image", run: () => pickGameIcon(game.name) }));
    list.append(row);
  }
}

function renderShortcuts() {
  $("shortcutList").replaceChildren(...shortcuts.groups.map((group) => {
    const section = node("section", "shortcut-group");
    const list = node("dl", "shortcut-list");
    list.append(...group.items.map(shortcutRow));
    section.append(node("h4", "", group.title), list);
    return section;
  }));
  $("resetShortcuts").disabled = !shortcuts.anyCustom();
  $("searchKey").textContent = shortcutText("search");
  $("trashKey").textContent = shortcutText("trash");
  $("soundKeyHint").textContent = shortcutText("sound");
  $("settingsButton").title = "Settings (" + shortcutText("settings") + ")";
}

function shortcutRow(item) {
  const row = node("div", "shortcut-row");
  const cell = node("dd");
  if (item.id) {
    if (shortcuts.isCustom(item.id)) {
      const reset = node("button", "icon-button");
      reset.type = "button";
      reset.dataset.reset = item.id;
      reset.title = "Restore the default";
      reset.setAttribute("aria-label", "Restore the default shortcut for " + item.label);
      reset.append(icon("restore"));
      cell.append(reset);
    }
    const change = node("button", "shortcut-change");
    change.type = "button";
    change.dataset.shortcut = item.id;
    change.setAttribute("aria-label", item.label + ": " + shortcutText(item.id) + ". Change shortcut");
    change.append(kbd(shortcuts.keys(item.id)));
    cell.append(change);
  } else {
    cell.append(kbd(item.keys));
  }
  row.append(node("dt", "", item.label), cell);
  return row;
}

/* The shortcut waiting for a new key press. */
let recording = null;

function startRecording(button) {
  stopRecording();
  recording = { id: button.dataset.shortcut, button };
  feedback("shortcutError", "");
  button.dataset.recording = "";
  button.textContent = "Press keys…";
  button.setAttribute("aria-label", "Press the new shortcut, or Escape to cancel");
  button.addEventListener("blur", () => { if (recording?.button === button) stopRecording(); });
  button.focus();
}

function stopRecording({ focus = false } = {}) {
  if (!recording) return;
  const { id } = recording;
  recording = null;
  feedback("shortcutError", "");
  shortcutsChanged();
  if (focus) $("shortcutList").querySelector('[data-shortcut="' + id + '"]')?.focus();
}

function shortcutsChanged() {
  renderShortcuts();
  syncPrefs();
}

function recordKey(event) {
  if (!recording || event.key === "Tab") return;
  event.preventDefault();
  event.stopPropagation();
  if (event.key === "Escape") return stopRecording({ focus: true });
  const value = shortcuts.combo(event);
  if (!value) return;
  const shown = shortcuts.parts(value).map(keyName).join("+");
  if (shortcuts.reserved(value)) return feedback("shortcutError", shown + " is built in. Press different keys.");
  const owner = shortcuts.owner(recording.id, value);
  if (owner) return feedback("shortcutError", shown + " is already used by “" + owner + "”. Press different keys, or change that one first.");
  shortcuts.set(recording.id, value);
  stopRecording({ focus: true });
}

/* Gallery connection */

function renderConnectionState() {
  const host = state.snapshot?.host;
  $("connectionDot").dataset.state = host ? "ok" : "off";
  $("connectionTitle").textContent = host ? "Gallery connection saved" : "Not connected";
  let detail = "Wisp uploads the captures you share to a gallery you host: on this PC, on another computer, or on a rented server (VPS).";
  if (host) detail = "Uploads go to " + host.user + "@" + host.host + ":" + host.port + ". Share links start with " + host.public_url + ".";
  $("connectionDetail").textContent = detail;
}

function fillGalleryForm() {
  const host = state.snapshot?.host;
  $("host").value = host?.host || "";
  $("port").value = String(host?.port || 2222);
  $("account").value = host?.user || "wisp-publisher";
  $("fingerprint").value = host?.fingerprint || "";
  $("publicUrl").value = host?.public_url || "";
  $("setupCode").value = "";
  setCodeState("", "");
  $("manualFields").open = Boolean(host);
  $("connectionResult").hidden = true;
  feedback("settingsError", "");
  void loadKey(host?.key_path || "");
}

function showKey(path, publicKey, problem = "") {
  $("keyPath").value = path;
  $("keyPathText").textContent = path ? "Key file: " + path : "";
  $("keyBox").hidden = !publicKey;
  $("publicKey").textContent = publicKey || "";
  $("createKey").hidden = Boolean(path);
  $("keyButton").textContent = path ? "Choose a different key…" : "Use an existing key…";
  $("keyIntro").textContent = problem || (path
    ? "Copy this key. Your gallery’s setup asks for it in step 2."
    : "Your gallery’s setup asks for this key. It lets this PC upload to your gallery, and nothing else.");
  $("keyIntro").dataset.tone = problem ? "error" : "";
}

async function loadKey(path) {
  showKey(path, "");
  if (!path) return;
  try {
    const publicKey = await api("publisher_public_key", { path });
    if ($("keyPath").value === path) showKey(path, publicKey);
  } catch (error) {
    if ($("keyPath").value === path) showKey(path, "", "Wisp couldn’t read the public half of this key. " + errorMessage(error));
  }
}

function setCodeState(tone, text) {
  $("setupCodeState").dataset.tone = tone;
  $("setupCodeState").textContent = text;
}

function parseSetupCode(text) {
  const match = /wisp-setup:([A-Za-z0-9_-]+={0,2})/i.exec(text.replace(/\s+/g, ""));
  if (!match) return null;
  let encoded = match[1].replace(/=+$/, "").replace(/-/g, "+").replace(/_/g, "/");
  while (encoded.length % 4) encoded += "=";
  let data;
  try {
    const bytes = Uint8Array.from(atob(encoded), (char) => char.charCodeAt(0));
    data = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
  const port = Number(data?.port);
  if (typeof data?.host !== "string" || !data.host.trim() || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  const text_ = (value) => typeof value === "string" ? value.trim() : "";
  return {
    host: data.host.trim(),
    port,
    user: text_(data.user) || "wisp-publisher",
    fingerprint: text_(data.fingerprint),
    gallery: text_(data.gallery),
  };
}

function applySetupCode() {
  const text = $("setupCode").value.trim();
  if (!text) {
    setCodeState("", "");
    return;
  }
  const code = parseSetupCode(text);
  if (!code) {
    setCodeState("error", "That isn’t a complete setup code. Copy the whole line that starts with wisp-setup:");
    return;
  }
  $("host").value = code.host;
  $("port").value = String(code.port);
  $("account").value = code.user;
  if (code.fingerprint) $("fingerprint").value = code.fingerprint;
  if (code.gallery) $("publicUrl").value = code.gallery;
  $("connectionResult").hidden = true;
  feedback("settingsError", "");
  setCodeState("ok", "Found your host at " + code.host + ". Test the connection, then save it.");
}

function gallerySettings() {
  return {
    host: $("host").value.trim(),
    port: Number($("port").value),
    user: $("account").value.trim(),
    key_path: $("keyPath").value,
    fingerprint: $("fingerprint").value.trim(),
    public_url: $("publicUrl").value.trim(),
  };
}

function checkGallerySettings(settings) {
  let problem = null;
  if (!settings.key_path) problem = ["createKey", "Create a key or choose one in step 1."];
  else if (!settings.host) problem = ["setupCode", "Paste the setup code from step 3."];
  else if (!settings.fingerprint) problem = ["fingerprint", "Enter the server fingerprint setup printed, or read it from the host."];
  else if (!settings.public_url) problem = ["publicUrl", "Enter the gallery address."];
  if (!problem) return true;
  const [field, message] = problem;
  if ($("manualFields").contains($(field))) $("manualFields").open = true;
  feedback("settingsError", message);
  $(field).focus();
  return false;
}

function showConnectionResult(lines) {
  const box = $("connectionResult");
  const icons = { ok: "check-circle", warn: "alert", error: "x-circle", busy: "refresh" };
  box.replaceChildren(...lines.map(([tone, text]) => {
    const line = node("p", "check-line");
    line.dataset.tone = tone;
    line.append(icon(icons[tone]), node("span", "", text));
    return line;
  }));
  box.hidden = false;
}

async function testConnection() {
  const settings = gallerySettings();
  feedback("settingsError", "");
  if (!checkGallerySettings(settings)) return;
  const button = $("testConnection");
  button.disabled = true;
  button.setAttribute("aria-busy", "true");
  showConnectionResult([["busy", "Connecting to " + settings.user + "@" + settings.host + ":" + settings.port + "…"]]);
  try {
    const result = await api("test_connection", { settings });
    const address = settings.public_url;
    const gallery = {
      ok: ["ok", "Your gallery answered at " + address + "."],
      reachable: ["warn", address + " answered. Open it in a browser to make sure it shows your gallery."],
      unexpected: ["warn", address + " answered, but it doesn’t look like a Wisp gallery. Check the address and port."],
      unreachable: address.startsWith("https:")
        ? ["warn", "This PC couldn’t reach " + address + ". Check the domain’s DNS record and ports 80 and 443. Some home routers can’t open their own public address, so also try it on a phone using mobile data."]
        : ["error", "Nothing answered at " + address + ". Check that the gallery is running and that this PC can reach it."],
    }[result.gallery];
    showConnectionResult([["ok", "Uploads work. Wisp signed in and found the gallery folders."], gallery]);
  } catch (error) {
    showConnectionResult([
      ["error", errorMessage(error)],
      ["warn", "Check that setup finished, that the gallery computer is on, and that the address and upload port match the setup code."],
    ]);
  } finally {
    button.disabled = false;
    button.removeAttribute("aria-busy");
  }
}

async function readFingerprint() {
  const host = $("host").value.trim();
  const port = Number($("port").value);
  if (!host) {
    feedback("settingsError", "Enter the host address first.");
    $("host").focus();
    return;
  }
  $("fetchFingerprint").disabled = true;
  try {
    $("fingerprint").value = await api("probe_fingerprint", { host, port });
    feedback("settingsError", "");
    toast("Compare this fingerprint with the one setup printed before you save.");
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  } finally {
    $("fetchFingerprint").disabled = false;
  }
}

/* ---------- Event wiring ---------- */

$("ownerForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const password = $("password").value;
  if (!state.initialized) {
    if (password.length < 12) {
      feedback("ownerError", "Use at least 12 characters.");
      $("password").focus();
      return;
    }
    if (password !== $("confirmPassword").value) {
      feedback("ownerError", "The passwords don’t match.");
      $("confirmPassword").focus();
      return;
    }
  }
  $("ownerFields").disabled = true;
  feedback("ownerError", "");
  try {
    await api(state.initialized ? "unlock" : "create_owner", { password });
    state.initialized = true;
    $("password").value = "";
    $("confirmPassword").value = "";
    setReveal(false);
    await openLibrary();
  } catch (error) {
    feedback("ownerError", errorMessage(error));
    $("ownerFields").disabled = false;
    $("password").select();
  }
});
$("revealPassword").addEventListener("click", () => setReveal($("password").type === "password"));
$("password").addEventListener("input", updateLengthRule);
for (const id of ["password", "confirmPassword"]) {
  $(id).addEventListener("keydown", updateCaps);
  $(id).addEventListener("keyup", updateCaps);
}

$("lockButton").addEventListener("click", lock);
$("settingsLock").addEventListener("click", lock);
$("settingsButton").addEventListener("click", () => openSettings("general"));
$("hostStatus").addEventListener("click", () => openSettings("gallery"));
$("setupBannerButton").addEventListener("click", () => openSettings("gallery"));
$("setupBannerDismiss").addEventListener("click", () => {
  storageSet("wisp.setupBannerHidden", "1");
  renderSetupBanner();
});
$("sections").addEventListener("click", (event) => {
  const button = event.target.closest("[data-view]");
  if (button) setView(button.dataset.view);
});
$("kindFilter").addEventListener("click", (event) => {
  const button = event.target.closest("[data-kind]");
  if (button) setKind(button.dataset.kind);
});
$("gameChip").addEventListener("click", () => setGame(""));
$("search").addEventListener("input", changeFilters);
$("search").addEventListener("keydown", (event) => {
  if (event.key === "Escape" && $("search").value) {
    event.preventDefault();
    event.stopPropagation();
    $("search").value = "";
    changeFilters();
  } else if (event.key === "ArrowDown" && state.visible.length) {
    event.preventDefault();
    focusTile(state.visible[0]);
  }
});
$("searchClear").addEventListener("click", () => {
  $("search").value = "";
  changeFilters();
  $("search").focus();
});
$("clearFilters").addEventListener("click", clearFilters);
$("sortFilter").addEventListener("change", changeFilters);
$("tileSize").addEventListener("input", () => {
  applyTileSize();
  storageSet("wisp.tileSize", $("tileSize").value);
});
$("soundToggle").addEventListener("click", () => setHoverSound(!prefs.hoverSound));
$("folderButton").addEventListener("click", askFolder);
$("settingsAddFolder").addEventListener("click", askFolder);
$("fileButton").addEventListener("click", askFiles);
$("rescanButton").addEventListener("click", () => void scan(true));

const grid = $("captureCards");
grid.addEventListener("click", (event) => {
  const day = event.target.closest("[data-day]");
  if (day) {
    toggleDay(day.dataset.day);
    return;
  }
  if (event.target.closest("[data-sound]")) {
    setHoverSound(!prefs.hoverSound);
    return;
  }
  const check = event.target.closest("[data-check]");
  if (check) {
    if (event.shiftKey) rangeSelect(check.dataset.check);
    else toggleSelect(check.dataset.check);
    return;
  }
  const hit = event.target.closest("[data-capture]");
  if (!hit) return;
  const id = hit.dataset.capture;
  focusTile(id, { focus: false });
  if (event.shiftKey) rangeSelect(id);
  else if (event.ctrlKey || event.metaKey || state.selection.size) toggleSelect(id);
  else void openClip(id);
});
grid.addEventListener("contextmenu", (event) => {
  const entry = event.target.closest(".tile");
  if (!entry) return;
  event.preventDefault();
  tileMenu(entry.dataset.id, event.clientX, event.clientY);
});
grid.addEventListener("pointerover", (event) => {
  const entry = event.target.closest(".tile");
  if (!entry || entry.dataset.id === hover.id || event.pointerType !== "mouse") return;
  startHover(entry.dataset.id, entry.querySelector(".tile-media"));
});
grid.addEventListener("pointerout", (event) => {
  const entry = event.target.closest(".tile");
  if (entry && !entry.contains(event.relatedTarget)) stopHover();
});
document.addEventListener("visibilitychange", () => { if (document.hidden) stopHover(); });
new IntersectionObserver((entries) => {
  if (entries.some((entry) => entry.isIntersecting) && state.visible.length > state.limit) {
    state.limit += batchSize;
    renderGrid();
  }
}, { root: $("library"), rootMargin: "800px" }).observe($("loadMore"));

$("selectionClear").addEventListener("click", clearSelection);
$("bulkShare").addEventListener("click", bulkShareMenu);
$("bulkOrganize").addEventListener("click", openBulkDialog);
$("bulkUnpublish").addEventListener("click", () => confirmUnpublish(selectedItems().map((item) => item.id)));
$("bulkTrash").addEventListener("click", trashSelection);
$("bulkForm").addEventListener("submit", bulkOrganize);

/* Clip window */

let clipPointer = null;
$("clipDialog").addEventListener("pointerdown", (event) => { clipPointer = event.target; });
$("clipDialog").addEventListener("click", (event) => {
  const outside = (target) => target === $("clipDialog") || target === $("clipFrame");
  if (outside(event.target) && outside(clipPointer)) closeClip();
  clipPointer = null;
});
$("clipDialog").addEventListener("cancel", () => {
  if (state.draft) void saveLocal();
});
$("clipDialog").addEventListener("close", () => {
  const id = state.open;
  state.open = null;
  clearPreview();
  closeMenu(false);
  if (id && state.visible.includes(id)) focusTile(id);
  else $("library").focus({ preventScroll: true });
});
$("clipDialog").addEventListener("keydown", (event) => {
  if (event.defaultPrevented || typing(event.target) || event.target.closest(".wisp-player, .menu")) return;
  const is = (id) => shortcuts.matches(id, event);
  const plain = !(event.altKey || event.ctrlKey || event.metaKey);
  const video = $("preview").querySelector("video");
  // Space still presses a focused control.
  const pressing = event.key === " " && event.target.closest("button, summary, a, label");
  if (plain && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
    event.preventDefault();
    stepClip(event.key === "ArrowLeft" ? -1 : 1);
  } else if (is("play") && video && !pressing) {
    event.preventDefault();
    if (video.paused) video.play().catch(() => {});
    else video.pause();
  } else if (is("sound") && video) {
    event.preventDefault();
    video.muted = !video.muted;
  } else if (is("rename")) {
    event.preventDefault();
    focusTitle();
  } else if (is("trash")) {
    const item = opened();
    if (item && !state.busy.has(item.id)) {
      event.preventDefault();
      void setTrashed([item.id], !item.trashed);
    }
  } else if (is("copy")) {
    const item = opened();
    if (canCopyLink(item)) {
      event.preventDefault();
      void copyLink(item.id);
    }
  }
});
$("clipClose").addEventListener("click", closeClip);
$("clipPrev").addEventListener("click", () => stepClip(-1));
$("clipNext").addEventListener("click", () => stepClip(1));
$("clipMore").addEventListener("click", clipMenu);
$("gameMarkButton").addEventListener("click", () => {
  const item = opened();
  if (item?.game) void pickGameIcon(item.game);
});
$("editForm").addEventListener("input", () => { state.draft = true; });
$("editForm").addEventListener("change", (event) => {
  if (event.target.closest("#displayTitle, #game, #tags")) void saveLocal();
});
$("editForm").addEventListener("submit", (event) => {
  event.preventDefault();
  void saveLocal();
  document.activeElement?.blur?.();
  $("captureView").focus({ preventScroll: true });
});
$("editForm").addEventListener("keydown", (event) => {
  if (event.key === "Escape" && event.target.closest(".title-field, .prop-field")) {
    event.preventDefault();
    event.stopPropagation();
    state.draft = false;
    renderDetails(true);
    $("captureView").focus({ preventScroll: true });
  }
});
$("sharePublic").addEventListener("click", () => share(state.open, "public"));
$("shareUnlisted").addEventListener("click", () => share(state.open, "unlisted"));
for (const radio of document.querySelectorAll('input[name="visibility"]')) {
  radio.addEventListener("change", () => {
    state.chosenVisibility = radio.value;
    renderShare(opened());
  });
}
$("publishButton").addEventListener("click", () => run("publish"));
$("generateQualities").addEventListener("change", () => renderShare(opened()));
$("transcodeButton").addEventListener("click", () => openTranscode());
$("transcodeForm").addEventListener("submit", transcodeSelected);
$("retryButton").addEventListener("click", () => run("retry"));
$("cleanupButton").addEventListener("click", () => run("retry_cleanup"));
$("unpublishButton").addEventListener("click", () => confirmUnpublish([state.open]));
$("confirmUnpublish").addEventListener("click", () => void unpublishConfirmed());
$("copyButton").addEventListener("click", () => { if (state.open) void copyLink(state.open); });
$("trashButton").addEventListener("click", () => {
  const item = opened();
  if (item) void setTrashed([item.id], !item.trashed);
});

/* Settings */

$("settingsTabs").addEventListener("click", (event) => {
  const tab = event.target.closest('[role="tab"]');
  if (tab) showSection(tab.dataset.section);
});
$("settingsTabs").addEventListener("keydown", (event) => {
  const tabs = [...$("settingsTabs").querySelectorAll('[role="tab"]')];
  const index = tabs.indexOf(document.activeElement);
  let next = null;
  if (event.key === "ArrowDown" || event.key === "ArrowRight") next = tabs[(index + 1) % tabs.length];
  else if (event.key === "ArrowUp" || event.key === "ArrowLeft") next = tabs[(index - 1 + tabs.length) % tabs.length];
  else if (event.key === "Home") next = tabs[0];
  else if (event.key === "End") next = tabs.at(-1);
  if (!next) return;
  event.preventDefault();
  showSection(next.dataset.section);
  next.focus();
});
$("zoomIn").addEventListener("click", () => stepZoom(1));
$("zoomOut").addEventListener("click", () => stepZoom(-1));
$("zoomReset").addEventListener("click", () => void applyZoom(1));
$("prefHoverPlay").addEventListener("change", () => {
  prefs.hoverPlay = $("prefHoverPlay").checked;
  storageSet("wisp.hoverPlay", prefs.hoverPlay ? "1" : "0");
  if (!prefs.hoverPlay) stopHover();
});
$("prefHoverSound").addEventListener("change", () => setHoverSound($("prefHoverSound").checked));
$("prefAutoplay").addEventListener("change", () => {
  prefs.autoplay = $("prefAutoplay").checked;
  storageSet("wisp.autoplay", prefs.autoplay ? "1" : "0");
});
$("prefAutoIcons").addEventListener("change", () => {
  prefs.autoIcons = $("prefAutoIcons").checked;
  storageSet("wisp.autoIcons", prefs.autoIcons ? "1" : "0");
  if (prefs.autoIcons) {
    state.iconsTried.clear();
    void findMissingIcons();
  }
});
for (const button of document.querySelectorAll("[data-copy]")) {
  button.addEventListener("click", () => copyText(button.previousElementSibling.textContent.trim(), "Command copied"));
}
for (const choice of document.querySelectorAll('input[name="hostKind"]')) {
  choice.addEventListener("change", () => {
    for (const guide of document.querySelectorAll(".host-guide")) guide.hidden = guide.dataset.host !== choice.value;
  });
}
$("copyPublicKey").addEventListener("click", () => copyText($("publicKey").textContent.trim(), "Key copied"));
$("createKey").addEventListener("click", async () => {
  $("createKey").disabled = true;
  feedback("settingsError", "");
  try {
    const key = await api("create_publisher_key");
    showKey(key.path, key.public_key);
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  } finally {
    $("createKey").disabled = false;
  }
});
$("keyButton").addEventListener("click", async () => {
  feedback("settingsError", "");
  try {
    const path = await api("pick_ssh_key");
    if (path) await loadKey(path);
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  }
});
$("setupCode").addEventListener("input", applySetupCode);
$("fetchFingerprint").addEventListener("click", readFingerprint);
$("testConnection").addEventListener("click", testConnection);
$("settingsForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const settings = gallerySettings();
  feedback("settingsError", "");
  if (!checkGallerySettings(settings)) return;
  $("saveSettings").disabled = true;
  try {
    await api("save_settings", { settings });
    await refresh();
    renderConnectionState();
    setCodeState("", "");
    toast("Gallery connection saved. You can share captures now.", { tone: "success" });
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  } finally {
    $("saveSettings").disabled = false;
  }
});

window.addEventListener("keydown", recordKey, true);
$("shortcutList").addEventListener("click", (event) => {
  const change = event.target.closest("[data-shortcut]");
  const reset = event.target.closest("[data-reset]");
  if (change) startRecording(change);
  else if (reset) {
    const taken = shortcuts.reset(reset.dataset.reset);
    shortcutsChanged();
    feedback("shortcutError", taken ? "The default is already used by “" + taken + "”. Change that one first." : "");
  }
});
$("resetShortcuts").addEventListener("click", () => {
  shortcuts.resetAll();
  feedback("shortcutError", "");
  shortcutsChanged();
});
$("settingsDialog").addEventListener("close", () => stopRecording());

/* Dialogs */

$("folderForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  try {
    await api("folder_rule", { id: state.folder, game: $("folderGame").value });
    $("folderDialog").close();
    await refresh();
  } catch (error) {
    feedback("folderError", errorMessage(error));
  }
});
$("removeFolder").addEventListener("click", () => void removeFolder(state.folder));
for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => $(button.dataset.close).close());
}
for (const dialog of document.querySelectorAll("dialog")) {
  dialog.addEventListener("close", () => {
    if ($("contextMenu").parentElement === dialog) closeMenu(false);
    rehomeLayers();
  });
}
for (const dialog of [$("settingsDialog"), $("bulkDialog"), $("folderDialog"), $("transcodeDialog"), $("unpublishDialog")]) {
  // Close on a backdrop click only when the press also started there, so text selection drags stay open.
  let pressed = null;
  dialog.addEventListener("pointerdown", (event) => { pressed = event.target; });
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog && pressed === dialog) dialog.close();
    pressed = null;
  });
}

/* Keyboard */

document.addEventListener("keydown", (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
  const step = zoomKey(event);
  if (step === null) return;
  event.preventDefault();
  event.stopPropagation();
  if (step === 0) void applyZoom(1);
  else stepZoom(step);
}, true);

let wheelZoom = 0;
let wheelTimer = 0;
window.addEventListener("wheel", (event) => {
  if (!event.ctrlKey) return;
  event.preventDefault();
  wheelZoom += event.deltaY;
  window.clearTimeout(wheelTimer);
  wheelTimer = window.setTimeout(() => { wheelZoom = 0; }, 240);
  if (Math.abs(wheelZoom) < 40) return;
  stepZoom(wheelZoom < 0 ? 1 : -1);
  wheelZoom = 0;
}, { passive: false });

document.addEventListener("keydown", (event) => {
  if ($("workspace").hidden || !state.snapshot) return;
  const mod = event.ctrlKey || event.metaKey;
  const is = (id) => shortcuts.matches(id, event);
  if (is("settings") && (mod || !typing(event.target))) {
    event.preventDefault();
    if ($("settingsDialog").open) $("settingsDialog").close();
    else if (!document.querySelector("dialog[open]")) openSettings();
    return;
  }
  if (document.querySelector("dialog[open]") || !$("contextMenu").hidden) return;
  if (event.key === "Escape") {
    if (typing(event.target)) event.target.blur();
    else if (state.selection.size) clearSelection();
    return;
  }
  if (typing(event.target) || event.altKey) return;
  if (event.target.closest?.(".wisp-player")) return;
  const key = event.key;
  const current = focusedTileId();
  if (is("selectAll")) {
    event.preventDefault();
    selectAll();
  } else if (is("search")) {
    event.preventDefault();
    $("search").focus();
    $("search").select();
  } else if (!mod && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(key)
    && (event.target === document.body || event.target.closest(".library"))) {
    event.preventDefault();
    moveFocus(key, event.shiftKey);
  } else if (is("sound")) {
    event.preventDefault();
    setHoverSound(!prefs.hoverSound, true);
  } else if (is("select") && current) {
    event.preventDefault();
    toggleSelect(current);
  } else if (is("share") && (state.selection.size || current)) {
    event.preventDefault();
    if (state.selection.size) bulkShareMenu();
    else singleShareMenu(current);
  } else if (is("copy") && current && !state.selection.size) {
    const item = byId(current);
    if (canCopyLink(item)) {
      event.preventDefault();
      void copyLink(current);
    }
  } else if (is("trash")) {
    if (state.selection.size) {
      event.preventDefault();
      trashSelection();
    } else if (current && !state.busy.has(current)) {
      event.preventDefault();
      void setTrashed([current], state.view !== "trash");
    }
  } else if (is("rename") && current && !byId(current)?.trashed) {
    event.preventDefault();
    void openClip(current).then(focusTitle);
  } else if (!mod && (key === "ContextMenu" || (event.shiftKey && key === "F10")) && (current || state.selection.size)) {
    event.preventDefault();
    const id = current ?? [...state.selection][0];
    const rect = tileFor(id)?.getBoundingClientRect();
    tileMenu(id, rect ? rect.left + 24 : 200, rect ? rect.top + 24 : 200, true);
  }
});

window.setInterval(() => scan(false), 6000);
void start();
