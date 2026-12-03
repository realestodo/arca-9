use std::process::Command;

#[test]
fn arcanine_stress_cli_runs_text_scenario() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["text", "--actors", "2", "--changes", "4", "--seed", "5"])
        .output()
        .expect("stress CLI should execute");

    assert!(
        output.status.success(),
        "stress CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("stress CLI output must be UTF-8");
    assert!(stdout.contains("ArcaNine stress: text"));
    assert!(stdout.contains("valid: true"));
    assert!(stdout.contains("total_changes: 4"));
    assert!(stdout.contains("commit_latency_ms"));
    assert!(stdout.contains("apply_latency_ms"));
    assert!(stdout.contains("final_state_hash"));
}

#[cfg(feature = "yjs-bench")]
#[test]
fn arcanine_stress_cli_runs_yjs_text_baseline() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["yjs-text", "--actors", "2", "--changes", "4", "--seed", "5"])
        .output()
        .expect("stress CLI should execute");

    assert!(
        output.status.success(),
        "stress CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("stress CLI output must be UTF-8");
    assert!(stdout.contains("ArcaNine stress: yjs-text"));
    assert!(stdout.contains("valid: true"));
    assert!(stdout.contains("total_changes: 4"));

    // The baseline drives the byte-identical trace of the text scenario, so
    // the visible scalar count must match the text run at the same config.
    let text_output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["text", "--actors", "2", "--changes", "4", "--seed", "5"])
        .output()
        .expect("stress CLI should execute");
    let text_stdout =
        String::from_utf8(text_output.stdout).expect("stress CLI output must be UTF-8");
    let scalars = |report: &str| {
        report
            .lines()
            .find(|line| line.starts_with("visible_text_scalars:"))
            .map(str::to_string)
    };
    assert_eq!(scalars(&stdout), scalars(&text_stdout));

    // --hash-inclusive is an ArcaNine contract measurement and must reject.
    let rejected = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["yjs-text", "--changes", "4", "--hash-inclusive"])
        .output()
        .expect("stress CLI should execute");
    assert!(!rejected.status.success());
}

#[cfg(not(feature = "yjs-bench"))]
#[test]
fn arcanine_stress_cli_yjs_text_requires_yjs_bench_feature() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["yjs-text", "--actors", "2", "--changes", "4", "--seed", "5"])
        .output()
        .expect("stress CLI should execute");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("yjs-bench"),
        "expected feature guidance in stderr, got: {stderr}"
    );
}

#[test]
fn arcanine_stress_cli_runs_relay_concurrent_scenario() {
    let run = |extra: &[&str]| {
        let mut args = vec![
            "relay-concurrent",
            "--rooms",
            "2",
            "--producers",
            "2",
            "--changes",
            "3",
            "--seed",
            "5",
        ];
        args.extend_from_slice(extra);
        Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
            .args(args)
            .output()
            .expect("stress CLI should execute")
    };

    let separate = run(&[]);
    assert!(
        separate.status.success(),
        "stress CLI failed: {}",
        String::from_utf8_lossy(&separate.stderr)
    );
    let stdout = String::from_utf8(separate.stdout).expect("stress CLI output must be UTF-8");
    assert!(stdout.contains("ArcaNine stress: relay-concurrent"));
    assert!(stdout.contains("valid: true"));
    assert!(stdout.contains("rooms: 2"));
    assert!(stdout.contains("producers_per_room: 2"));
    assert!(stdout.contains("changes_per_producer: 3"));
    assert!(stdout.contains("total_ops: 12"));
    assert!(stdout.contains("shared_provider: false"));
    assert!(stdout.contains("room_state_hash[1]:"));

    // Provider sharing changes contention, never semantics: the per-room
    // hashes must be identical to the separate-provider run.
    let shared = run(&["--shared-provider"]);
    assert!(
        shared.status.success(),
        "stress CLI failed: {}",
        String::from_utf8_lossy(&shared.stderr)
    );
    let shared_stdout = String::from_utf8(shared.stdout).expect("stress CLI output must be UTF-8");
    let room_hashes = |report: &str| {
        report
            .lines()
            .filter(|line| line.starts_with("room_state_hash["))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(room_hashes(&stdout), room_hashes(&shared_stdout));

    // Concurrent flags stay scenario-scoped.
    let rejected = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["text", "--rooms", "2"])
        .output()
        .expect("stress CLI should execute");
    assert!(!rejected.status.success());
}

#[test]
fn arcanine_stress_cli_runs_cold_start_scenario() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args([
            "cold-start",
            "--changes",
            "6",
            "--seed",
            "5",
            "--cold-samples",
            "2",
            "--build-batch",
            "4",
        ])
        .output()
        .expect("stress CLI should execute");

    assert!(
        output.status.success(),
        "stress CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("stress CLI output must be UTF-8");
    assert!(stdout.contains("ArcaNine stress: cold-start"));
    assert!(stdout.contains("valid: true"));
    assert!(stdout.contains("history_changes: 6"));
    assert!(stdout.contains("recover_latency_ms: count=2"));
    assert!(stdout.contains("joiner_latency_ms: count=2"));
    assert!(stdout.contains("joiner_replayed_changes: 6"));
    assert!(stdout.contains("joiner_used_snapshot: false"));
    assert!(stdout.contains("latest_snapshot_generation: none"));

    let rejected = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args(["cold-start", "--changes", "4", "--rooms", "2"])
        .output()
        .expect("stress CLI should execute");
    assert!(!rejected.status.success());

    let fs_output = Command::new(env!("CARGO_BIN_EXE_arcanine-stress"))
        .args([
            "cold-start",
            "--provider",
            "filesystem",
            "--changes",
            "6",
            "--seed",
            "5",
            "--cold-samples",
            "2",
            "--build-batch",
            "4",
        ])
        .output()
        .expect("stress CLI should execute");
    assert!(
        fs_output.status.success(),
        "filesystem cold-start CLI failed: {}",
        String::from_utf8_lossy(&fs_output.stderr)
    );
    let fs_stdout = String::from_utf8(fs_output.stdout).expect("stress CLI output must be UTF-8");
    assert!(fs_stdout.contains("valid: true"));
    assert!(fs_stdout.contains("provider: filesystem"));
}
