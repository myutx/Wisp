(() => {
  "use strict";

  const sort = document.getElementById("sort");
  if (sort) sort.addEventListener("change", () => sort.form.requestSubmit());

  const tag = document.getElementById("gallery-tag");
  if (tag) {
    const form = tag.form;
    tag.addEventListener("change", () => form.requestSubmit());
    form.addEventListener("submit", () => { form.action = tag.selectedOptions[0].dataset.path; });
    form.addEventListener("formdata", (event) => event.formData.delete(tag.name));
  }

  const status = document.getElementById("copy-status");
  const dialog = document.getElementById("copy-dialog");
  const address = document.getElementById("copy-address");
  let clearStatus;

  function copySelection(url) {
    const focused = document.activeElement;
    const field = document.createElement("textarea");
    field.className = "copy-helper";
    field.value = url;
    field.readOnly = true;
    field.tabIndex = -1;
    document.body.append(field);
    field.select();
    try {
      return document.execCommand("copy");
    } catch {
      return false;
    } finally {
      field.remove();
      focused?.focus({ preventScroll: true });
    }
  }

  async function copyLink(url) {
    if (navigator.clipboard) {
      try {
        await navigator.clipboard.writeText(url);
        return true;
      } catch {
        // Try selection-based copying when the clipboard API is unavailable.
      }
    }
    return copySelection(url);
  }

  for (const button of document.querySelectorAll("[data-copy-link]")) {
    button.addEventListener("click", async () => {
      const url = button.dataset.copyLink;
      const copied = await copyLink(url);
      clearTimeout(clearStatus);
      if (copied) {
        status.textContent = "Link copied.";
        clearStatus = setTimeout(() => { status.textContent = ""; }, 2400);
      } else {
        status.textContent = "";
        address.value = url;
        if (!dialog.open) dialog.showModal();
        address.select();
      }
    });
    button.hidden = false;
  }

  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const canHover = window.matchMedia("(hover: hover)");
  const soundButton = document.getElementById("hover-sound");
  const soundKey = "wisp.gallery.hoverSound";
  let preview = null;
  let previewTimer = 0;
  let hoverSound = false;
  try {
    hoverSound = localStorage.getItem(soundKey) === "1";
  } catch {
    // Storage can be blocked; keep previews muted.
  }

  function paintSound() {
    if (!soundButton) return;
    soundButton.setAttribute("aria-pressed", String(hoverSound));
    soundButton.querySelector("use").setAttribute("href", hoverSound ? "#i-volume" : "#i-volume-off");
    soundButton.title = hoverSound ? "Mute clip previews" : "Play sound when you hover a clip";
  }

  function playPreview(video) {
    video.muted = !hoverSound;
    video.play().catch((error) => {
      // Browsers block sound until the visitor interacts with the page.
      if (error?.name !== "NotAllowedError" || video.muted || preview !== video) return;
      video.muted = true;
      video.play().catch(() => {});
    });
  }

  // Draws how far a preview has played, until its video leaves the page.
  function trackPlayback(video, line) {
    const step = () => {
      if (!video.isConnected) return line.remove();
      const played = video.duration > 0 ? video.currentTime / video.duration : 0;
      line.style.setProperty("--played", String(Math.min(1, played)));
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  function stopPreview() {
    clearTimeout(previewTimer);
    if (!preview) return;
    preview.pause();
    preview.removeAttribute("src");
    preview.load();
    preview.remove();
    preview = null;
  }

  const previewCards = [];
  for (const card of document.querySelectorAll(".wisp-card")) {
    const media = card.querySelector(".tile-media[data-preview]");
    if (!media) continue;
    previewCards.push(card);
    card.addEventListener("pointerenter", (event) => {
      if (event.pointerType !== "mouse" || reduceMotion.matches || !canHover.matches) return;
      stopPreview();
      previewTimer = setTimeout(() => {
        const video = document.createElement("video");
        video.loop = true;
        video.playsInline = true;
        video.preload = "auto";
        video.volume = 0.6;
        video.setAttribute("aria-hidden", "true");
        video.addEventListener("playing", () => { video.dataset.playing = ""; }, { once: true });
        video.addEventListener("error", () => { if (preview === video) stopPreview(); }, { once: true });
        video.src = media.dataset.preview;
        const line = document.createElement("span");
        line.className = "tile-playline";
        line.append(document.createElement("span"));
        media.append(video, line);
        preview = video;
        trackPlayback(video, line);
        playPreview(video);
      }, 400);
    });
    card.addEventListener("pointerleave", stopPreview);
  }

  if (soundButton && previewCards.length && canHover.matches) {
    paintSound();
    soundButton.hidden = false;
    soundButton.addEventListener("click", () => {
      hoverSound = !hoverSound;
      try {
        localStorage.setItem(soundKey, hoverSound ? "1" : "0");
      } catch {
        // The choice still applies for this page.
      }
      paintSound();
      if (preview) playPreview(preview);
    });
  }
  window.addEventListener("pagehide", stopPreview);
})();
