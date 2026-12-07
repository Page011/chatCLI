use slint_build::CompilerConfiguration;

fn main() {
    // The test harness and the whole window for the layout check are built with element debug
    // info, which the tests' element lookups need; the app is built without. The app goes last:
    // `include_modules!` reads the last one built.
    for test_ui in ["tests/harness.slint", "tests/window.slint"] {
        slint_build::compile_with_config(
            test_ui,
            CompilerConfiguration::new().with_debug_info(true),
        )
        .unwrap();
    }
    slint_build::compile("ui/app.slint").unwrap();
}
