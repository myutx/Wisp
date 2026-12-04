(() => {
    "use strict";

    const video = document.getElementById("gallery-video");
    if (!video) return;

    const controls = document.getElementById("gallery-quality");
    const choice = document.getElementById("gallery-quality-choice");
    const status = document.getElementById("gallery-quality-status");
    const qualities = Array.from(choice?.options ?? []).filter((option) => option.dataset.src);
    if (!controls || !status || qualities.length < 2) {
        window.WispPlayer?.mount(video);
        return;
    }

    let active = 0;
    let restore = null;
    let stallTimer = null;
    let recentStalls = [];

    function showQuality() {
        status.textContent = choice.value === "auto" ? qualities[active].textContent : "";
    }

    function clearStall() {
        clearTimeout(stallTimer);
        stallTimer = null;
    }

    function switchTo(index) {
        if (index === active || !qualities[index]) return;
        restore ??= {
            position: video.currentTime,
            resume: !video.paused && !video.ended,
            rate: video.playbackRate,
        };
        clearStall();
        recentStalls = [];
        active = index;
        showQuality();
        video.src = qualities[active].dataset.src;
        video.load();
    }

    function lowerQuality() {
        if (choice.value !== "auto" || active + 1 >= qualities.length) return false;
        switchTo(active + 1);
        return true;
    }

    function buffering() {
        return choice.value === "auto" && active + 1 < qualities.length && !restore
            && !video.paused && !video.seeking && !video.ended
            && video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA;
    }

    function onWaiting() {
        if (stallTimer !== null || !buffering()) return;
        stallTimer = setTimeout(() => {
            if (!buffering()) {
                clearStall();
                return;
            }
            const now = performance.now();
            recentStalls = recentStalls.filter((started) => now - started <= 30_000);
            recentStalls.push(now);
            if (recentStalls.length >= 2) {
                lowerQuality();
                return;
            }
            stallTimer = setTimeout(() => {
                clearStall();
                if (buffering()) lowerQuality();
            }, 5_000);
        }, 1_000);
    }

    function onError() {
        if (!video.error || video.error.code === MediaError.MEDIA_ERR_ABORTED) return;
        clearStall();
        if (!lowerQuality()) {
            restore = null;
            status.textContent = "This quality could not play.";
        }
    }

    choice.addEventListener("change", () => {
        clearStall();
        recentStalls = [];
        const index = choice.value === "auto" ? 0
            : qualities.findIndex((option) => option.value === choice.value);
        if (index === active) showQuality();
        else switchTo(index);
        if (video.error) onError();
    });

    video.addEventListener("loadedmetadata", () => {
        if (!restore) return;
        const { position, resume, rate } = restore;
        restore = null;
        if (Number.isFinite(position) && position > 0) {
            video.currentTime = Number.isFinite(video.duration)
                ? Math.min(position, video.duration) : position;
        }
        video.playbackRate = rate;
        if (resume) video.play().catch(() => {});
    });
    video.addEventListener("waiting", onWaiting);
    video.addEventListener("stalled", onWaiting);
    video.addEventListener("error", onError);
    for (const event of ["playing", "pause", "seeking", "ended"]) {
        video.addEventListener(event, clearStall);
    }

    showQuality();
    controls.hidden = false;
    if (video.error) onError();
    window.WispPlayer?.mount(video, { quality: controls });
})();
