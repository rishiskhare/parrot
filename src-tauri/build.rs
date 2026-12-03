fn main() {
    // ONNX Runtime's prebuilt CoreML code calls ___isPlatformVersionAtLeast
    // from clang's runtime library. std defines it too, but LTO drops that
    // copy (rust-lang/rust#164915, pykeio/ort#681), so link clang's runtime.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-fapple-link-rtlib");
    }
    tauri_build::build()
}
