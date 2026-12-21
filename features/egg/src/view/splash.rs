//! First-launch outlines for the Zerune blocks in `logo::RECTS`.
//! As in packages/app/src/new-session/wordmark.tsx, each letter is one
//! path so its contours share one progress value. Counter shadows are fill only.

use super::{logo, rest_geo};

pub const WORDMARK_VIEW_W: f32 = logo::W as f32;
pub const WORDMARK_VIEW_H: f32 = logo::H as f32;
pub const WORDMARK_PATHS: [&str; logo::LETTER_COUNT] = [
    "M0 6H24V18H18V12H0ZM6 18H18V24H6ZM0 24H6V30H24V36H0Z",
    "M54 24H36V30H54V36H30V6H54ZM36 18H48V12H36Z",
    "M60 6H66V12H72V18H66V36H60ZM72 6H84V12H72Z",
    "M90 6H96V30H90ZM108 6H114V36H96V30H108Z",
    "M138 12H126V36H120V6H138ZM144 36H138V12H144Z",
    "M174 24H156V30H174V36H150V6H174ZM156 18H168V12H156Z",
];

/// Use the same rounded origin and pin pitch as the draft beneath the fade.
pub fn rect(width: f32, top: f32) -> [f32; 4] {
    let stage = rest_geo(width, Some(top), false).stage();
    let k = stage.k as f32;
    [stage.x as f32, stage.y as f32, WORDMARK_VIEW_W * k, WORDMARK_VIEW_H * k]
}
