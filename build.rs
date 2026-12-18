fn main() {
    println!("cargo:rerun-if-changed=assets/icon.png");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let path =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tty-rs.ico");
        image::open("assets/icon.png")
            .expect("icon.png")
            .resize_exact(256, 256, image::imageops::FilterType::Lanczos3)
            .save_with_format(&path, image::ImageFormat::Ico)
            .expect("ICO export");
        winresource::WindowsResource::new()
            .set_icon(path.to_str().unwrap())
            .set("ProductName", "tty-rs")
            .set("FileDescription", "tty-rs Serial Terminal")
            .compile()
            .expect("Windows icon resource");
    }
}
