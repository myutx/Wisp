/* Keyboard shortcuts: the defaults, the choices saved on this PC, and matching key presses against them. */
(() => {
  const storageKey = "wisp.shortcuts";
  const names = { ArrowLeft: "←", ArrowRight: "→", ArrowUp: "↑", ArrowDown: "↓", Delete: "Del", Escape: "Esc" };

  // Rows with an `id` can be changed. The first default is shown and the rest also work until it is changed.
  const groups = [
    { title: "Library", items: [
      { id: "search", label: "Search", defaults: ["/"] },
      { label: "Move between captures", keys: ["←", "→", "↑", "↓"] },
      { label: "Open the capture", keys: ["Enter"] },
      { id: "select", label: "Select or deselect", defaults: ["X"] },
      { label: "Extend the selection", keys: ["Shift", "↓"] },
      { id: "selectAll", label: "Select everything shown", defaults: ["Mod A"] },
      { label: "Clear the selection", keys: ["Esc"] },
      { id: "share", label: "Share", defaults: ["S"] },
    ] },
    { title: "Captures", items: [
      { id: "copy", label: "Copy link", defaults: ["C"] },
      { id: "rename", label: "Rename", defaults: ["F2"] },
      { id: "trash", label: "Move to Trash", defaults: ["Delete", "Backspace"] },
      { id: "sound", label: "Turn sound on or off", defaults: ["M"] },
    ] },
    { title: "Open capture", items: [
      { label: "Previous or next capture", keys: ["←", "→"] },
      { id: "play", label: "Play or pause", defaults: ["Space", "K"] },
      { label: "Close", keys: ["Esc"] },
    ] },
    { title: "Window", items: [
      { id: "settings", label: "Settings", defaults: ["Mod ,"] },
      { label: "Zoom in", keys: ["Mod", "+"] },
      { label: "Zoom out", keys: ["Mod", "−"] },
      { label: "Reset zoom", keys: ["Mod", "0"] },
    ] },
  ];

  const editable = new Map(groups.flatMap((group) => group.items).filter((item) => item.id).map((item) => [item.id, item]));
  const custom = load();

  function load() {
    try {
      const saved = JSON.parse(window.localStorage.getItem(storageKey) || "{}");
      return new Map(Object.entries(saved).filter(([id, combo]) => editable.has(id) && typeof combo === "string" && !reserved(combo)));
    } catch {
      return new Map();
    }
  }

  function save() {
    try {
      window.localStorage.setItem(storageKey, JSON.stringify(Object.fromEntries(custom)));
    } catch {
      // The choice still applies until Wisp closes.
    }
  }

  /* A key press as text, such as "Mod Shift S". Modifiers on their own give null. */
  function combo(event) {
    let key = event.key;
    if (["Control", "Meta", "Shift", "Alt", "AltGraph", "CapsLock", "NumLock", "Dead", "Process", "Unidentified"].includes(key)) return null;
    if (key === " ") key = "Space";
    else if (key.length === 1) key = key.toUpperCase();
    const parts = [];
    if (event.ctrlKey || event.metaKey) parts.push("Mod");
    if (event.altKey) parts.push("Alt");
    // A symbol already reflects Shift, while letters, digits and named keys need it spelled out.
    if (event.shiftKey && (key.length > 1 || /^[A-Z0-9]$/.test(key))) parts.push("Shift");
    parts.push(key);
    return parts.join(" ");
  }

  /* Keys that already move, open, close or zoom, and Alt combinations that window managers tend to take. */
  function reserved(value) {
    const parts = value.split(" ");
    const key = parts.at(-1);
    if (["Escape", "Enter", "Tab", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "ContextMenu"].includes(key)) return true;
    if (value === "Shift F10" || parts.includes("Alt")) return true;
    return parts[0] === "Mod" && ["+", "=", "-", "_", "0"].includes(key);
  }

  function bindings(id) {
    return custom.has(id) ? [custom.get(id)] : editable.get(id).defaults;
  }

  /* The keys of a combination as they are shown, leaving "Mod" for the caller to name. */
  function parts(value) {
    return value.split(" ").map((part) => names[part] ?? part);
  }

  window.WispShortcuts = {
    groups,
    combo,
    reserved,
    parts,
    keys: (id) => parts(bindings(id)[0]),
    matches: (id, event) => bindings(id).includes(combo(event)),
    isCustom: (id) => custom.has(id),
    anyCustom: () => custom.size > 0,
    /* The label of the other action already using a combination. */
    owner: (id, value) => [...editable.values()].find((item) => item.id !== id && bindings(item.id).includes(value))?.label,
    set(id, value) {
      const defaults = editable.get(id).defaults;
      if (value === defaults[0] && !defaults.some((other) => this.owner(id, other))) custom.delete(id);
      else custom.set(id, value);
      save();
    },
    /* Restores a default, unless another action has taken it since. */
    reset(id) {
      const taken = editable.get(id).defaults.map((value) => this.owner(id, value)).find(Boolean);
      if (taken) return taken;
      custom.delete(id);
      save();
      return null;
    },
    resetAll() {
      custom.clear();
      save();
    },
  };
})();
