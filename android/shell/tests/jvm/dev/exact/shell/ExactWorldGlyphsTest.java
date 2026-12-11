package dev.exact.shell;

import java.util.HashMap;

/**
 * Deterministic JVM regression test for {@link ExactWorldGlyphs} boundary helpers:
 * 1. Face interning fails closed (-1) past MAX_INTERNED_FACES (256) instead of aliasing face 0.
 * 2. shapeLine glyph counts clamp cleanly to [0, MAX_LINE_GLYPHS] (4096).
 * 3. planGlyphBounds computes bounds in double precision and fails closed on oversized (>254 px),
 *    non-finite, empty, or int/short-overflowing glyph rectangles without silent clipping or wrap.
 */
public final class ExactWorldGlyphsTest {
    public static void main(String[] args) {
        testInternKeyFailsClosedPastMaxFaces();
        testClampLineGlyphCount();
        testPlanGlyphBoundsValidatesAndFailsClosed();
        System.out.println("ExactWorldGlyphsTest: all 3 suites passed");
    }

    private static void testInternKeyFailsClosedPastMaxFaces() {
        HashMap<String, Integer> table = new HashMap<>();
        for (int i = 0; i < ExactWorldGlyphs.MAX_INTERNED_FACES; i++) {
            int idx = ExactWorldGlyphs.internKeyIndex(table, "/system/fonts/F" + i + ".ttf#0");
            check(idx == i, "expected sequential face index " + i + ", got " + idx);
        }
        // Re-interning an existing face still returns its stable index.
        int existing = ExactWorldGlyphs.internKeyIndex(table, "/system/fonts/F42.ttf#0");
        check(existing == 42, "existing face must still resolve to 42, got " + existing);

        // 257th distinct face MUST return -1 (fail closed), NEVER 0 (which aliases face 0).
        int overflow = ExactWorldGlyphs.internKeyIndex(table, "/system/fonts/F256.ttf#0");
        check(overflow == -1, "257th face must fail closed with -1, got " + overflow);
        check(table.size() == ExactWorldGlyphs.MAX_INTERNED_FACES, "table size stays bounded at 256");
    }

    private static void testClampLineGlyphCount() {
        check(ExactWorldGlyphs.clampLineGlyphCount(-5) == 0, "negative count clamps to 0");
        check(ExactWorldGlyphs.clampLineGlyphCount(0) == 0, "zero stays 0");
        check(ExactWorldGlyphs.clampLineGlyphCount(128) == 128, "normal count preserved");
        check(ExactWorldGlyphs.clampLineGlyphCount(4096) == 4096, "exact cap preserved");
        check(
                ExactWorldGlyphs.clampLineGlyphCount(50_000) == ExactWorldGlyphs.MAX_LINE_GLYPHS,
                "oversized line clamps to MAX_LINE_GLYPHS");
        check(
                ExactWorldGlyphs.clampLineGlyphCount(Integer.MAX_VALUE) == ExactWorldGlyphs.MAX_LINE_GLYPHS,
                "extreme count clamps to MAX_LINE_GLYPHS");
    }

    private static void testPlanGlyphBoundsValidatesAndFailsClosed() {
        // Normal glyph inside MAX_GLYPH_DIM succeeds with consistent bearing/draw origin.
        ExactWorldGlyphs.GlyphCanvasPlan normal = ExactWorldGlyphs.planGlyphBounds(1.2, -14.5, 11.8, 3.2);
        check(normal != null, "normal glyph bounds must succeed");
        check(normal.x0 == 0 && normal.y0 == -16, "expected padded origin (0, -16)");
        check(normal.width == 13 && normal.height == 21, "expected 13x21 bitmap");
        check(normal.drawX == 0.0f && normal.drawY == 16.0f, "draw offset matches -x0, -y0");

        // Exact boundary 254x254 succeeds.
        ExactWorldGlyphs.GlyphCanvasPlan exactMax = ExactWorldGlyphs.planGlyphBounds(0.0, -252.0, 252.0, 0.0);
        check(exactMax != null && exactMax.width == 254 && exactMax.height == 254, "254x254 boundary passes");

        // Oversized glyph (> 254 px) must fail closed (null) instead of silently clipping.
        check(
                ExactWorldGlyphs.planGlyphBounds(0.0, -300.0, 300.0, 10.0) == null,
                "glyph exceeding MAX_GLYPH_DIM must fail closed");
        check(
                ExactWorldGlyphs.planGlyphBounds(0.0, -20.0, 253.0, 0.0) == null,
                "width 255 > 254 must fail closed");

        // Extreme finite float coordinates that would overflow 32-bit int must fail closed, never wrap.
        check(
                ExactWorldGlyphs.planGlyphBounds(1e30, -1e30, 1e30 + 10.0, -1e30 + 10.0) == null,
                "huge finite bounds must fail closed without int wrap");
        check(
                ExactWorldGlyphs.planGlyphBounds(-3e9, -10.0, -3e9 + 20.0, 10.0) == null,
                "bounds past Short.MIN_VALUE must fail closed");

        // Non-finite or inverted bounds must fail closed.
        check(ExactWorldGlyphs.planGlyphBounds(Double.NaN, 0.0, 10.0, 10.0) == null, "NaN fails closed");
        check(
                ExactWorldGlyphs.planGlyphBounds(0.0, Double.NEGATIVE_INFINITY, 10.0, 10.0) == null,
                "infinity fails closed");
        check(ExactWorldGlyphs.planGlyphBounds(10.0, 0.0, 2.0, 10.0) == null, "inverted bounds fail closed");
    }

    private static void check(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }
}
