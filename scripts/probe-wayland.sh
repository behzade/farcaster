#!/usr/bin/env bash
stop_probe_wayland() {
    local pid
    for pid in "$compositor_pid" "$xvfb_pid"; do
        [ -n "$pid" ] || continue
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
}

start_probe_weston() {
    local logs=$1 attempt
    weston --version >> "$logs/environment.txt"
    Xvfb :99 -screen 0 1280x800x24 -nolisten tcp -ac > "$logs/xvfb.log" 2>&1 &
    xvfb_pid=$!
    for ((attempt=0; attempt<100; attempt++)); do
        [ ! -S /tmp/.X11-unix/X99 ] || break
        kill -0 "$xvfb_pid"
        sleep 0.1
    done
    test -S /tmp/.X11-unix/X99
    DISPLAY=:99 weston --backend=x11-backend.so --use-pixman --no-config \
        --idle-time=0 --width=1280 --height=800 \
        > "$logs/compositor.log" 2>&1 &
    compositor_pid=$!
}

start_probe_wayland() {
    local logs=$1 attempt socket
    compositor_pid=
    xvfb_pid=
    trap stop_probe_wayland EXIT
    # Arch ships Weston without its X11 backend. Headless labwc still provides wl_seat.
    if command -v labwc >/dev/null; then
        # Use a private copy without Arch's CAP_SYS_NICE, which CI containers lack.
        install -m755 "$(command -v labwc)" "$XDG_RUNTIME_DIR/labwc"
        "$XDG_RUNTIME_DIR/labwc" --version >> "$logs/environment.txt"
        WLR_BACKENDS=headless WLR_RENDERER=pixman "$XDG_RUNTIME_DIR/labwc" \
            --config-dir "$XDG_RUNTIME_DIR" \
            > "$logs/compositor.log" 2>&1 &
        compositor_pid=$!
    else
        start_probe_weston "$logs"
    fi
    for ((attempt=0; attempt<100; attempt++)); do
        kill -0 "$compositor_pid" 2>/dev/null || break
        for socket in "$XDG_RUNTIME_DIR"/wayland-*; do
            [ -S "$socket" ] || continue
            export WAYLAND_DISPLAY="${socket##*/}"
            break 2
        done
        sleep 0.1
    done
    if [ -z "${WAYLAND_DISPLAY:-}" ]; then
        cat "$logs/compositor.log"
        return 1
    fi
    local info_command=wayland-info
    if ! command -v "$info_command" >/dev/null; then
        info_command=weston-info
    fi
    timeout 10s "$info_command" > "$logs/wayland-info.txt" 2>&1
    grep -q wl_seat "$logs/wayland-info.txt"
}
