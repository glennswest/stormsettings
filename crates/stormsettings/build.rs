use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    let theme = out.join("theme");
    stormdesk_theme::write_slint_theme(&theme)?;
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new().with_include_paths(vec![theme]),
    )?;
    Ok(())
}
