//! Tests that run the application against a scripted server and player.

mod controller;
mod fixture;
#[cfg(target_os = "linux")]
mod inhibit;
mod mpv;
mod shell;
mod ui;
