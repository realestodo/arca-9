## Summary

Briefly describe what this PR changes and why.

## Spec / ADR References

List any relevant specifications (`specs/`) or ADRs (`adrs/`), or write "N/A".

## Verification Checklist

- [ ] Added or updated tests reproducing the target behavior/failure mode
- [ ] `cargo fmt --manifest-path runtime/Cargo.toml --all --check`
- [ ] `cargo clippy --manifest-path runtime/Cargo.toml --locked --workspace --all-targets -- -D warnings`
- [ ] `cargo test --manifest-path runtime/Cargo.toml --locked --workspace`
- [ ] `python3 tools/validate_repo.py`
- [ ] `python3 tools/oracle/verify.py` (when touching core semantics or schemas)
- [ ] Connector tests (`connectors/typescript`, `connectors/react`, `connectors/swiftui`) as applicable
