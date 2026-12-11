//! Library re-exports so the widget binary can use the aquarium core.

// Shared diagnostic macros (defined here so both bin and lib can use them).
macro_rules! note {
    ($tr:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::sys::is_turkish() { eprintln!($tr $(, $arg)*) } else { eprintln!($en $(, $arg)*) }
    };
}

macro_rules! text2 {
    ($tr:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::sys::is_turkish() { format!($tr $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}

pub(crate) use note;
pub(crate) use text2;

pub mod app;
pub mod fish;
pub mod flags;
pub mod gfx;
pub mod hud;
pub mod lang;
pub mod scene;
pub mod sim;
pub mod sys;
pub mod util;
