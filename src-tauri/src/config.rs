//! Names and defaults that are easy to change in one place.
//! The product name also appears in `tauri.conf.json` (productName, window
//! title) and `src/theme/brand.ts`. See README "Renaming the app".

pub const APP_NAME: &str = "Bench";
pub const DB_FILE: &str = "bench.sqlite3";
pub const LOCK_FILE: &str = "bench.lock";
pub const EVENT_CHANNEL: &str = "bench://event";

/// Exactly three project slots.
pub const SLOT_COUNT: i64 = 3;
