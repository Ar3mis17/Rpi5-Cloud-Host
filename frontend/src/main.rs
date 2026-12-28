//! The browser app of Ar3mis Cloud.
//!
//! It runs entirely in the browser and talks to the server through [`api`]. The types and
//! paths of that API come from the `shared` crate, which the server is built with as well.

mod api;
mod app;
mod device;
mod format;
mod pages;
mod session;
mod ui;
mod uploads;

fn main() {
    std::panic::set_hook(Box::new(|info| {
        console_error_panic_hook::hook(info);
        device::show_crash_message();
    }));
    device::remove_boot_message();
    leptos::mount::mount_to_body(app::App);
}
