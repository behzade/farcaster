package dev.gpui.mobile;

/** A minimal UTF-16 replacement between two snapshots of the Android editor. */
record ImeTextEdit(int start, int oldEnd, int newEnd) {
    static int backspaceStart(CharSequence text, int anchor, int focus) {
        int start = Math.min(anchor, focus);
        if (anchor != focus || start == 0) return start;
        return Character.offsetByCodePoints(text, start, -1);
    }

    static ImeTextEdit between(String before, String after) {
        if (before.equals(after)) return null;

        int shortest = Math.min(before.length(), after.length());
        int prefix = 0;
        while (prefix < shortest) {
            int codePoint = after.codePointAt(prefix);
            if (codePoint != before.codePointAt(prefix)) break;
            prefix += Character.charCount(codePoint);
        }
        int suffix = 0;
        while (suffix < shortest - prefix) {
            int codePoint = after.codePointBefore(after.length() - suffix);
            if (codePoint != before.codePointBefore(before.length() - suffix)) break;
            suffix += Character.charCount(codePoint);
        }
        return new ImeTextEdit(prefix, before.length() - suffix, after.length() - suffix);
    }
}
