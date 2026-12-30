fn main() -> std::io::Result<()> {
    for name in ["LOBO_VERSION", "LOBO_COMMIT", "LOBO_DATE"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        return Ok(());
    }
    zgx_script::build::bundle("ui", "app")
}
