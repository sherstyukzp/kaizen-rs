fn main() {
    // `kaizen-server update` downloads the release built for this target.
    println!(
        "cargo:rustc-env=KAIZEN_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}
