//! The reference GridCraft plugin as a program of its own (`gridcraft_plugin::demo`).
#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    gridcraft_plugin::demo::serve(std::env::args().skip(1));
}
