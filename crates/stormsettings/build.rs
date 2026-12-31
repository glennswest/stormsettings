use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    let theme = out.join("theme");
    stormdesk_theme::write_slint_theme(&theme)?;
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new()
            .with_include_paths(vec![theme])
            // The window's tests find its elements by this; a release has no use for it.
            .with_debug_info(std::env::var("PROFILE").is_ok_and(|p| p == "debug")),
    )?;
    Ok(())
}
