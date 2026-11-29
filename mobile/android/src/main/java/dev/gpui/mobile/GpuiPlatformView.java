package dev.gpui.mobile;

// GPUI probes these lifecycle hooks even when the app has no embedded platform views.
public final class GpuiPlatformView {
    private GpuiPlatformView() {}

    public static void pauseAll() {}
    public static void resumeAll() {}
    public static void disposeAll() {}
}
