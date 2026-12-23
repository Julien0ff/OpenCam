//! Icône et informations de version de l'exécutable Windows.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=OPENCAM_VERSION");

    // L'outil de ressources n'est disponible que sur une machine Windows.
    let target_is_windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !(cfg!(windows) && target_is_windows) {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/icon.ico")
        .set("ProductName", "OpenCam")
        .set("FileDescription", "OpenCam");
    if let Ok(version) = std::env::var("OPENCAM_VERSION") {
        resource.set("ProductVersion", &version).set("FileVersion", &version);
    }
    resource.compile().expect("ressources Windows");
}
