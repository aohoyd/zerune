//! Zerune on the six-unit square grid of the official UI logo (packages/ui/src/components/logo.tsx).
//! Each rectangle is (x, y, width, height, counter shadow) in logo units.
pub(crate) const RECTS: &[(u8, u8, u8, u8, bool)] = &[
    // z
    (0, 6, 24, 6, false), (18, 12, 6, 6, false), (6, 18, 12, 6, false),
    (0, 24, 6, 6, false), (0, 30, 24, 6, false), (6, 24, 18, 6, true),
    // e
    (30, 6, 24, 6, false), (30, 12, 6, 24, false), (48, 12, 6, 12, false),
    (36, 18, 12, 6, false), (36, 30, 18, 6, false), (36, 24, 18, 6, true),
    // r
    (60, 6, 6, 30, false), (66, 12, 6, 6, false), (72, 6, 12, 6, false),
    // u
    (90, 6, 6, 24, false), (108, 6, 6, 30, false), (96, 30, 12, 6, false),
    (96, 18, 12, 12, true),
    // n
    (120, 6, 18, 6, false), (120, 12, 6, 24, false), (138, 12, 6, 24, false),
    (126, 18, 12, 18, true),
    // e
    (150, 6, 24, 6, false), (150, 12, 6, 24, false), (168, 12, 6, 12, false),
    (156, 18, 12, 6, false), (156, 30, 18, 6, false), (156, 24, 18, 6, true),
];
