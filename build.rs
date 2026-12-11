#[cfg(feature = "humanize")]
fn main() {
    println!("cargo:rerun-if-changed=csrc/sigmadrift_shim.cpp");
    println!("cargo:rerun-if-changed=vendor/sigmadrift/motor_synergy.h");
    cc::Build::new()
        .cpp(true)
        .std("c++20")
        .include("vendor/sigmadrift")
        .file("csrc/sigmadrift_shim.cpp")
        .warnings(true)
        .compile("sigmadrift_shim");
}

#[cfg(not(feature = "humanize"))]
fn main() {}
