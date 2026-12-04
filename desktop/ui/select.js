(() => {
  "use strict";

  const dropdowns = new WeakMap();
  let opened = null;

  function element(tag, className) {
    const result = document.createElement(tag);
    result.className = className;
    return result;
  }

  function visibleOptions(select) {
    return Array.from(select.options).filter((option) =>
      !option.hidden && !option.closest("optgroup[hidden]")
    );
  }

  class Dropdown {
    constructor(select) {
      this.select = select;
      this.wrapper = element("span", "wisp-select");
      this.trigger = element("button", "wisp-select-trigger");
      this.trigger.type = "button";
      this.trigger.id = `${select.id}-trigger`;
      this.trigger.setAttribute("role", "combobox");
      this.trigger.setAttribute("aria-haspopup", "listbox");
      this.trigger.setAttribute("aria-expanded", "false");

      this.value = element("span", "wisp-select-value");
      this.trigger.append(this.value);
      this.menu = element("span", "wisp-select-menu");
      this.menu.id = `${select.id}-listbox`;
      this.menu.setAttribute("role", "listbox");
      this.menu.hidden = true;
      this.trigger.setAttribute("aria-controls", this.menu.id);
      this.popover = typeof this.menu.showPopover === "function";
      if (this.popover) this.menu.setAttribute("popover", "manual");

      const labels = Array.from(select.labels);
      labels.forEach((label, index) => {
        label.id ||= `${select.id}-label-${index}`;
        label.htmlFor = this.trigger.id;
      });
      const labelledBy = select.getAttribute("aria-labelledby") || labels.map((label) => label.id).join(" ");
      const label = select.getAttribute("aria-label");
      if (label) {
        this.trigger.setAttribute("aria-label", label);
        this.menu.setAttribute("aria-label", label);
      } else if (labelledBy) {
        this.trigger.setAttribute("aria-labelledby", labelledBy);
        this.menu.setAttribute("aria-labelledby", labelledBy);
      }
      const description = select.getAttribute("aria-describedby");
      if (description) this.trigger.setAttribute("aria-describedby", description);

      select.before(this.wrapper);
      this.wrapper.append(select, this.trigger, this.menu);
      select.hidden = true;
      this.active = null;
      this.rows = [];
      this.search = "";
      this.lastTyped = 0;

      this.trigger.addEventListener("click", () => opened === this ? this.close() : this.open());
      this.trigger.addEventListener("keydown", (event) => this.handleKey(event));
      // Keep focus on the combobox while a mouse chooses an option.
      this.menu.addEventListener("mousedown", (event) => event.preventDefault());
      this.menu.addEventListener("click", (event) => {
        const row = event.target.closest(".wisp-select-option");
        this.choose(this.rows.find((entry) => entry.row === row));
      });
      this.menu.addEventListener("toggle", () => {
        if (opened === this && this.popover && !this.menu.matches(":popover-open")) this.close();
      });
      select.addEventListener("change", () => this.refresh());
      select.addEventListener("invalid", (event) => {
        event.preventDefault();
        this.trigger.setAttribute("aria-invalid", "true");
        this.trigger.focus();
      });
      new MutationObserver(() => this.refresh()).observe(select, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
        attributeFilter: ["disabled", "hidden", "label", "required", "selected", "value", "aria-invalid"],
      });
      this.refresh();
    }

    refresh() {
      const selected = this.select.selectedOptions[0];
      this.value.textContent = selected?.label || "Select an option";
      this.trigger.disabled = this.select.matches(":disabled") || !visibleOptions(this.select).some((option) => !option.matches(":disabled"));
      this.trigger.setAttribute("aria-required", String(this.select.required));
      const invalid = this.select.getAttribute("aria-invalid");
      if (invalid) this.trigger.setAttribute("aria-invalid", invalid);
      else if (this.select.validity.valid) this.trigger.removeAttribute("aria-invalid");

      if (opened === this) {
        if (this.trigger.disabled) this.close();
        else {
          this.renderOptions();
          this.position();
        }
      }
    }

    renderOptions() {
      const previous = this.active?.option;
      this.active = null;
      this.rows = [];
      this.menu.replaceChildren();
      const groups = new Map();
      for (const option of visibleOptions(this.select)) {
        let group = this.menu;
        if (option.parentElement instanceof HTMLOptGroupElement) {
          const parent = option.parentElement;
          group = groups.get(parent);
          if (!group) {
            group = element("span", "wisp-select-group");
            group.setAttribute("role", "group");
            group.setAttribute("aria-label", parent.label);
            const heading = element("span", "wisp-select-group-label");
            heading.textContent = parent.label;
            heading.setAttribute("aria-hidden", "true");
            group.append(heading);
            this.menu.append(group);
            groups.set(parent, group);
          }
        }

        const row = element("span", "wisp-select-option");
        const name = element("span", "wisp-select-option-label");
        name.textContent = option.label;
        row.append(name);
        row.id = `${this.menu.id}-option-${this.rows.length}`;
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", String(option.selected));
        const disabled = option.matches(":disabled");
        if (disabled) row.setAttribute("aria-disabled", "true");
        this.rows.push({ option, row, disabled });
        group.append(row);
      }
      const eligible = this.rows.filter((entry) => !entry.disabled);
      this.highlight(eligible.find((entry) => entry.option === previous)
        || eligible.find((entry) => entry.option.selected) || eligible[0]);
    }

    open() {
      if (this.select.matches(":disabled") || this.trigger.disabled || !this.trigger.getClientRects().length) return;
      opened?.close();
      this.trigger.focus({ preventScroll: true });
      opened = this;
      this.trigger.setAttribute("aria-expanded", "true");
      this.menu.hidden = false;
      if (this.popover) this.menu.showPopover();
      this.renderOptions();
      this.position();
      this.highlight(this.active);
    }

    position() {
      const bounds = this.trigger.getBoundingClientRect();
      const viewport = window.visualViewport;
      const left = viewport?.offsetLeft || 0;
      const top = viewport?.offsetTop || 0;
      const right = left + (viewport?.width || document.documentElement.clientWidth);
      const bottom = top + (viewport?.height || window.innerHeight);
      const gutter = 8;
      const gap = 6;
      const availableWidth = Math.max(0, right - left - gutter * 2);
      this.menu.style.minWidth = `${Math.min(bounds.width, availableWidth)}px`;
      this.menu.style.maxWidth = `${availableWidth}px`;
      const above = bounds.top - top - gutter - gap;
      const below = bottom - bounds.bottom - gutter - gap;
      const opensUp = this.menu.scrollHeight > below && above > below;
      this.menu.style.setProperty("--wisp-select-space", `${Math.max(0, opensUp ? above : below)}px`);
      const menuLeft = Math.max(left + gutter, Math.min(bounds.left, right - gutter - this.menu.offsetWidth));
      this.menu.style.left = `${menuLeft}px`;
      this.menu.style.top = `${opensUp ? bounds.top - gap - this.menu.offsetHeight : bounds.bottom + gap}px`;
    }

    close() {
      if (opened !== this) return;
      opened = null;
      this.trigger.setAttribute("aria-expanded", "false");
      this.trigger.removeAttribute("aria-activedescendant");
      if (this.popover && this.menu.matches(":popover-open")) this.menu.hidePopover();
      this.menu.hidden = true;
      this.active = null;
      this.search = "";
    }

    highlight(entry) {
      if (!entry) return;
      if (this.active) delete this.active.row.dataset.active;
      this.active = entry;
      entry.row.dataset.active = "true";
      this.trigger.setAttribute("aria-activedescendant", entry.row.id);
      const rowTop = entry.row.offsetTop;
      const rowBottom = rowTop + entry.row.offsetHeight;
      if (rowTop < this.menu.scrollTop) this.menu.scrollTop = rowTop;
      else if (rowBottom > this.menu.scrollTop + this.menu.clientHeight) {
        this.menu.scrollTop = rowBottom - this.menu.clientHeight;
      }
    }

    choose(entry) {
      if (!entry || entry.disabled || this.select.matches(":disabled")) return;
      const changed = !entry.option.selected;
      entry.option.selected = true;
      this.close();
      this.refresh();
      if (changed) {
        this.select.dispatchEvent(new Event("input", { bubbles: true }));
        this.select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    }

    handleKey(event) {
      if (event.defaultPrevented || event.isComposing || event.ctrlKey || event.metaKey) return;
      const isOpen = opened === this;
      if (event.key === "Tab") {
        if (isOpen) this.choose(this.active);
        return;
      }

      const navigation = ["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key);
      const confirm = event.key === "Enter" || event.key === " ";
      const cancel = isOpen && event.key === "Escape";
      const typeahead = !event.altKey && Array.from(event.key).length === 1 && !confirm;
      if (!navigation && !confirm && !cancel && !typeahead) return;
      event.preventDefault();
      event.stopPropagation();

      if (cancel) this.close();
      else if (confirm && isOpen) this.choose(this.active);
      else {
        if (!isOpen) this.open();
        const options = this.rows.filter((entry) => !entry.disabled);
        if (opened !== this || !options.length) return;
        const activeIndex = options.indexOf(this.active);
        if (typeahead) this.match(event.key, options, activeIndex);
        else if (event.key === "Home") this.highlight(options[0]);
        else if (event.key === "End") this.highlight(options.at(-1));
        else if (navigation && isOpen) {
          const step = event.key === "ArrowDown" ? 1 : -1;
          this.highlight(options[Math.max(0, Math.min(options.length - 1, activeIndex + step))]);
        }
      }
    }

    match(key, options, activeIndex) {
      const now = performance.now();
      const fragment = now - this.lastTyped > 600 ? "" : this.search;
      this.lastTyped = now;
      this.search = fragment + key.toLowerCase();
      const repeated = Array.from(this.search).every((letter) => letter === key.toLowerCase());
      const prefix = repeated ? key.toLowerCase() : this.search;
      const start = Math.max(0, activeIndex + (repeated ? 1 : 0));
      for (let offset = 0; offset < options.length; offset++) {
        const entry = options[(start + offset) % options.length];
        if (entry.option.label.toLowerCase().startsWith(prefix)) {
          this.highlight(entry);
          break;
        }
      }
    }
  }

  function enhance(select) {
    if (!(select instanceof HTMLSelectElement) || !select.id || select.multiple || select.size > 1 || select.hidden || dropdowns.has(select)) return;
    dropdowns.set(select, new Dropdown(select));
  }

  function refresh(select) {
    dropdowns.get(select)?.refresh();
  }

  function close(select) {
    dropdowns.get(select)?.close();
  }

  function closeOutside(event) {
    if (opened && !opened.wrapper.contains(event.target)) opened.close();
  }

  function initialize() {
    document.querySelectorAll("select[id]").forEach(enhance);
  }

  document.addEventListener("pointerdown", closeOutside, true);
  document.addEventListener("focusin", closeOutside);
  document.addEventListener("scroll", (event) => {
    if (opened && event.target.contains(opened.trigger)) opened.close();
  }, true);
  document.addEventListener("close", (event) => {
    if (opened && event.target.contains(opened.wrapper)) opened.close();
  }, true);
  document.addEventListener("reset", (event) => {
    queueMicrotask(() => Array.from(event.target.elements).forEach(refresh));
  });
  window.addEventListener("resize", () => opened?.close());
  document.addEventListener("fullscreenchange", () => opened?.close());

  window.WispSelect = { enhance, refresh, close };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", initialize, { once: true });
  else initialize();
})();
