//! Terminal user interface built with Ratatui & Crossterm (TEA Architecture).
//! Provides the Roland SP-404MKII styled TUI HUD, dual stereo VU meters with peak hold,
//! live output sink selection, 48kHz/16-bit Sample Crate workstation, and Braille OLED Studio.

pub mod app;
pub mod crate_view;
pub mod screen_view;
pub mod stream_view;
pub mod terminal;
pub mod theme;
pub mod widgets;
pub mod worker;

pub use app::Sp404TuiApp;
