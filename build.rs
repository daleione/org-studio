fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=src/ios");
        cc::Build::new()
            .compiler("/usr/bin/clang")
            .files([
                "src/ios/native.m",
                "src/ios/library.m",
                "src/ios/continue_cell.m",
                "src/ios/chrome.m",
                "src/ios/frame_clock.m",
                "src/ios/appearance.m",
                "src/ios/overview.m",
            ])
            .flag("-fobjc-arc")
            .flag("-fmodules")
            .compile("org_studio_ios");
        println!("cargo:rustc-link-lib=framework=UIKit");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
    }
}
