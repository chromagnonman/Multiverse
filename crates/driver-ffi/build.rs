use std::{env, error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=cpp/sensor_hal.cpp");
    println!("cargo:rerun-if-changed=cpp/sensor_hal.hpp");

    cc::Build::new()
        .cpp(true)
        .file("cpp/sensor_hal.cpp")
        .include("cpp")
        .flag_if_supported("-std=c++20")
        .compile("sensor_hal");

    let bindings = bindgen::Builder::default()
        .header("cpp/sensor_hal.hpp")
        .allowlist_function("sensor_hal.*")
        .allowlist_type("Hal.*")
        .allowlist_type("SensorHal")
        .rustified_enum("HalStatus")
        // Tell Cargo to rerun bindgen when this header or its included headers change.
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()?;

    let out_path = PathBuf::from(env::var("OUT_DIR")?);
    bindings.write_to_file(out_path.join("bindings.rs"))?;

    Ok(())
}
