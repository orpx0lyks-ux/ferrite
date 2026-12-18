// Pas de console en production sous Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `ferrite.exe --ferrite-gardien` : surveille Ferrite au lieu de l'ouvrir.
    ferrite_lib::automation::job::guardian_main_if_requested();
    ferrite_lib::automation::job::enable_guardian();
    ferrite_lib::run();
}
