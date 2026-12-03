use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::{env, fs, path::PathBuf};

fn main() {
    // The official definition set (ADR-0022 rule R-a) is the only registry source.
    // Its SHA-256 is pinned in schemas/contract-versions.json; a mismatch fails the build.
    //
    // Vendored copies live under `CARGO_MANIFEST_DIR/schemas/` so `collab-snapshot`
    // builds standalone from a packaged crates.io archive. When built inside the
    // monorepo checkout, assert byte-for-bit parity with the root `schemas/` files
    // so drift fails fast.
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let vendored_schemas = manifest_dir.join("schemas");
    let registry_path = vendored_schemas.join("component-registry-official.json");
    let contract_path = vendored_schemas.join("contract-versions.json");
    println!("cargo:rerun-if-changed={}", registry_path.display());
    println!("cargo:rerun-if-changed={}", contract_path.display());

    let source = fs::read(&registry_path).unwrap();
    let contract_bytes = fs::read(&contract_path).unwrap();

    let repo_schemas = manifest_dir.join("../../../schemas");
    if repo_schemas.is_dir() {
        let repo_registry_path = repo_schemas.join("component-registry-official.json");
        let repo_contract_path = repo_schemas.join("contract-versions.json");
        println!("cargo:rerun-if-changed={}", repo_registry_path.display());
        println!("cargo:rerun-if-changed={}", repo_contract_path.display());
        let repo_source = fs::read(&repo_registry_path).unwrap();
        assert_eq!(
            source, repo_source,
            "vendored collab-snapshot/schemas/component-registry-official.json drifted from schemas/component-registry-official.json"
        );
        let repo_contract = fs::read(&repo_contract_path).unwrap();
        assert_eq!(
            contract_bytes, repo_contract,
            "vendored collab-snapshot/schemas/contract-versions.json drifted from schemas/contract-versions.json"
        );
    }

    let contract: serde_json::Value = serde_json::from_slice(&contract_bytes).unwrap();
    let pinned = contract["supporting_profiles"]["component-registry-official"]["sha256"]
        .as_str()
        .unwrap();
    let digest = Sha256::digest(&source);
    let mut actual = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut actual, "{byte:02x}");
    }
    assert_eq!(
        actual, pinned,
        "official component registry checksum mismatch"
    );
    let registry: serde_json::Value = serde_json::from_slice(&source).unwrap();
    assert_eq!(registry["registry_format"], 1);
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("component-registry-official.json"),
        source,
    )
    .unwrap();
}
