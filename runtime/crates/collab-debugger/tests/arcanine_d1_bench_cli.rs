use std::process::Command;

#[test]
fn focused_d1_benchmark_emits_every_row_family() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-d1-bench"))
        .args([
            "--seed",
            "42",
            "--warmup",
            "1",
            "--samples",
            "2",
            "--candidate-widths",
            "2",
            "--unique-cell-counts",
            "4",
            "--snapshot-cell-counts",
            "4",
        ])
        .output()
        .expect("focused benchmark should execute");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    for row in [
        "concurrent-register-apply",
        "concurrent-register-apply-with-patches",
        "causal-pruning-apply",
        "unique-cell-commit",
        "snapshot-encode",
        "snapshot-decode-validate",
    ] {
        assert!(stdout.contains(row), "missing row {row}: {stdout}");
    }
}
