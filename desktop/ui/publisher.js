"use strict";

const $ = (id) => document.getElementById(id);
const tauri = window.__TAURI__;
const pageSize = 15;
const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const state = {
  snapshot: null,
  initialized: false,
  epoch: 0,
  refresh: 0,
  view: "recent",
  page: 1,
  selected: null,
  folder: null,
  draft: false,
  chosenVisibility: false,
  scanning: false,
  busy: new Map(),
  progress: new Map(),
};

const labels = { recent: "Recent captures", published: "Published captures", trash: "Trash" };
const phases = {
  checking: "Checking capture and connection…",
  preparing: "Preparing the thumbnail…",
  uploading: "Uploading to the gallery",
  committing: "Committing the change…",
  confirming: "Checking the hosted copy…",
  cleanup: "Cleaning the staging directory…",
};
const pendingLabels = {
  publish: "Publication pending",
  update: "Publication update pending",
  unpublish: "Unpublish pending. The link may still open.",
};

function api(command, args) {
  return tauri.core.invoke(command, args);
}

function node(tag, className, content) {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (content !== undefined) element.textContent = content;
  return element;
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

function marked(items) {
  return items.filter((item) => {
    if (state.view === "trash") return item.trashed;
    if (item.trashed) return false;
    return state.view !== "published" || item.visible || item.pending;
  });
}

function selected() {
  return state.snapshot?.items.find((item) => item.id === state.selected);
}

function capitalize(text) {
  return text ? text[0].toUpperCase() + text.slice(1) : "";
}

function itemStatus(item) {
  if (state.busy.has(item.id)) {
    const phase = state.progress.get(item.id)?.phase;
    return phase === "uploading" ? "Uploading" : "Working";
  }
  if (item.pending) return item.pending === "unpublish" ? "Unpublish pending" : "Pending";
  return capitalize(item.visible) || "Private";
}

function clearPreview() {
  const media = $("preview").querySelector("video, img");
  if (media instanceof HTMLVideoElement) {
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
  $("preview").replaceChildren(node("p", "muted", text));
}

function showOwner(message) {
  const views = document.querySelectorAll("dialog[open]");
  for (const dialog of views) dialog.close();
  $("workspace").hidden = true;
  $("topActions").hidden = true;
  $("ownerScreen").hidden = false;
  $("ownerFields").hidden = false;
  $("ownerFields").disabled = false;
  $("ownerTitle").textContent = state.initialized ? "Unlock Wisp" : "Create your owner password";
  feedback("ownerHelp", state.initialized ? "Unlock your local capture library." : "Use at least 12 characters to protect your local library.");
  $("ownerSubmit").textContent = state.initialized ? "Unlock" : "Create and unlock";
  $("confirmGroup").hidden = state.initialized;
  $("confirmPassword").required = !state.initialized;
  $("password").autocomplete = state.initialized ? "current-password" : "new-password";
  $("password").value = "";
  $("confirmPassword").value = "";
  feedback("ownerError", message);
  $("password").focus();
}

async function start() {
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
      if (state.selected === payload.id) renderShare(selected());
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
  $("topActions").hidden = false;
  $("search").focus();
  void scan(false);
}

async function refresh() {
  const epoch = state.epoch;
  const request = ++state.refresh;
  const snapshot = await api("snapshot");
  if (state.epoch !== epoch || state.refresh !== request) return;
  state.snapshot = snapshot;
  render();
}

function render() {
  if (!state.snapshot) return;
  renderFolders();
  renderGrid();
  if (selected()) renderDetails(!state.draft);
}

function renderFolders() {
  const { items, folders, host } = state.snapshot;
  $("recentCount").textContent = items.filter((item) => !item.trashed).length;
  $("publishedCount").textContent = items.filter((item) => !item.trashed && (item.visible || item.pending)).length;
  $("trashCount").textContent = items.filter((item) => item.trashed).length;
  $("hostStatus").textContent = host ? "Host configured" : "Gallery connection needed";
  $("hostStatus").dataset.configured = Boolean(host);
  $("folders").replaceChildren();
  if (!folders.length) {
    $("folders").append(node("p", "muted", "No folders selected"));
    return;
  }
  for (const folder of folders) {
    const button = node("button", "folder-row");
    button.type = "button";
    button.title = folder.path;
    const name = folder.path.split(/[/\\]/).filter(Boolean).at(-1) || folder.path;
    button.append(node("span", "", name));
    button.addEventListener("click", () => showFolder(folder));
    $("folders").append(button);
  }
}

function renderGrid() {
  if (!state.snapshot) return;
  const q = $("search").value.trim().toLowerCase();
  const kind = $("kindFilter").value;
  const all = marked(state.snapshot.items);
  const items = all.filter((item) => {
    const kindMatches = !kind || (item.video ? kind === "video" : kind === "image");
    return kindMatches && (!q || [item.title, ...item.tags].some((text) => text.toLowerCase().includes(q)));
  });
  const pages = Math.max(1, Math.ceil(items.length / pageSize));
  state.page = Math.min(state.page, pages);
  $("libraryTitle").textContent = labels[state.view];
  $("captionCount").textContent = String(items.length) + (items.length === 1 ? " capture" : " captures");
  const activeControl = document.activeElement?.dataset.capture;
  const grid = $("captureGrid");
  grid.replaceChildren();
  for (const item of items.slice((state.page - 1) * pageSize, state.page * pageSize)) {
    grid.append(card(item));
  }
  if (activeControl) grid.querySelector('[data-capture="' + activeControl + '"]')?.focus({ preventScroll: true });
  $("libraryEmpty").hidden = items.length !== 0;
  if (items.length === 0) renderEmpty(Boolean(q || kind));
  $("pagination").hidden = pages < 2;
  $("previousPage").disabled = state.page === 1;
  $("nextPage").disabled = state.page === pages;
  $("pagePosition").textContent = "Page " + state.page + " of " + pages;
  if (state.selected && !all.some((item) => item.id === state.selected)) closeDetails();
}

function renderEmpty(filtered) {
  const action = $("emptyAction");
  action.hidden = false;
  if (filtered) {
    $("emptyTitle").textContent = "No matching captures";
    $("emptyHelp").textContent = "Search a different title or tag, or clear the filters.";
    action.textContent = "Clear filters";
    action.onclick = () => {
      $("search").value = "";
      $("kindFilter").value = "";
      changeFilters();
    };
  } else if (state.view === "recent") {
    $("emptyTitle").textContent = "Your library is empty";
    $("emptyHelp").textContent = "Choose a capture folder or add individual clips and screenshots.";
    action.textContent = "Add a capture folder";
    action.onclick = askFolder;
  } else {
    action.hidden = true;
    $("emptyTitle").textContent = state.view === "trash" ? "Trash is empty" : "No published captures";
    $("emptyHelp").textContent = state.view === "trash"
      ? "Captures moved to Trash can be restored here."
      : "Published and pending captures appear here.";
  }
}

function card(item) {
  const listItem = node("li");
  const button = node("button", "capture-card");
  button.type = "button";
  button.dataset.capture = item.id;
  button.setAttribute("aria-pressed", String(state.selected === item.id));
  button.title = item.title;
  const cover = node("span", "cover");
  const image = node("img");
  image.alt = "";
  image.loading = "lazy";
  image.decoding = "async";
  image.src = mediaUrl(item, "poster");
  image.addEventListener("error", () => { image.hidden = true; });
  cover.append(image, node("span", "cover-label", item.video ? "Clip" : "Screenshot"));
  const caption = node("span", "card-caption");
  const meta = node("span", "card-meta");
  meta.append(node("span", "", item.game || dateFormat.format(new Date(item.captured_at))), node("span", "card-state", itemStatus(item)));
  caption.append(node("strong", "", item.title), meta);
  button.append(cover, caption);
  button.addEventListener("click", () => select(item.id));
  listItem.append(button);
  return listItem;
}

function select(id) {
  if (state.selected === id) {
    $("inspectorTitle").focus();
    return;
  }
  clearPreview();
  state.selected = id;
  state.draft = false;
  state.chosenVisibility = false;
  feedback("detailError", "");
  feedback("detailNotice", "");
  for (const card of $("captureGrid").querySelectorAll("[data-capture]")) {
    card.setAttribute("aria-pressed", String(card.dataset.capture === id));
  }
  renderDetails(true);
  $("inspectorTitle").focus();
  void loadPreview(id);
}

function closeDetails() {
  clearPreview();
  state.selected = null;
  state.draft = false;
  state.chosenVisibility = false;
  $("workspace").dataset.selected = "false";
  $("detail").hidden = true;
  $("closeInspector").hidden = true;
  $("inspectorEmpty").hidden = false;
  $("inspectorTitle").textContent = "Capture details";
  for (const card of $("captureGrid").querySelectorAll("[data-capture]")) card.setAttribute("aria-pressed", "false");
}

async function loadPreview(id) {
  const epoch = state.epoch;
  previewMessage("Preparing preview…");
  try {
    const details = await api("inspect", { id });
    const item = selected();
    if (state.epoch !== epoch || item?.id !== id) return;
    const media = node(details.video ? "video" : "img");
    if (details.video) {
      media.controls = true;
      media.playsInline = true;
      media.preload = "metadata";
      media.poster = mediaUrl(item, "poster");
      media.setAttribute("aria-label", item.title);
    } else {
      media.alt = item.title;
    }
    media.addEventListener("error", () => {
      if (state.epoch === epoch && state.selected === id && media.isConnected) {
        previewMessage(details.video
          ? "The system WebView could not play this clip. Check its H.264 and AAC playback support."
          : "The system WebView could not open this image.");
      }
    });
    media.src = mediaUrl(item, "media");
    $("preview").replaceChildren(media);
  } catch (error) {
    if (state.epoch === epoch && state.selected === id) previewMessage(errorMessage(error));
  }
}

function renderDetails(fill) {
  const item = selected();
  if (!item) return;
  $("workspace").dataset.selected = "true";
  $("detail").hidden = false;
  $("closeInspector").hidden = false;
  $("inspectorEmpty").hidden = true;
  $("recordKind").textContent = item.video ? "Clip" : "Screenshot";
  $("recordDate").dateTime = item.captured_at;
  $("recordDate").textContent = dateFormat.format(new Date(item.captured_at));
  $("recordVisibility").textContent = capitalize(item.visible) || "Private";
  $("recordVisibility").dataset.visible = item.visible || "private";
  $("filename").textContent = item.filename;
  $("game").placeholder = item.game_hint || "Auto";
  $("gameHint").textContent = item.game_hint
    ? "Leave blank to use " + item.game_hint + " from the " + (item.hint_source === "folder" ? "folder rule." : "filename.")
    : "Leave blank to use an available folder or filename tag.";
  if (fill) {
    $("displayTitle").value = item.title;
    $("game").value = item.game_override || "";
    $("tags").value = item.extra_tags.join(", ");
  }
  if (!state.chosenVisibility) $("visibility").value = item.visible || "public";
  renderShare(item);
  $("trashButton").textContent = item.trashed ? "Restore capture" : "Move to Trash";
  $("trashHint").textContent = item.trashed
    ? "Restores the capture to your local library."
    : item.visible || item.pending
      ? "This moves the local entry to Trash. Its hosting status stays as shown."
      : "The source file stays in its folder.";
}

function renderShare(item) {
  if (!item) return;
  const busy = state.busy.has(item.id);
  const pending = Boolean(item.pending);
  const progress = state.progress.get(item.id);
  const unlisted = $("visibility").value === "unlisted";
  $("shareControls").hidden = item.trashed || pending;
  $("visibility").disabled = busy;
  $("saveEdit").disabled = busy;
  $("publishButton").disabled = busy;
  $("publishButton").textContent = item.visible
    ? "Update publication"
    : unlisted ? "Create unlisted link" : "Publish to gallery";
  $("visibilityHelp").textContent = unlisted
    ? "Anyone with the link can view this capture."
    : "Anyone can find this capture in the gallery.";
  $("copyButton").hidden = !item.link || pending || busy;
  $("unpublishButton").hidden = !item.visible || pending || busy;
  $("retryButton").hidden = !pending || busy;
  $("transfer").hidden = !busy && !pending;
  if (busy || pending) {
    let status = busy ? phases[progress?.phase] || "Working…" : pendingLabels[item.pending];
    const percentage = busy && progress?.total > 0 ? Math.min(100, Math.floor(progress.bytes / progress.total * 100)) : null;
    if (percentage !== null) status += " · " + percentage + "%";
    if ($("transferStatus").textContent !== status) $("transferStatus").textContent = status;
    $("transferProgress").hidden = percentage === null;
    if (percentage !== null) $("transferProgress").value = percentage;
  }
  $("cleanup").hidden = !item.needs_cleanup;
  $("cleanupButton").disabled = busy;
  if (item.needs_cleanup) {
    $("cleanupText").textContent = item.cleanup_error
      ? "Hosted staging cleanup needs attention. " + item.cleanup_error
      : "Hosted staging cleanup is pending.";
  }
  if (item.error && !busy) feedback("detailError", item.error);
}

function changeFilters() {
  state.page = 1;
  renderGrid();
}

async function scan(manual) {
  if (state.scanning || !state.snapshot) return;
  state.scanning = true;
  const epoch = state.epoch;
  $("rescanButton").disabled = true;
  try {
    const result = await api("scan");
    if (state.epoch !== epoch) return;
    if (result.discovered || manual) await refresh();
    if (manual || result.skipped || result.unavailable_folders) {
      const messages = [];
      if (result.discovered || manual) messages.push(result.discovered + " new captures");
      if (result.skipped) messages.push(result.skipped + " entries could not be opened");
      if (result.unavailable_folders) messages.push(result.unavailable_folders + " watched folders are unavailable");
      feedback("libraryNotice", messages.join(" · "));
    }
  } catch (error) {
    if (state.epoch === epoch && manual) feedback("libraryNotice", errorMessage(error));
  } finally {
    if (state.epoch === epoch) {
      state.scanning = false;
      $("rescanButton").disabled = false;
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
    if (state.snapshot) feedback("libraryNotice", errorMessage(error));
  }
}

async function askFiles() {
  if (!state.snapshot) return;
  try {
    const result = await api("pick_files");
    if (!result || !state.snapshot) return;
    await refresh();
    let message = result.discovered + " captures added.";
    if (result.skipped) message += " " + result.skipped + " files could not be added. Choose JPEG, PNG, WebP, or H.264 MP4.";
    feedback("libraryNotice", message);
  } catch (error) {
    if (state.snapshot) feedback("libraryNotice", errorMessage(error));
  }
}

function draftEdit() {
  return {
    title: $("displayTitle").value,
    game: $("game").value,
    tags: $("tags").value.split(",").map((tag) => tag.trim()).filter(Boolean),
  };
}

async function saveLocal() {
  const item = selected();
  if (!item || !$("editForm").reportValidity()) return;
  feedback("detailError", "");
  try {
    await api("edit", { id: item.id, edit: draftEdit() });
    if (state.selected === item.id) state.draft = false;
    await refresh();
    if (state.selected === item.id) {
      feedback("detailNotice", item.visible ? "Saved on this PC. Update the publication to share these edits." : "Saved on this PC.");
    }
  } catch (error) {
    if (state.selected === item.id) feedback("detailError", errorMessage(error));
  }
}

async function run(command) {
  const item = selected();
  if (!item || state.busy.has(item.id)) return;
  if (command === "publish" && !$("editForm").reportValidity()) return;
  if (command === "publish" && !state.snapshot.host) {
    feedback("detailError", "Set up the gallery connection in Settings.");
    showSettings();
    return;
  }
  const epoch = state.epoch;
  const visibility = $("visibility").value;
  const edit = command === "publish" ? draftEdit() : null;
  state.busy.set(item.id, command);
  feedback("detailError", "");
  feedback("detailNotice", "");
  renderShare(item);
  renderGrid();
  try {
    if (edit) {
      await api("edit", { id: item.id, edit });
      if (state.selected === item.id && state.epoch === epoch) state.draft = false;
    }
    if (state.epoch !== epoch) return;
    await api(command, { id: item.id, ...(command === "publish" ? { visibility } : {}) });
    if (state.epoch !== epoch) return;
    await refresh();
    if (state.selected === item.id) {
      const now = selected();
      if (command === "retry_cleanup") {
        if (!now?.needs_cleanup) feedback("detailNotice", "Hosted staging cleanup complete.");
      } else {
        state.chosenVisibility = false;
        feedback("detailNotice", now?.link ? "Publication confirmed. The share link is ready." : "The hosted copy is offline.");
      }
    } else if (command === "unpublish" || (command === "retry" && item.pending === "unpublish")) {
      feedback("libraryNotice", "The hosted copy is offline.");
    }
  } catch (error) {
    if (state.epoch === epoch) {
      await refresh().catch(() => {});
      if (state.selected === item.id) feedback("detailError", errorMessage(error));
      else feedback("libraryNotice", errorMessage(error));
    }
  } finally {
    if (state.epoch === epoch) {
      state.busy.delete(item.id);
      state.progress.delete(item.id);
      renderGrid();
      if (state.selected === item.id) renderDetails(false);
    }
  }
}

function showSettings() {
  const host = state.snapshot?.host;
  $("host").value = host?.host || "";
  $("port").value = host?.port || 22;
  $("account").value = host?.user || "";
  $("keyPath").value = host?.key_path || "";
  $("fingerprint").value = host?.fingerprint || "";
  $("publicUrl").value = host?.public_url || "";
  feedback("settingsError", "");
  $("settingsDialog").showModal();
}

function showFolder(folder) {
  state.folder = folder.id;
  $("folderPath").textContent = folder.path;
  $("folderGame").value = folder.game || "";
  feedback("folderError", "");
  $("folderDialog").showModal();
}

$("ownerForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const password = $("password").value;
  if (!state.initialized && password !== $("confirmPassword").value) {
    feedback("ownerError", "The passwords do not match.");
    return;
  }
  $("ownerFields").disabled = true;
  feedback("ownerError", "");
  try {
    await api(state.initialized ? "unlock" : "create_owner", { password });
    state.initialized = true;
    $("password").value = "";
    $("confirmPassword").value = "";
    await openLibrary();
  } catch (error) {
    feedback("ownerError", errorMessage(error));
    $("ownerFields").disabled = false;
    $("password").focus();
  }
});

$("lockButton").addEventListener("click", async () => {
  state.epoch++;
  state.snapshot = null;
  state.busy.clear();
  state.progress.clear();
  state.scanning = false;
  state.page = 1;
  state.folder = null;
  clearPreview();
  $("captureGrid").replaceChildren();
  $("folders").replaceChildren();
  $("editForm").reset();
  $("settingsForm").reset();
  $("folderForm").reset();
  $("search").value = "";
  $("kindFilter").value = "";
  for (const id of ["filename", "folderPath", "gameHint", "recordDate", "recordKind", "libraryNotice", "detailError", "detailNotice"]) $(id).textContent = "";
  closeDetails();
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
});

$("sections").addEventListener("click", (event) => {
  const button = event.target.closest("[data-view]");
  if (!button || state.view === button.dataset.view) return;
  state.view = button.dataset.view;
  state.page = 1;
  $("search").value = "";
  $("kindFilter").value = "";
  closeDetails();
  for (const control of $("sections").querySelectorAll("button")) {
    if (control === button) control.setAttribute("aria-current", "page");
    else control.removeAttribute("aria-current");
  }
  feedback("libraryNotice", "");
  renderGrid();
});

$("search").addEventListener("input", changeFilters);
$("kindFilter").addEventListener("change", changeFilters);
$("previousPage").addEventListener("click", () => { state.page--; renderGrid(); });
$("nextPage").addEventListener("click", () => { state.page++; renderGrid(); });
$("sidebarFolderButton").addEventListener("click", askFolder);
$("folderButton").addEventListener("click", askFolder);
$("fileButton").addEventListener("click", askFiles);
$("rescanButton").addEventListener("click", () => scan(true));
$("closeInspector").addEventListener("click", () => {
  const button = $("captureGrid").querySelector('[data-capture="' + state.selected + '"]');
  closeDetails();
  (button || $("search")).focus();
});
$("editForm").addEventListener("input", () => { state.draft = true; });
$("editForm").addEventListener("submit", (event) => { event.preventDefault(); void saveLocal(); });
$("visibility").addEventListener("change", () => { state.chosenVisibility = true; renderShare(selected()); });
$("publishButton").addEventListener("click", () => run("publish"));
$("retryButton").addEventListener("click", () => run("retry"));
$("cleanupButton").addEventListener("click", () => run("retry_cleanup"));
$("unpublishButton").addEventListener("click", () => $("unpublishDialog").showModal());
$("confirmUnpublish").addEventListener("click", () => { $("unpublishDialog").close(); void run("unpublish"); });
$("copyButton").addEventListener("click", async () => {
  const item = selected();
  if (!item) return;
  try {
    await api("copy_link", { id: item.id });
    if (state.selected === item.id) feedback("detailNotice", "Share link copied.");
  } catch (error) {
    if (state.selected === item.id) feedback("detailError", errorMessage(error));
  }
});
$("trashButton").addEventListener("click", async () => {
  const item = selected();
  if (!item) return;
  try {
    await api("trash", { id: item.id, trashed: !item.trashed });
    await refresh();
    feedback("libraryNotice", item.trashed ? "Capture restored." : "Capture moved to Trash.");
    $("search").focus();
  } catch (error) {
    if (state.selected === item.id) feedback("detailError", errorMessage(error));
  }
});
$("settingsButton").addEventListener("click", showSettings);
$("keyButton").addEventListener("click", async () => {
  try {
    const path = await api("pick_ssh_key");
    if (path) $("keyPath").value = path;
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  }
});
$("settingsForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const settings = {
    host: $("host").value,
    port: Number($("port").value),
    user: $("account").value,
    key_path: $("keyPath").value,
    fingerprint: $("fingerprint").value,
    public_url: $("publicUrl").value,
  };
  $("saveSettings").disabled = true;
  try {
    await api("save_settings", { settings });
    $("settingsDialog").close();
    await refresh();
    feedback("libraryNotice", "Gallery connection saved.");
  } catch (error) {
    feedback("settingsError", errorMessage(error));
  } finally {
    $("saveSettings").disabled = false;
  }
});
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
$("removeFolder").addEventListener("click", async () => {
  try {
    await api("remove_folder", { id: state.folder });
    $("folderDialog").close();
    await refresh();
    if (state.selected) void loadPreview(state.selected);
    feedback("libraryNotice", "Folder watch removed.");
  } catch (error) {
    feedback("folderError", errorMessage(error));
  }
});
for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => $(button.dataset.close).close());
}
window.setInterval(() => scan(false), 6000);
void start();
