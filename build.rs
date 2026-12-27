#[cfg(windows)]
#[path = "src/logo.rs"]
mod logo;

#[cfg(windows)]
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=src/logo.rs");
    println!("cargo:rerun-if-changed=build.rs");
    // A single 64 x 64 BGRA bitmap, followed by the ICO transparency mask.
    let mut ico = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for value in [
        40 + 64 * 64 * 4 + 512,
        22,
        40,
        64,
        128,
        0x00200001,
        0,
        0,
        0,
        0,
        0,
        0u32,
    ] {
        ico.extend(value.to_le_bytes());
    }
    let rgba = logo::pixels();
    for row in rgba.as_chunks::<256>().0.iter().rev() {
        for px in row.as_chunks::<4>().0 {
            ico.extend([px[2], px[1], px[0], px[3]])
        }
    }
    ico.resize(ico.len() + 512, 0);
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("DiskMiser.ico");
    std::fs::write(&path, ico).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("FileDescription", "DiskMiser storage explorer")
        .set("ProductName", "DiskMiser")
        .set("CompanyName", "Lighter Journeys")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 DiskMiser contributors",
        )
        .compile()
        .unwrap();
}

#[cfg(not(windows))]
fn main() {}
