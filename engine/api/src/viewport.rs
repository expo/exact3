//! Layout viewport source identity and field table shared across hosts (LLP 1210.000 D1).

/// Reserved resource source answered before the app data seam.
pub const SOURCE: &str = "exactViewport";

/// Fields an app may declare on the viewport source, filled by name.
pub const FIELDS: &[&str] = &[
    "width",
    "height",
    "devicePixelRatio",
    "safeAreaTop",
    "safeAreaRight",
    "safeAreaBottom",
    "safeAreaLeft",
    "segments",
    "keyboardHeight",
    "prefersReducedMotion",
    "prefersReducedTransparency",
    "prefersContrast",
    "prefersColorScheme",
    "colorGamut",
    "dynamicRange",
    "displayMode",
    "devicePosture",
    "horizontalViewportSegments",
    "verticalViewportSegments",
    "pointer",
    "hover",
    "gpuTier",
    "accessibilityTextSize",
    "update",
];
