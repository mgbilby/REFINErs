pub mod demo;
pub mod duckdb;
pub mod memory;
pub mod replace_view;
pub mod srv_client;
pub mod state;
pub mod terminal;

#[cfg(target_arch = "wasm32")]
pub mod app;
#[cfg(target_arch = "wasm32")]
pub mod export_view;
#[cfg(target_arch = "wasm32")]
pub mod terminal_view;
#[cfg(target_arch = "wasm32")]
pub mod views;
