// Pas de console en production sous Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ferrite_lib::run();
}
