package dev.gpui.mobile;

import java.util.Objects;

public final class ImeTextEditTest {
    public static void main(String[] args) {
        check("teh ", "the ", new ImeTextEdit(1, 3, 3));
        check("first wrd, rest", "first word, rest", new ImeTextEdit(7, 7, 8));
        check("a😀b", "a😁b", new ImeTextEdit(1, 3, 3));
        check("a😀b", "ab", new ImeTextEdit(1, 3, 1));
        check("before nih after", "before 你 after", new ImeTextEdit(7, 10, 8));
        check("unchanged", "unchanged", null);
        if (ImeTextEdit.backspaceStart("a cat", 5, 5) != 4
                || ImeTextEdit.backspaceStart("a😀", 3, 3) != 1
                || ImeTextEdit.backspaceStart("abcdef", 6, 2) != 2) {
            throw new AssertionError("Backspace must start at the selection or preceding code point");
        }
    }

    private static void check(String before, String after, ImeTextEdit expected) {
        ImeTextEdit actual = ImeTextEdit.between(before, after);
        if (!Objects.equals(expected, actual)) {
            throw new AssertionError("Expected " + expected + ", got " + actual);
        }
        if (actual != null) {
            String applied = before.substring(0, actual.start())
                    + after.substring(actual.start(), actual.newEnd())
                    + before.substring(actual.oldEnd());
            if (!after.equals(applied)) throw new AssertionError("Replacement did not round trip");
        }
    }
}
