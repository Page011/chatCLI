use slint_build::CompilerConfiguration;

fn main() {
    // The test harness is built with element debug info, which the tests' element lookups need;
    // the app is built without. The app goes last: `include_modules!` reads the last one built.
    slint_build::compile_with_config(
        "tests/harness.slint",
        CompilerConfiguration::new().with_debug_info(true),
    )
    .unwrap();
    slint_build::compile("ui/app.slint").unwrap();
}
