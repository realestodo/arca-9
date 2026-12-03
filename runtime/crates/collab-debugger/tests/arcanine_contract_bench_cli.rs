use std::process::Command;

#[test]
fn arcanine_contract_bench_cli_runs_mixed_contract_scenario() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-contract-bench"))
        .args([
            "--actors",
            "2",
            "--rounds",
            "4",
            "--seed",
            "42",
            "--chunk-bytes",
            "24",
            "--rollback-every",
            "2",
        ])
        .output()
        .expect("contract benchmark CLI should execute");

    assert!(
        output.status.success(),
        "contract benchmark CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("contract benchmark output must be UTF-8");
    assert!(stdout.contains("ArcaNine contract bench: mixed"));
    assert!(stdout.contains("valid: true"));
    assert!(stdout.contains("total_changes: 5"));
    assert!(stdout.contains("replay_permutations: 3"));
    assert!(stdout.contains("rejected_transactions: 2"));
    assert!(stdout.contains("snapshot_bytes"));
    assert!(stdout.contains("final_state_hash"));
}
