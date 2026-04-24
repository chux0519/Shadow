use std::process::Command;

#[test]
fn tui_headless_smoke_script_passes() {
    run_script("scripts/test-tui-headless.sh");
}

#[test]
fn tui_steering_script_passes() {
    run_script("scripts/test-tui-steering.sh");
}

fn run_script(path: &str) {
    let root = env!("CARGO_MANIFEST_DIR");
    let status = Command::new("bash")
        .arg(path)
        .current_dir(root)
        .env("SHADOW_BIN", format!("{root}/target/debug/shadow-agent"))
        .status()
        .unwrap_or_else(|e| panic!("failed to start {path}: {e}"));
    match status.code() {
        Some(0) => {}
        Some(77) => eprintln!("skipping {path}: headless terminal dependency unavailable"),
        Some(code) => panic!("{path} failed with exit code {code}"),
        None => panic!("{path} terminated by signal"),
    }
}
