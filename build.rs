fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("material-dark".into());
    slint_build::compile_with_config("slint-project.json", config).unwrap();
}