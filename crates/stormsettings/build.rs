use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let theme = PathBuf::from(std::env::var("OUT_DIR")?).join("theme");
    stormdesk_theme::write_slint_theme(&theme)?;
    // The tests find elements by their labels.
    let debug = std::env::var("PROFILE")? == "debug";
    let config = slint_build::CompilerConfiguration::new()
        .with_include_paths(vec![theme])
        .with_debug_info(debug);
    slint_build::compile_with_config("ui/settings.slint", config)?;
    Ok(())
}
