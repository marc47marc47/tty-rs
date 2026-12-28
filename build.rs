#[path = "build_icon.rs"]
mod icon;

/// Sizes Windows asks for: title bars and lists (16 to 24), the taskbar and
/// Explorer (32 to 64) and large tiles (128, 256).
const SIZES: [u32; 8] = [16, 20, 24, 32, 48, 64, 128, 256];

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.png");
    println!("cargo:rerun-if-changed=build_icon.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let path =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tty-rs.ico");
        let artwork = image::open("assets/icon.png").expect("icon.png");
        let frames: Vec<_> = SIZES
            .iter()
            .map(|&size| {
                // The artwork's strokes blur below 32 pixels; those sizes are redrawn.
                let image = if size <= 24 {
                    icon::small(size)
                } else {
                    artwork
                        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
                        .into_rgba8()
                };
                image::codecs::ico::IcoFrame::as_png(
                    image.as_raw(),
                    size,
                    size,
                    image::ExtendedColorType::Rgba8,
                )
                .expect("icon frame")
            })
            .collect();
        image::codecs::ico::IcoEncoder::new(std::fs::File::create(&path).expect("ICO file"))
            .encode_images(&frames)
            .expect("ICO export");
        winresource::WindowsResource::new()
            .set_icon(path.to_str().unwrap())
            .set("ProductName", "tty-rs")
            .set("FileDescription", "tty-rs Serial Terminal")
            .compile()
            .expect("Windows icon resource");
    }
}
