#[path = "src/supabase_key.rs"]
mod supabase_key;

use std::{env, fs, path::PathBuf};

const MASK: u8 = 0xA7;

fn main() {
    println!("cargo:rerun-if-changed=assets/Studio-IA.ico");
    println!("cargo:rerun-if-env-changed=SUPABASE_URL");
    println!("cargo:rerun-if-env-changed=SUPABASE_ANON_KEY");
    println!("cargo:rerun-if-env-changed=GITHUB_REF");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winres::WindowsResource::new();
        resources
            .set_icon("assets/Studio-IA.ico")
            .set("FileDescription", "Studio IA")
            .set("ProductName", "Studio IA");
        resources
            .compile()
            .expect("Could not embed the Studio IA Windows icon.");
    }

    let url = build_value("SUPABASE_URL");
    let key = build_value("SUPABASE_ANON_KEY");
    let is_release_build = env::var("PROFILE").as_deref() == Ok("release");
    let is_release_tag = match env::var("GITHUB_REF") {
        Ok(reference) => reference.starts_with("refs/tags/"),
        Err(env::VarError::NotPresent) => false,
        Err(env::VarError::NotUnicode(_)) => panic!("GITHUB_REF must be UTF-8."),
    };

    if is_release_build && is_release_tag && (url.is_empty() || key.is_empty()) {
        panic!("Tagged release builds require SUPABASE_URL and SUPABASE_ANON_KEY.");
    }
    if url.is_empty() != key.is_empty() {
        panic!("Provide both Supabase public configuration values, or neither.");
    }
    if !url.is_empty() && !url.starts_with("https://") {
        panic!("SUPABASE_URL must use HTTPS.");
    }
    if !key.is_empty() && !supabase_key::is_public_key(&key) {
        panic!("SUPABASE_ANON_KEY must be an anon or publishable public key.");
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let generated = format!(
        "pub const EMBEDDED_SUPABASE_URL: &[u8] = &{:?};\n\
         pub const EMBEDDED_SUPABASE_ANON_KEY: &[u8] = &{:?};\n",
        obfuscate(&url),
        obfuscate(&key)
    );
    fs::write(out_dir.join("supabase_config.rs"), generated)
        .expect("Could not write generated Supabase configuration.");
}

fn build_value(name: &str) -> String {
    match env::var(name) {
        Ok(value) => value.trim().to_owned(),
        Err(env::VarError::NotPresent) => String::new(),
        Err(env::VarError::NotUnicode(_)) => panic!("{name} must be UTF-8."),
    }
}

fn obfuscate(value: &str) -> Vec<u8> {
    value
        .bytes()
        .enumerate()
        .map(|(index, byte)| byte ^ MASK.wrapping_add((index as u8).wrapping_mul(31)))
        .collect()
}
