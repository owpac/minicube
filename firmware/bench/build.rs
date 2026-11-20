fn main() {
    // Give the ESP-IDF link arguments and cfg values to this crate.
    embuild::espidf::sysenv::output();
    // `esp_idf_spiram` is set when the ESP-IDF settings have
    // CONFIG_SPIRAM=y.
    println!("cargo::rustc-check-cfg=cfg(esp_idf_spiram)");
}
