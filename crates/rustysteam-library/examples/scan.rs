//! Lists the apps of the local Steam installation. Read-only, needs no network.

use rustysteam_library::{Library, find_steam_root};

fn main() -> Result<(), rustysteam_library::LibraryError> {
    let library = Library::scan(&find_steam_root()?)?;
    println!("{} library folders", library.folders.len());
    for app in &library.apps {
        println!(
            "{:>8}  {:<40} {:>6} MiB  installed: {}",
            app.manifest.app_id,
            app.manifest.name,
            app.manifest.size_on_disk >> 20,
            app.manifest.is_installed(),
        );
    }
    Ok(())
}
