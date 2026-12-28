fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/workshopdl.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/workshopdl.ico")
            .set("ProductName", "WorkshopDL")
            .set("FileDescription", "WorkshopDL")
            .set("OriginalFilename", "workshopdl.exe")
            .set("LegalCopyright", "MIT License");
        resource.compile().expect("could not embed the icon");
    }
}
