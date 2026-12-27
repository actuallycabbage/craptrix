//! `syphon-core` bundles Syphon.framework but can only tell the linker about
//! it for its own binaries. Do the same for ours, and pass the location on.
//! A packaged app will need the framework in Contents/Frameworks instead.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if let Ok(dir) = std::env::var("DEP_SYPHON_FRAMEWORK_DIR") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
        println!("cargo:framework_dir={dir}");
    }
}
