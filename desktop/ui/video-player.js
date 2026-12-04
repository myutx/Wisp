(() => {
  "use strict";

  const mounted = new WeakMap();
  const speeds = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
  const supportsVolumeLock = window.CSS?.supports("selector(video:volume-locked) and selector(:has(video))");
  let nextPlayer = 0;

  function element(tag, className, text) {
    const node = document.createElement(tag);
    node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function button(label, iconName, className = "") {
    const control = element("button", ["wisp-player-button", className].filter(Boolean).join(" "));
    const icon = element("span", "wisp-player-icon");
    control.type = "button";
    control.append(icon);
    icon.setAttribute("aria-hidden", "true");
    setButton(control, label, iconName);
    return control;
  }

  function setButton(control, label, iconName) {
    control.setAttribute("aria-label", label);
    control.title = label;
    control.firstElementChild.dataset.icon = iconName;
  }

  function slider(label, className) {
    const track = element("div", "wisp-player-slider " + className);
    const input = element("input", "wisp-player-range");
    input.type = "range";
    input.min = "0";
    input.max = "1";
    input.step = "any";
    input.value = "0";
    input.setAttribute("aria-label", label);
    track.append(input);
    return { track, input };
  }

  function clock(seconds) {
    const total = Math.max(0, Math.floor(seconds || 0));
    const hours = Math.floor(total / 3600);
    const minutes = String(Math.floor(total / 60) % 60);
    const remainder = String(total % 60).padStart(2, "0");
    return hours ? hours + ":" + minutes.padStart(2, "0") + ":" + remainder : minutes + ":" + remainder;
  }

  function percent(part, whole) {
    return Math.max(0, Math.min(100, whole > 0 ? part / whole * 100 : 0));
  }

  function canSetVolume(video) {
    try {
      const initial = video.volume;
      const probe = initial === .5 ? .25 : .5;
      video.volume = probe;
      const supported = video.volume === probe;
      if (video.volume !== initial) video.volume = initial;
      return supported;
    } catch {
      return false;
    }
  }

  function mount(video, { quality } = {}) {
    if (!(video instanceof HTMLVideoElement) || !video.isConnected || !video.parentElement) return null;
    if (mounted.has(video)) return mounted.get(video).player;

    const player = element("div", "wisp-player");
    player.setAttribute("role", "group");
    player.setAttribute("aria-label", "Video player");
    player.setAttribute("aria-keyshortcuts", "Space K M F ArrowLeft ArrowRight");
    player.tabIndex = 0;

    const stage = element("div", "wisp-player-stage");
    const overlay = button("Play", "play", "wisp-player-overlay");
    overlay.tabIndex = -1;
    const status = element("p", "wisp-player-status");
    status.setAttribute("role", "status");
    stage.append(overlay, status);

    const controls = element("div", "wisp-player-controls");
    const transport = element("div", "wisp-player-transport");
    const playback = element("div", "wisp-player-playback");
    const options = element("div", "wisp-player-options");
    const display = element("div", "wisp-player-display");
    const seek = slider("Seek", "wisp-player-seek");
    const play = button("Play", "play");
    const time = element("span", "wisp-player-time");
    const elapsed = element("span", "wisp-player-elapsed", "0:00");
    const separator = element("span", "wisp-player-time-divider", "/");
    const durationLabel = element("span", "wisp-player-duration", "–:––");
    time.append(elapsed, separator, durationLabel);
    playback.append(play, time);

    const audio = element("div", "wisp-player-audio");
    const mute = button("Mute", "volume");
    const volume = slider("Volume", "wisp-player-volume");
    volume.input.step = "0.01";
    // Older engines may ignore volume assignments. Probe only while playback is paused.
    if (video.paused && !supportsVolumeLock) {
      volume.track.hidden = !canSetVolume(video);
    }
    audio.append(mute, volume.track);

    const speed = element("select", "dl-field wisp-player-speed");
    speed.id = "wisp-player-rate-" + ++nextPlayer;
    speed.setAttribute("aria-label", "Playback speed");
    for (const rate of speeds) speed.add(new Option(rate + "×", String(rate)));

    const fullscreen = button("Enter fullscreen", "fullscreen");
    const enterFullscreen = player.requestFullscreen || player.webkitRequestFullscreen;
    const exitFullscreen = document.exitFullscreen || document.webkitExitFullscreen;
    const supportsElementFullscreen = typeof enterFullscreen === "function" && typeof exitFullscreen === "function"
      && (document.fullscreenEnabled || document.webkitFullscreenEnabled);
    const supportsVideoFullscreen = typeof video.webkitEnterFullscreen === "function";
    fullscreen.hidden = !supportsElementFullscreen && !supportsVideoFullscreen;
    display.append(fullscreen);
    options.append(speed, display);
    transport.append(playback, audio, options);
    controls.append(seek.track, transport);
    player.append(stage, controls);

    const originalControls = video.controls;
    let qualityAnchor;
    if (quality instanceof HTMLElement && quality.isConnected && !quality.contains(video)) {
      qualityAnchor = document.createComment("Wisp quality");
      quality.before(qualityAnchor);
      quality.classList.add("wisp-player-quality");
      fullscreen.before(quality);
    }
    video.before(player);
    stage.prepend(video);
    window.WispSelect?.enhance(speed);

    const controller = new AbortController();
    const { signal } = controller;
    let lastVolume = video.volume || 1;
    let buffering;

    function showStatus(message) {
      status.textContent = message;
    }

    function stopBuffering() {
      clearTimeout(buffering);
      buffering = undefined;
      if (status.dataset.buffering === "true") {
        delete status.dataset.buffering;
        showStatus("");
      }
    }

    function waitForData() {
      if (video.paused || buffering !== undefined) return;
      buffering = setTimeout(() => {
        status.dataset.buffering = "true";
        showStatus("Buffering…");
      }, 260);
    }

    function updatePlayback() {
      const playing = !video.paused && !video.ended;
      const label = playing ? "Pause" : video.ended ? "Replay" : "Play";
      setButton(play, label, playing ? "pause" : "play");
      setButton(overlay, label, "play");
      if (playing && document.activeElement === overlay) play.focus({ preventScroll: true });
      overlay.hidden = playing;
      if (!playing) stopBuffering();
    }

    function togglePlayback() {
      if (video.paused || video.ended) {
        showStatus("");
        void video.play().catch((error) => {
          if (!signal.aborted && error.name !== "AbortError") showStatus("Playback could not start.");
        });
      } else {
        video.pause();
      }
    }

    function duration() {
      return Number.isFinite(video.duration) && video.duration > 0 ? video.duration : 0;
    }

    function updatePosition() {
      const total = duration();
      const position = video.currentTime;
      const timeLabel = clock(position);
      const fullLabel = total ? clock(total) : "–:––";
      seek.input.disabled = total === 0;
      seek.input.max = String(total || 1);
      seek.input.value = String(position);
      seek.input.setAttribute("aria-valuetext", timeLabel + " of " + fullLabel);
      seek.track.style.setProperty("--wisp-player-progress", percent(position, total) + "%");
      elapsed.textContent = timeLabel;
      durationLabel.textContent = fullLabel;
    }

    function updateBuffer() {
      const total = duration();
      const buffered = video.buffered;
      const stops = [];
      if (total) {
        for (let i = 0; i < buffered.length; i++) {
          const start = percent(buffered.start(i), total) + "%";
          const end = percent(buffered.end(i), total) + "%";
          stops.push("transparent " + start, "var(--dl-boundary) " + start + " " + end, "transparent " + end);
        }
      }
      seek.track.style.setProperty("--wisp-player-buffer", stops.length ? "linear-gradient(to right, " + stops.join(", ") + ")" : "none");
    }

    function setPosition(position) {
      const total = duration();
      if (!total) return;
      video.currentTime = Math.max(0, Math.min(total, position));
      updatePosition();
    }

    function updateVolume() {
      if (video.volume > 0) lastVolume = video.volume;
      const value = video.muted ? 0 : video.volume;
      volume.input.value = String(value);
      volume.input.setAttribute("aria-valuetext", Math.round(value * 100) + "%");
      volume.track.style.setProperty("--wisp-player-progress", percent(value, 1) + "%");
      setButton(mute, value ? "Mute" : "Unmute", value ? "volume" : "mute");
    }

    function toggleMute() {
      const silent = video.muted || video.volume === 0;
      if (silent && video.volume === 0) video.volume = lastVolume;
      video.muted = !silent;
      updateVolume();
    }

    function updateRate() {
      speed.value = String(video.playbackRate);
      if (!speed.value) {
        speed.add(new Option(video.playbackRate + "×", String(video.playbackRate)));
        speed.value = String(video.playbackRate);
      }
      window.WispSelect?.refresh(speed);
    }

    function rootIsFullscreen() {
      return (document.fullscreenElement || document.webkitFullscreenElement) === player;
    }

    function updateFullscreen() {
      const active = rootIsFullscreen() || video.webkitDisplayingFullscreen;
      setButton(fullscreen, active ? "Exit fullscreen" : "Enter fullscreen", active ? "exit-fullscreen" : "fullscreen");
    }

    async function toggleFullscreen() {
      try {
        if (rootIsFullscreen()) await exitFullscreen.call(document);
        else if (video.webkitDisplayingFullscreen) video.webkitExitFullscreen();
        else if (supportsElementFullscreen) await enterFullscreen.call(player);
        else if (supportsVideoFullscreen) video.webkitEnterFullscreen();
      } catch {
        if (!signal.aborted) showStatus("Fullscreen is unavailable.");
      }
    }

    function keydown(event) {
      if (event.key === "Escape" && rootIsFullscreen()) {
        event.stopPropagation();
        return;
      }
      if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || !(event.target instanceof Element)) return;
      if (event.target.closest("input, select, [role=combobox], [role=listbox]")) return;

      switch (event.key.toLowerCase()) {
        case " ":
          if (event.target.closest("button")) return;
          togglePlayback();
          break;
        case "k":
          togglePlayback();
          break;
        case "m":
          toggleMute();
          break;
        case "f":
          if (fullscreen.hidden) return;
          void toggleFullscreen();
          break;
        case "arrowleft":
          setPosition(video.currentTime - 5);
          break;
        case "arrowright":
          setPosition(video.currentTime + 5);
          break;
        default:
          return;
      }
      event.preventDefault();
    }

    function resetMedia() {
      stopBuffering();
      showStatus("");
      updateBuffer();
      updatePosition();
      updatePlayback();
    }

    const listen = (target, type, listener) => target.addEventListener(type, listener, { signal });
    for (const trigger of [play, overlay, video]) listen(trigger, "click", togglePlayback);
    for (const event of ["play", "pause", "ended"]) listen(video, event, updatePlayback);
    for (const event of ["timeupdate", "seeked"]) listen(video, event, updatePosition);
    for (const event of ["loadstart", "emptied", "loadedmetadata"]) listen(video, event, resetMedia);
    for (const event of ["progress", "durationchange"]) listen(video, event, updateBuffer);
    listen(video, "durationchange", updatePosition);
    listen(video, "waiting", waitForData);
    for (const event of ["playing", "canplay", "seeked"]) listen(video, event, stopBuffering);
    listen(video, "error", () => {
      stopBuffering();
      showStatus("This clip could not be played.");
    });
    listen(seek.input, "input", () => setPosition(seek.input.valueAsNumber));
    listen(mute, "click", toggleMute);
    listen(volume.input, "input", () => {
      video.volume = volume.input.valueAsNumber;
      video.muted = video.volume === 0;
      updateVolume();
    });
    listen(video, "volumechange", updateVolume);
    listen(speed, "change", () => { video.playbackRate = Number(speed.value); });
    listen(video, "ratechange", updateRate);
    listen(fullscreen, "click", toggleFullscreen);
    listen(document, "fullscreenchange", updateFullscreen);
    listen(document, "webkitfullscreenchange", updateFullscreen);
    listen(video, "webkitbeginfullscreen", updateFullscreen);
    listen(video, "webkitendfullscreen", updateFullscreen);
    listen(player, "keydown", keydown);

    video.controls = false;
    resetMedia();
    updateVolume();
    updateRate();
    updateFullscreen();
    if (video.error) showStatus("This clip could not be played.");

    mounted.set(video, {
      player,
      restore() {
        controller.abort();
        stopBuffering();
        window.WispSelect?.close?.(speed);
        if (video.webkitDisplayingFullscreen) video.webkitExitFullscreen();
        video.controls = originalControls;
        if (qualityAnchor) {
          for (const select of quality.querySelectorAll("select")) window.WispSelect?.close?.(select);
          quality.classList.remove("wisp-player-quality");
          if (qualityAnchor.parentNode) qualityAnchor.replaceWith(quality);
        }
        if (player.parentNode) player.replaceWith(video);
      },
    });
    return player;
  }

  function unmount(video) {
    const entry = mounted.get(video);
    if (!entry) return;
    entry.restore();
    mounted.delete(video);
  }

  window.WispPlayer = { mount, unmount };
})();
