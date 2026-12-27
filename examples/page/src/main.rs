//! The example page as a program.

fn main() -> std::io::Result<()> {
    stormsettings_api::serve(example_page::Example::default())
}
