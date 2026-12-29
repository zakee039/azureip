#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    azureip_guard_lib::run()
}
