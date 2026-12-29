//! Points the linker (and the runtime rpath) at the libbloodmpv dylib.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=BLOODMPV_LIB_DIR");
    // libbloodmpv location: BLOODMPV_LIB_DIR override, else the bundled build
    // under target/bloodmpv/lib, then the bloodmpv checkout's target directory.
    let dir = std::env::var("BLOODMPV_LIB_DIR").ok().unwrap_or_else(|| {
        [
            "target/bloodmpv/lib",
            "/Users/anhnt/Projects/bloodmpv/target",
        ]
        .into_iter()
        .find(|d| std::path::Path::new(d).join("libbloodmpv.dylib").exists())
        .unwrap_or("/Users/anhnt/Projects/bloodmpv/target")
        .to_string()
    });
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
}
