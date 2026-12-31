//! Sofafin: a native, controller-first Jellyfin client for Steam Deck and gamescope.

pub mod app;
pub mod blurhash;
pub mod controller;
pub mod format;
pub mod headless;
pub mod http;
pub mod i18n;
pub mod images;
pub mod inhibit;
pub mod input;
pub mod jellyfin;
pub mod markdown;
pub mod model;
pub mod mpv;
pub mod osk;
pub mod playback;
pub mod player_ui;
pub mod pointer;
pub mod sdl;
pub mod settings;
pub mod shell;
pub mod steam;
pub mod update;
pub mod view;

/// Generated from `ui/*.slint`.
#[allow(missing_debug_implementations)]
pub mod ui {
    slint::include_modules!();
}

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
