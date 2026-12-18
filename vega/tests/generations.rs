#![cfg(unix)]
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Host {
    _temp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    state: PathBuf,
    artifacts: PathBuf,
}
impl Host {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("vega generations space ")
            .tempdir()
            .unwrap();
        let physical = temp.path().canonicalize().unwrap();
        let home = physical.join("home");
        let data = physical.join("data");
        let state = physical.join("state");
        let artifacts = physical.join("artifacts");
        for path in [&home, &data, &state, &artifacts] {
            fs::create_dir(path).unwrap();
        }
        let host = Self {
            _temp: temp,
            home,
            data,
            state,
            artifacts,
        };
        host.build("first");
        host
    }
    fn root(&self) -> PathBuf {
        self.data.join("vega/install")
    }
    fn bin(&self, name: &str) -> PathBuf {
        self.home.join(".local/bin").join(name)
    }
    fn build(&self, version: &str) {
        fs::copy(env!("CARGO_BIN_EXE_vega"), self.artifacts.join("vega")).unwrap();
        let mut lines = String::new();
        for name in [
            "vega",
            "vega-post",
            "vega-config",
            "vega-lanista",
            "vega-mux",
            "vega_uber_capture",
            "git",
        ] {
            let path = self.artifacts.join(name);
            if name != "vega" {
                fs::write(&path, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{name} 0.1.0-dev ({version})'; else echo '{name} {version}'; fi\n")).unwrap();
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            let package = if name == "git" {
                "path+file:///repo/shims/git#0.1.0"
            } else {
                "path+file:///repo/plugins/fake#0.1.0"
            };
            lines.push_str(&format!("{package} {}\n", path.display()));
        }
        fs::write(self.artifacts.join("list"), lines).unwrap();
    }
    fn command(&self, exe: &Path) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env_clear()
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("PATH", std::env::var_os("PATH").unwrap());
        cmd
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(Path::new(env!("CARGO_BIN_EXE_vega")))
            .args(args)
            .output()
            .unwrap()
    }
    fn install(&self) -> Output {
        self.command(Path::new(env!("CARGO_BIN_EXE_vega")))
            .args(["install", "publish", "--artifacts"])
            .arg(self.artifacts.join("list"))
            .arg("--checkout")
            .arg(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap()
    }
    fn selected(&self) -> PathBuf {
        fs::read_link(self.root().join("current")).unwrap()
    }
    fn receipt(&self) -> Value {
        serde_json::from_slice(&fs::read(self.selected().join("receipt.json")).unwrap()).unwrap()
    }
    fn expect_name(&self, name: &str, version: &str) {
        let out = self.command(&self.bin(name)).output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            format!("{name} {version}")
        );
    }
}
fn ok(out: Output) {
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn fresh_second_install_and_one_name_and_all_rollback_include_unchanged_shim_paths() {
    let host = Host::new();
    ok(host.install());
    host.expect_name("vega-mux", "first");
    let first = host.selected();
    let shim = host.home.join(".local/share/vega/shims/bin/git");
    assert!(shim.is_symlink());
    let shim_target = fs::read_link(&shim).unwrap();
    host.build("second");
    ok(host.install());
    assert_ne!(first, host.selected());
    host.expect_name("vega-mux", "second");
    ok(host.run(&["install", "rollback", "mux"]));
    host.expect_name("vega-mux", "first");
    host.expect_name("vega-post", "second");
    assert_eq!(fs::read_link(&shim).unwrap(), shim_target);
    // Reverse the one-name selection, then roll the complete install back.
    ok(host.run(&["install", "rollback", "vega-mux"]));
    host.expect_name("vega-mux", "second");
    ok(host.run(&["install", "rollback", "vega_uber_capture"]));
    host.expect_name("vega_uber_capture", "first");
    ok(host.run(&["install", "rollback", "--all"]));
    host.expect_name("vega-post", "first");
    host.expect_name("vega-mux", "first");
    let out = host.command(&shim).output().unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "git first");
}

#[test]
fn flat_cargo_install_without_receipt_is_seeded_and_restorable() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega").parent().unwrap()).unwrap();
    for name in [
        "vega",
        "vega-post",
        "vega-config",
        "vega-lanista",
        "vega-mux",
        "vega_uber_capture",
    ] {
        fs::copy(host.artifacts.join(name), host.bin(name)).unwrap();
    }
    let mut cargo = String::from("[v1]\n");
    for name in [
        "vega",
        "vega-post",
        "vega-config",
        "vega-lanista",
        "vega-mux",
        "vega_uber_capture",
    ] {
        let owner = if name == "vega_uber_capture" {
            "vega-uber"
        } else {
            name
        };
        cargo.push_str(&format!(
            "\"{owner} 0.1.0 (path+file:///repo)\" = [\"{name}\"]\n"
        ));
    }
    fs::write(host.home.join(".local/.crates.toml"), cargo).unwrap();
    let shim_root = host.home.join(".local/share/vega/shims");
    fs::create_dir_all(shim_root.join("bin")).unwrap();
    fs::copy(host.artifacts.join("git"), shim_root.join("bin/git")).unwrap();
    fs::write(
        shim_root.join(".crates.toml"),
        "[v1]\n\"git-shim 0.1.0 (path+file:///repo/shims/git)\" = [\"git\"]\n",
    )
    .unwrap();
    let foreign = host.bin("vega-foreign");
    fs::write(&foreign, "host owned").unwrap();
    host.build("new");
    // Every changed regular file requires a receipt or operator review.
    // Historical Cargo names are insufficient.
    let out = host.install();
    assert!(!out.status.success());
    assert!(!host.root().join("current").exists());
    // An exact new-artifact match is sufficient even without a receipt.
    fs::copy(host.artifacts.join("git"), shim_root.join("bin/git")).unwrap();
    fs::copy(
        host.bin("vega_uber_capture"),
        host.artifacts.join("vega_uber_capture"),
    )
    .unwrap();
    ok(host.run(&[
        "install",
        "attest",
        "--reviewed",
        "vega-post",
        "vega-config",
        "vega-lanista",
        "vega-mux",
    ]));
    ok(host.install());
    host.expect_name("vega-post", "new");
    assert!(!host.bin("vega-post").is_symlink());
    ok(host.run(&["install", "rollback", "--all"]));
    host.expect_name("vega-post", "first");
    host.expect_name("vega_uber_capture", "first");
    assert_eq!(fs::read_to_string(foreign).unwrap(), "host owned");
}

#[test]
fn receipt_owned_flat_layout_and_unowned_collision_and_build_failure() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-post").parent().unwrap()).unwrap();
    fs::write(host.bin("vega-post"), "unrelated file").unwrap();
    let out = host.install();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("unowned or changed path"));
    assert_eq!(
        fs::read_to_string(host.bin("vega-post")).unwrap(),
        "unrelated file"
    );
    use sha2::{Digest, Sha256};
    fs::create_dir_all(host.state.join("vega")).unwrap();
    fs::write(host.state.join("vega/install-receipt.json"), json!({"files": [{"path": host.bin("vega-post"), "sha256": format!("{:x}", Sha256::digest(b"unrelated file"))}]}).to_string()).unwrap();
    fs::set_permissions(host.bin("vega-post"), fs::Permissions::from_mode(0o755)).unwrap();
    ok(host.install());
    let selected = host.selected();
    fs::remove_file(host.artifacts.join("vega-config")).unwrap();
    let out = host.install();
    assert!(!out.status.success());
    assert_eq!(host.selected(), selected);
    host.expect_name("vega-post", "first");
}

#[test]
fn missing_artifact_reports_broken_generation_and_rollback_repairs_the_name() {
    let host = Host::new();
    ok(host.install());
    host.build("second");
    ok(host.install());
    let receipt = host.receipt();
    let path = PathBuf::from(receipt["entries"]["vega-mux"]["artifact"].as_str().unwrap());
    fs::remove_file(path).unwrap();
    let selected = host.selected();
    let out = host.run(&["install", "rollback", "post"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("broken generation"));
    assert_eq!(selected, host.selected());
    let out = host
        .command(Path::new(env!("CARGO_BIN_EXE_vega")))
        .args(["mux"])
        .env(
            "PATH",
            std::env::join_paths([host.bin("vega").parent().unwrap(), host.artifacts.as_path()])
                .unwrap(),
        )
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("broken generation"));
    ok(host.run(&["install", "rollback", "mux"]));
    host.expect_name("vega-mux", "first");
}

#[test]
fn journal_recovers_both_sides_of_the_atomic_switch() {
    let host = Host::new();
    ok(host.install());
    let first = host.selected();
    host.build("second");
    ok(host.install());
    let second = host.selected();
    let receipt = host.receipt();
    let links: serde_json::Map<String, Value> = receipt["entries"]
        .as_object()
        .unwrap()
        .keys()
        .map(|name| {
            let public = if name == "shims/git" {
                host.home.join(".local/share/vega/shims/bin/git")
            } else {
                host.bin(name)
            };
            (public.display().to_string(), public_identity(&public))
        })
        .collect();
    for switched in [false, true] {
        fs::remove_file(host.root().join("current")).unwrap();
        symlink(
            if switched { &second } else { &first },
            host.root().join("current"),
        )
        .unwrap();
        fs::write(
            host.root().join("journal.json"),
            json!({"before": first, "after": second, "links": links}).to_string(),
        )
        .unwrap();
        ok(host.run(&["install", "recover"]));
        assert_eq!(host.selected(), second);
        assert!(!host.root().join("journal.json").exists());
        host.expect_name("vega-post", "second");
    }
}

#[test]
fn generations_keep_three_recent_and_running_image_even_after_more_installs() {
    let host = Host::new();
    ok(host.install());
    let receipt = host.receipt();
    let image = PathBuf::from(
        receipt["entries"]["vega-post"]["artifact"]
            .as_str()
            .unwrap(),
    );
    fs::create_dir_all(host.state.join("vega")).unwrap();
    fs::write(
        host.state.join("vega/post-relay-test.json"),
        json!({"exe": host.bin("vega-post"), "image": image, "image_certain": true}).to_string(),
    )
    .unwrap();
    for version in ["2", "3", "4", "5"] {
        host.build(version);
        ok(host.install());
    }
    assert!(
        image.is_file(),
        "busy worker's mapped image must remain available"
    );
    fs::remove_file(host.state.join("vega/post-relay-test.json")).unwrap();
    let mut generations: Vec<_> = fs::read_dir(host.root().join("generations"))
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    generations.sort_by_key(|e| e.metadata().unwrap().modified().unwrap());
    for (i, entry) in generations.iter().enumerate() {
        fs::File::open(entry.path())
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(i as u64))
            .unwrap();
    }
    fs::write(host.state.join("vega/post-relay-test.json"),
        json!({"exe": host.bin("vega-post"), "image": host.receipt()["entries"]["vega-post"]["artifact"], "image_certain": false}).to_string()).unwrap();
    host.build("6");
    ok(host.install());
    assert!(
        image.exists(),
        "uncertain evidence must keep both old and selected candidates"
    );
    fs::remove_file(host.state.join("vega/post-relay-test.json")).unwrap();
    let mut aged: Vec<_> = fs::read_dir(host.root().join("generations"))
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    aged.sort_by_key(|e| e.metadata().unwrap().modified().unwrap());
    for (i, entry) in aged.iter().enumerate() {
        fs::File::open(entry.path())
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(i as u64))
            .unwrap();
    }
    host.build("7");
    ok(host.install());
    assert!(!image.exists());
    assert_eq!(
        fs::read_dir(host.root().join("generations"))
            .unwrap()
            .count(),
        3
    );
}

#[test]
fn full_rollback_after_one_name_uses_the_previous_install_snapshot() {
    let host = Host::new();
    ok(host.install());
    host.build("second");
    ok(host.install());
    ok(host.run(&["install", "rollback", "mux"]));
    host.expect_name("vega-mux", "first");
    ok(host.run(&["install", "rollback", "--all"]));
    host.expect_name("vega-mux", "first");
    host.expect_name("vega-post", "first");
}

#[test]
fn unknown_install_flags_fail_before_writing_and_concurrent_publications_serialize() {
    let host = Host::new();
    for args in [
        vec!["install", "--unknown"],
        vec!["install", "rollback", "--unknown"],
        vec!["install", "recover", "--all"],
    ] {
        let out = host.run(&args);
        assert_eq!(out.status.code(), Some(2));
        assert!(!host.root().exists());
    }
    let start = || {
        host.command(Path::new(env!("CARGO_BIN_EXE_vega")))
            .args(["install", "publish", "--artifacts"])
            .arg(host.artifacts.join("list"))
            .arg("--checkout")
            .arg(env!("CARGO_MANIFEST_DIR"))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = start();
    let second = start();
    ok(first.wait_with_output().unwrap());
    ok(second.wait_with_output().unwrap());
    host.expect_name("vega-mux", "first");
    assert!(!host.root().join("journal.json").exists());
    assert!(!host.receipt()["previous"].as_object().unwrap().is_empty());
}

#[test]
fn interrupted_conversion_recovers_flat_and_link_paths_and_preserves_a_changed_path() {
    use sha2::{Digest, Sha256};
    let host = Host::new();
    ok(host.install());
    let first = host.selected();
    let original = fs::read(host.bin("vega-mux")).unwrap();
    host.build("second");
    ok(host.install());
    let second = host.selected();
    let mux = host.bin("vega-mux");
    let post = host.bin("vega-post");
    // One old flat name has not converted yet. Another already points through current.
    fs::remove_file(&mux).unwrap();
    fs::write(&mux, &original).unwrap();
    fs::set_permissions(&mux, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(host.root().join("current")).unwrap();
    symlink(&first, host.root().join("current")).unwrap();
    let journal = json!({"before": first, "after": second, "links": {
        mux.display().to_string(): {"sha256": format!("{:x}", Sha256::digest(&original))},
        post.display().to_string(): public_identity(&post)
    }});
    fs::write(host.root().join("journal.json"), journal.to_string()).unwrap();
    fs::write(&mux, "operator changed it").unwrap();
    let out = host.run(&["install", "recover"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("unowned or changed path"));
    assert_eq!(host.selected(), first);
    assert_eq!(fs::read_to_string(&mux).unwrap(), "operator changed it");
    fs::write(&mux, original).unwrap();
    ok(host.run(&["install", "recover"]));
    assert!(mux.is_symlink());
    host.expect_name("vega-mux", "second");
    assert_eq!(host.selected(), second);
}

#[test]
fn missing_pending_artifact_keeps_old_generation_and_journal_until_restored() {
    let host = Host::new();
    ok(host.install());
    let first = host.selected();
    host.build("second");
    ok(host.install());
    let second = host.selected();
    let receipt = host.receipt();
    let missing = PathBuf::from(receipt["entries"]["vega-mux"]["artifact"].as_str().unwrap());
    let bytes = fs::read(&missing).unwrap();
    fs::remove_file(&missing).unwrap();
    fs::remove_file(host.root().join("current")).unwrap();
    symlink(&first, host.root().join("current")).unwrap();
    fs::write(
        host.root().join("journal.json"),
        json!({"before": first, "after": second, "links": {}}).to_string(),
    )
    .unwrap();
    let out = host.run(&["install", "recover"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("broken generation"));
    assert_eq!(host.selected(), first);
    host.expect_name("vega-mux", "first");
    assert!(host.root().join("journal.json").is_file());
    fs::write(&missing, bytes).unwrap();
    fs::set_permissions(missing, fs::Permissions::from_mode(0o755)).unwrap();
    ok(host.run(&["install", "recover"]));
    host.expect_name("vega-mux", "second");
}

#[test]
fn retirement_requires_matching_ownership_and_failed_probes_leave_active_selection() {
    use sha2::{Digest, Sha256};
    let host = Host::new();
    ok(host.install());
    let owned = host.bin("vega-skill");
    let unrelated = host.bin("vega-board");
    let changed = host.bin("vega-open");
    fs::write(&owned, "owned legacy").unwrap();
    fs::write(&unrelated, "user command").unwrap();
    fs::write(&changed, "operator replacement").unwrap();
    fs::write(
        host.state.join("vega/install-receipt.json"),
        json!({"files": [
            {"path": owned, "sha256": format!("{:x}", Sha256::digest(b"owned legacy"))},
            {"path": changed, "sha256": format!("{:x}", Sha256::digest(b"previous legacy"))}
        ]})
        .to_string(),
    )
    .unwrap();
    host.build("second");
    ok(host.install());
    assert!(!owned.exists());
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "user command");
    assert_eq!(fs::read_to_string(changed).unwrap(), "operator replacement");
    let selected = host.selected();
    fs::write(host.artifacts.join("vega-mux"), "#!/bin/sh\nexit 9\n").unwrap();
    let out = host.install();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("staged probe failed"));
    assert_eq!(host.selected(), selected);
    host.expect_name("vega-mux", "second");
}

fn public_identity(path: &Path) -> Value {
    use sha2::{Digest, Sha256};
    if path.is_symlink() {
        json!({"target": fs::read_link(path).unwrap()})
    } else {
        json!({"sha256": format!("{:x}", Sha256::digest(fs::read(path).unwrap()))})
    }
}

#[test]
fn journal_finishes_post_replacement_after_current_switch_without_losing_public_file() {
    let host = Host::new();
    ok(host.install());
    let first = host.selected();
    let first_receipt = host.receipt();
    let old_post = PathBuf::from(
        first_receipt["entries"]["vega-post"]["artifact"]
            .as_str()
            .unwrap(),
    );
    host.build("second");
    ok(host.install());
    let second = host.selected();
    let receipt = host.receipt();
    // Crash window: current already switched, public vega-post is still the old inode.
    let public = host.bin("vega-post");
    fs::remove_file(&public).unwrap();
    fs::hard_link(&old_post, &public).unwrap();
    assert!(public.is_file());
    assert!(!public.is_symlink());
    host.expect_name("vega-post", "first");
    let links: serde_json::Map<String, Value> = receipt["entries"]
        .as_object()
        .unwrap()
        .keys()
        .map(|name| {
            let path = if name == "shims/git" {
                host.home.join(".local/share/vega/shims/bin/git")
            } else {
                host.bin(name)
            };
            (path.display().to_string(), public_identity(&path))
        })
        .collect();
    fs::write(
        host.root().join("journal.json"),
        json!({"before": first, "after": second, "links": links}).to_string(),
    )
    .unwrap();
    ok(host.run(&["install", "recover"]));
    assert!(public.is_file());
    assert!(!public.is_symlink());
    host.expect_name("vega-post", "second");
    assert!(!host.root().join("journal.json").exists());
}

#[test]
fn full_rollback_aborts_a_broken_pending_publication_before_or_after_switch() {
    for switched in [false, true] {
        let host = Host::new();
        ok(host.install());
        let first = host.selected();
        let original = host.receipt();
        host.build("second");
        ok(host.install());
        let second = host.selected();
        let receipt = host.receipt();
        fs::remove_file(receipt["entries"]["vega-mux"]["artifact"].as_str().unwrap()).unwrap();
        if !switched {
            fs::remove_file(host.root().join("current")).unwrap();
            symlink(&first, host.root().join("current")).unwrap();
        }
        let links: serde_json::Map<String, Value> = receipt["entries"]
            .as_object()
            .unwrap()
            .keys()
            .map(|name| {
                let path = if name == "shims/git" {
                    host.home.join(".local/share/vega/shims/bin/git")
                } else {
                    host.bin(name)
                };
                (path.display().to_string(), public_identity(&path))
            })
            .collect();
        fs::write(
            host.root().join("journal.json"),
            json!({"before": first, "after": second, "links": links}).to_string(),
        )
        .unwrap();
        ok(host.run(&["install", "rollback", "--all"]));
        assert_eq!(host.receipt()["entries"], original["entries"]);
        assert!(!host.root().join("journal.json").exists());
        host.expect_name("vega-mux", "first");
        host.expect_name("vega-post", "first");
        assert!(!host.bin("vega-post").is_symlink());
    }
}

#[test]
fn malformed_receipts_and_journals_cannot_modify_paths_outside_public_directories() {
    let host = Host::new();
    ok(host.install());
    let selected = host.selected();
    let receipt = host.receipt();
    let unrelated = host.home.join(".local/do-not-touch");
    fs::write(&unrelated, "operator file").unwrap();
    let mut invalid = receipt.clone();
    invalid["entries"]["../do-not-touch"] = receipt["entries"]["vega"].clone();
    fs::write(selected.join("receipt.json"), invalid.to_string()).unwrap();
    let out = host.run(&["install", "rollback", "--all"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("invalid managed name"));
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "operator file");
    fs::write(selected.join("receipt.json"), receipt.to_string()).unwrap();
    fs::write(host.root().join("journal.json"), json!({"before": selected, "after": selected, "links": {}, "retire": { unrelated.display().to_string(): public_identity(&unrelated) }}).to_string()).unwrap();
    let out = host.run(&["install", "recover"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("outside the installation"));
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "operator file");
    assert_eq!(host.selected(), selected);
}

#[test]
fn retry_after_legacy_snapshot_uses_its_receipt_to_prove_remaining_flat_paths() {
    let host = Host::new();
    ok(host.install());
    // The old snapshot exists, but public paths have not converted and no
    // external Python receipt or Cargo ownership record exists.
    let receipt = host.receipt();
    for (name, entry) in receipt["entries"].as_object().unwrap() {
        let public = if name == "shims/git" {
            host.home.join(".local/share/vega/shims/bin/git")
        } else {
            host.bin(name)
        };
        let pending = public.with_extension("flat");
        fs::copy(entry["artifact"].as_str().unwrap(), &pending).unwrap();
        fs::rename(pending, public).unwrap();
    }
    host.build("second");
    ok(host.install());
    host.expect_name("vega-mux", "second");
    ok(host.run(&["install", "rollback", "--all"]));
    host.expect_name("vega-mux", "first");
}

#[test]
fn stale_cargo_metadata_never_owns_a_human_public_symlink() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("vega-mux"), host.bin("vega-mux")).unwrap();
    fs::write(
        host.home.join(".local/.crates.toml"),
        "[v1]\n\"vega-mux 0.1.0 (path+file:///repo)\" = [\"vega-mux\"]\n",
    )
    .unwrap();
    fs::remove_file(host.bin("vega-mux")).unwrap();
    let personal = host.home.join("personal");
    // Even a target with matching artifact bytes is not an owned human link.
    fs::copy(host.artifacts.join("vega-mux"), &personal).unwrap();
    symlink(&personal, host.bin("vega-mux")).unwrap();
    let out = host.install();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("unowned or changed path"));
    assert_eq!(fs::read_link(host.bin("vega-mux")).unwrap(), personal);
    assert!(!host.root().join("current").exists());
    assert_eq!(
        fs::read_dir(host.root().join("generations"))
            .unwrap()
            .count(),
        0
    );
    assert!(!host.bin("vega").exists());
    // A symlink in an artifact list is not an exact regular-file byte match.
    fs::remove_file(host.artifacts.join("vega-mux")).unwrap();
    symlink(&personal, host.artifacts.join("vega-mux")).unwrap();
    let out = host.install();
    assert!(!out.status.success());
    assert_eq!(fs::read_link(host.bin("vega-mux")).unwrap(), personal);
    assert!(!host.root().join("current").exists());
}

#[test]
fn stale_cargo_metadata_preserves_personal_retired_file_and_link() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-board").parent().unwrap()).unwrap();
    fs::write(host.home.join(".local/.crates.toml"),
        "[v1]\n\"vega-board 0.1.0 (path+file:///repo)\" = [\"vega-board\"]\n\"vega-open 0.1.0 (path+file:///repo)\" = [\"vega-open\"]\n").unwrap();
    fs::write(host.bin("vega-board"), "#!/bin/sh\necho personal-command\n").unwrap();
    fs::set_permissions(host.bin("vega-board"), fs::Permissions::from_mode(0o755)).unwrap();
    let personal = host.home.join("personal");
    fs::write(&personal, "personal target").unwrap();
    symlink(&personal, host.bin("vega-open")).unwrap();
    let out = host.install();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let warnings = String::from_utf8_lossy(&out.stderr);
    for name in ["vega-board", "vega-open"] {
        assert!(warnings.contains(host.bin(name).to_str().unwrap()));
    }
    assert!(warnings.contains("no matching receipt"));
    assert!(fs::read_to_string(host.bin("vega-board"))
        .unwrap()
        .contains("personal-command"));
    assert_eq!(fs::read_link(host.bin("vega-open")).unwrap(), personal);
    assert_eq!(fs::read_to_string(&personal).unwrap(), "personal target");
}

#[test]
fn invalid_xdg_install_roots_fall_back_to_absolute_home() {
    let host = Host::new();
    for value in ["", "relative"] {
        let out = host
            .command(Path::new(env!("CARGO_BIN_EXE_vega")))
            .current_dir(host._temp.path())
            .env("XDG_DATA_HOME", value)
            .env("XDG_STATE_HOME", value)
            .args(["install", "recover"])
            .output()
            .unwrap();
        ok(out);
    }
    assert!(host
        .home
        .join(".local/share/vega/install/generations")
        .is_dir());
    assert!(host.home.join(".local/state/vega").is_dir());
    assert!(!host._temp.path().join("relative").exists());
}

fn tree_bytes(root: &Path) -> Vec<(PathBuf, String)> {
    use std::os::unix::fs::MetadataExt;
    fn walk(root: &Path, path: &Path, out: &mut Vec<(PathBuf, String)>) {
        let meta = fs::symlink_metadata(path).unwrap();
        let contents = if meta.is_symlink() {
            format!("link:{:?}", fs::read_link(path).unwrap())
        } else if meta.is_file() {
            use sha2::{Digest, Sha256};
            format!("file:{:x}", Sha256::digest(fs::read(path).unwrap()))
        } else {
            "directory".into()
        };
        out.push((
            path.strip_prefix(root).unwrap().to_owned(),
            format!(
                "{}:{}:{}:{contents}",
                meta.mode(),
                meta.mtime(),
                meta.mtime_nsec()
            ),
        ));
        if meta.is_dir() {
            let mut children: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            children.sort();
            for child in children {
                walk(root, &child, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

fn plan(host: &Host) -> Output {
    host.command(Path::new(env!("CARGO_BIN_EXE_vega")))
        .args(["install", "plan", "--artifacts"])
        .arg(host.artifacts.join("list"))
        .output()
        .unwrap()
}

#[test]
fn plan_is_byte_identical_runs_no_installed_program_and_never_takes_the_lock() {
    let host = Host::new();
    let before = tree_bytes(host._temp.path());
    let out = plan(&host);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("false,0,0,false"));
    assert_eq!(before, tree_bytes(host._temp.path()));
    assert!(!host.home.join(".local").exists());
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::write(
        host.bin("vega-mux"),
        format!(
            "#!/bin/sh\ntouch '{}'\necho 'vega-mux 0.1.0'\n",
            host.home.join("must-not-run").display()
        ),
    )
    .unwrap();
    fs::set_permissions(host.bin("vega-mux"), fs::Permissions::from_mode(0o755)).unwrap();
    let lock_path = host.home.join(".local/share/vega/install.lock");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let lock = fs::File::create(lock_path).unwrap();
    lock.lock().unwrap();
    let before = tree_bytes(host._temp.path());
    let mut child = host
        .command(Path::new(env!("CARGO_BIN_EXE_vega")))
        .args(["install", "plan", "--artifacts"])
        .arg(host.artifacts.join("list"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("read-only plan waited for the install lock");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("\"unowned\""));
    assert!(text.contains("true,1,0,false"));
    assert!(!host.home.join("must-not-run").exists());
    assert_eq!(before, tree_bytes(host._temp.path()));
}

#[test]
fn pre_receipt_forwarding_shims_and_capture_need_explicit_regular_file_attestation() {
    let host = Host::new();
    let names = [
        "shims/agent-browser",
        "shims/bd",
        "shims/gh",
        "shims/git",
        "shims/tea",
        "vega_uber_capture",
    ];
    let mut artifacts = fs::read_to_string(host.artifacts.join("list")).unwrap();
    for key in names {
        let name = key.strip_prefix("shims/").unwrap_or(key);
        let public = if key.starts_with("shims/") {
            host.home.join(".local/share/vega/shims/bin").join(name)
        } else {
            host.bin(name)
        };
        fs::create_dir_all(public.parent().unwrap()).unwrap();
        fs::write(&public, "#!/bin/sh\necho old hook or forwarding shim\n").unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
        if key.starts_with("shims/") && name != "git" {
            let source = host.artifacts.join(name);
            fs::write(&source, "#!/bin/sh\necho new forwarding shim\n").unwrap();
            fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
            artifacts.push_str(&format!(
                "path+file:///repo/shims/{name}#0.1.0 {}\n",
                source.display()
            ));
        }
    }
    fs::write(host.artifacts.join("list"), artifacts).unwrap();
    fs::create_dir_all(host.state.join("vega")).unwrap();
    fs::write(
        host.state.join("vega/install.json"),
        json!({"checkout": env!("CARGO_MANIFEST_DIR"), "commit": "previous-build"}).to_string(),
    )
    .unwrap();
    let before = tree_bytes(host._temp.path());
    let out = plan(&host);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(text.contains("true,6,0,false"));
    for key in names {
        assert!(text.contains(key));
    }
    assert!(text.contains("operator review required"));
    assert_eq!(before, tree_bytes(host._temp.path()));
    let out = host.install();
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let command = format!("vega install attest --reviewed {}", names.join(" "));
    assert!(text.contains(&command), "{text}");
    assert!(!host.root().join("current").exists());
    let bins = tree_bytes(&host.home.join(".local/bin"));
    let shims = tree_bytes(&host.home.join(".local/share/vega/shims/bin"));
    let mut args = vec!["install", "attest", "--reviewed"];
    args.extend(names);
    ok(host.run(&args));
    assert_eq!(bins, tree_bytes(&host.home.join(".local/bin")));
    assert_eq!(
        shims,
        tree_bytes(&host.home.join(".local/share/vega/shims/bin"))
    );
    let out = plan(&host);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("false,0,0,false"));
    assert_eq!(text.matches("\"receipt-hash\"").count(), 6);
    ok(host.install());
}

#[test]
fn attestation_refuses_symlinks_nonexecutables_and_partial_updates() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("vega-mux"), host.bin("vega-mux")).unwrap();
    symlink(host.artifacts.join("vega-post"), host.bin("vega-post")).unwrap();
    let out = host.run(&["install", "attest", "--reviewed", "vega-mux", "vega-post"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("never symlinks"));
    assert!(!host.state.join("vega/install-receipt.json").exists());
    fs::remove_file(host.bin("vega-post")).unwrap();
    fs::write(host.bin("vega-post"), "not executable").unwrap();
    assert!(!host
        .run(&["install", "attest", "--reviewed", "vega-post"])
        .status
        .success());
    assert!(!host.state.join("vega/install-receipt.json").exists());
    assert_eq!(
        host.run(&["install", "attest", "--reviewed", "../personal"])
            .status
            .code(),
        Some(2)
    );
    // An install-looking human symlink without any selection receipt is unowned too.
    fs::remove_file(host.bin("vega-post")).unwrap();
    symlink(host.root().join("current/vega-post"), host.bin("vega-post")).unwrap();
    assert!(!host.install().status.success());
    assert!(host.bin("vega-post").is_symlink());
}

#[test]
fn plan_explains_exact_bytes_receipt_links_and_pending_journal_without_replaying() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("vega-mux"), host.bin("vega-mux")).unwrap();
    let before = tree_bytes(host._temp.path());
    let out = plan(&host);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"exact-bytes\""));
    assert_eq!(before, tree_bytes(host._temp.path()));
    ok(host.install());
    // Deliberately unreadable as a journal: plan must not attempt recovery.
    fs::write(host.root().join("journal.json"), "not a recovery journal").unwrap();
    let before = tree_bytes(host._temp.path());
    let out = plan(&host);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("\"receipt-target\""));
    assert!(text.contains("\"receipt-hash\""));
    assert!(text.contains("undetermined,0,0,true"));
    assert_eq!(before, tree_bytes(host._temp.path()));
}

#[test]
fn attestation_preserves_unrelated_receipt_entries_and_existing_executable_bytes() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("vega-mux"), host.bin("vega-mux")).unwrap();
    fs::create_dir_all(host.state.join("vega")).unwrap();
    let retained = json!({"path": host.home.join("unrelated-evidence"), "kind": "shared-config", "sha256": "previous"});
    fs::write(
        host.state.join("vega/install-receipt.json"),
        json!({"schema":1, "prefix":host.home.join(".local"), "files":[retained]}).to_string(),
    )
    .unwrap();
    let before = tree_bytes(&host.home.join(".local/bin"));
    ok(host.run(&["install", "attest", "--reviewed", "vega-mux"]));
    assert_eq!(before, tree_bytes(&host.home.join(".local/bin")));
    let receipt: Value =
        serde_json::from_slice(&fs::read(host.state.join("vega/install-receipt.json")).unwrap())
            .unwrap();
    assert_eq!(receipt["files"].as_array().unwrap().len(), 2);
    assert!(receipt["files"].as_array().unwrap().contains(&retained));
    assert!(receipt["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["path"] == json!(host.bin("vega-mux")) && r["attested_by"] == "operator"));
}

#[test]
fn printable_vega_identity_never_executes_adopts_or_deletes_foreign_files() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    let marker = host.home.join("foreign-was-run");
    for name in ["vega-mux", "vega-board"] {
        fs::write(
            host.bin(name),
            format!(
                "#!/bin/sh\ntouch '{}'\necho '{name} 0.1.0'\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(host.bin(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let before = tree_bytes(&host.home.join(".local/bin"));
    let preview = plan(&host);
    assert!(preview.status.success());
    assert!(String::from_utf8_lossy(&preview.stdout).contains("true,1,0,false"));
    let out = host.install();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("install attest --reviewed vega-mux"));
    assert_eq!(before, tree_bytes(&host.home.join(".local/bin")));
    assert!(!marker.exists());
    assert!(!host.root().join("current").exists());
    // Remove the required collision; the spoofed retired command still stays.
    fs::remove_file(host.bin("vega-mux")).unwrap();
    let retired = fs::read(host.bin("vega-board")).unwrap();
    let out = host.install();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("leaving retired path"));
    assert_eq!(fs::read(host.bin("vega-board")).unwrap(), retired);
    assert!(!marker.exists());
}

#[test]
fn reviewed_all_lists_and_records_artifact_names_only_and_never_symlinks() {
    let host = Host::new();
    fs::create_dir_all(host.bin("vega").parent().unwrap()).unwrap();
    for name in [
        "vega",
        "vega-mux",
        "vega-config",
        "vega-lanista",
        "vega_uber_capture",
    ] {
        fs::copy(host.artifacts.join(name), host.bin(name)).unwrap();
    }
    // Exercise all 33 artifact names without passing a long reviewed-name list.
    let mut artifacts = fs::read_to_string(host.artifacts.join("list")).unwrap();
    for i in 0..26 {
        let name = format!("vega-reviewed-{i}");
        let source = host.artifacts.join(&name);
        fs::copy(host.artifacts.join("vega-mux"), &source).unwrap();
        fs::copy(&source, host.bin(&name)).unwrap();
        artifacts.push_str(&format!(
            "path+file:///repo/plugins/fake#0.1.0 {}\n",
            source.display()
        ));
    }
    fs::write(host.artifacts.join("list"), artifacts).unwrap();
    symlink(host.artifacts.join("vega-post"), host.bin("vega-post")).unwrap();
    fs::write(host.bin("vega-board"), "not in artifact set").unwrap();
    let list = host.artifacts.join("list");
    let args = [
        "install",
        "attest",
        "--reviewed-all",
        "--artifacts",
        list.to_str().unwrap(),
    ];
    let before = tree_bytes(host._temp.path());
    let out = host.run(&args);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("reviewed[31]"), "{text}");
    assert!(text.contains("repeat with --yes"));
    assert_eq!(before, tree_bytes(host._temp.path()));
    let mut yes = args.to_vec();
    yes.push("--yes");
    ok(host.run(&yes));
    let receipt: Value =
        serde_json::from_slice(&fs::read(host.state.join("vega/install-receipt.json")).unwrap())
            .unwrap();
    assert_eq!(receipt["files"].as_array().unwrap().len(), 31);
    assert!(!receipt["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["path"] == json!(host.bin("vega-post"))
            || r["path"] == json!(host.bin("vega-board"))));
    assert!(host.bin("vega-post").is_symlink());
    // One reviewed command can cover a whole flat artifact set, including shims.
    fs::remove_file(host.bin("vega-post")).unwrap();
    fs::copy(host.artifacts.join("vega-post"), host.bin("vega-post")).unwrap();
    let shim = host.home.join(".local/share/vega/shims/bin/git");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("git"), shim).unwrap();
    ok(host.run(&yes));
    host.build("new");
    ok(host.install());
    ok(host.run(&["install", "rollback", "--all"]));
    host.expect_name("vega-mux", "first");
}

#[test]
fn ancestor_links_require_the_exact_physical_destination_for_attest_and_publish() {
    for relative in [".local/bin", ".local/share/vega/shims/bin", ".local"] {
        let host = Host::new();
        let outside = host.home.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        let logical = host.home.join(relative);
        fs::create_dir_all(logical.parent().unwrap()).unwrap();
        symlink(&outside, &logical).unwrap();
        let public = host.bin("vega-mux");
        fs::create_dir_all(public.parent().unwrap()).unwrap();
        fs::write(&public, "#!/bin/sh\necho personal\n").unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
        let physical_bin = host.home.join(".local/bin").canonicalize().unwrap();
        let physical_shims = if relative == ".local" {
            outside.join("share/vega/shims/bin")
        } else if relative.contains("shims") {
            outside.clone()
        } else {
            host.home.join(".local/share/vega/shims/bin")
        };
        let before = tree_bytes(host._temp.path());
        let out = host.run(&["install", "attest", "--reviewed", "vega-mux"]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("--allow-physical"));
        assert!(!host.install().status.success());
        assert_eq!(before, tree_bytes(host._temp.path()));
        let wrong = host.run(&[
            "install",
            "attest",
            "--reviewed",
            "vega-mux",
            "--allow-physical",
            host.home.to_str().unwrap(),
        ]);
        assert!(!wrong.status.success());
        let mut flags = Vec::new();
        if relative == ".local/bin" || relative == ".local" {
            flags.extend(["--allow-physical", physical_bin.to_str().unwrap()]);
        }
        if relative.contains("shims") || relative == ".local" {
            flags.extend(["--allow-physical", physical_shims.to_str().unwrap()]);
        }
        let mut attest = vec!["install", "attest", "--reviewed", "vega-mux"];
        attest.extend(&flags);
        ok(host.run(&attest));
        let receipt: Value = serde_json::from_slice(
            &fs::read(host.state.join("vega/install-receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            receipt["files"][0]["path"],
            json!(physical_bin.join("vega-mux"))
        );
        // Attestation does not permanently waive physical-path consent.
        assert!(!host.install().status.success());
        let list = host.artifacts.join("list");
        let mut publish = vec![
            "install",
            "publish",
            "--artifacts",
            list.to_str().unwrap(),
            "--checkout",
            env!("CARGO_MANIFEST_DIR"),
        ];
        publish.extend(&flags);
        ok(host.run(&publish));
        assert!(logical.is_symlink());
        assert!(public.is_symlink());
        assert!(fs::read_link(public).unwrap().ends_with("current/vega-mux"));
    }
}

#[test]
fn logical_home_receipts_remain_evidence_after_physical_directory_validation() {
    use sha2::{Digest, Sha256};
    let mut host = Host::new();
    let alias = host.home.parent().unwrap().join("home-alias");
    symlink(&host.home, &alias).unwrap();
    host.home = alias;
    fs::create_dir_all(host.bin("vega-mux").parent().unwrap()).unwrap();
    fs::copy(host.artifacts.join("vega-mux"), host.bin("vega-mux")).unwrap();
    let hash = format!(
        "{:x}",
        Sha256::digest(fs::read(host.bin("vega-mux")).unwrap())
    );
    fs::create_dir_all(host.state.join("vega")).unwrap();
    fs::write(host.state.join("vega/install-receipt.json"), json!({"prefix":host.home.join(".local"),"files":[{"path":host.bin("vega-mux"), "sha256":hash}]}).to_string()).unwrap();
    host.build("new");
    let out = plan(&host);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"receipt-hash\""));
    ok(host.run(&["install", "attest", "--reviewed", "vega-mux"]));
    let receipt: Value =
        serde_json::from_slice(&fs::read(host.state.join("vega/install-receipt.json")).unwrap())
            .unwrap();
    assert!(receipt["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(
            |r| r["path"] == json!(host.bin("vega-mux").canonicalize().unwrap())
                && r["attested_by"] == "operator"
        ));
    ok(host.install());
}

#[test]
fn skills_compatibility_override_and_rollback_keep_the_legacy_executable() {
    let host = Host::new();
    let core = host.bin("vega");
    let alias = host.bin("vega-skills");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    let legacy = "#!/bin/sh\necho \"legacy $*\"\n";
    fs::write(&alias, legacy).unwrap();
    fs::set_permissions(&alias, fs::Permissions::from_mode(0o755)).unwrap();
    ok(host.run(&["install", "attest", "--reviewed", "vega-skills"]));
    ok(host.install());

    let receipt = host.receipt();
    let previous = Path::new(
        receipt["previous"]["vega-skills"]["artifact"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(fs::read_to_string(previous).unwrap(), legacy);
    assert_eq!(
        receipt["entries"]["vega-skills"],
        receipt["entries"]["vega"]
    );
    assert_eq!(
        fs::read_link(&alias).unwrap(),
        host.root().join("current/vega-skills")
    );
    assert_eq!(alias.canonicalize().unwrap(), core.canonicalize().unwrap());

    // No PATH dependency, even for the rollback. Exercise the installed dispatcher.
    let command = |exe: &Path| {
        let mut command = host.command(exe);
        command.env("PATH", &host.home);
        command
    };
    let run = |args: &[&str]| command(&core).args(args).output().unwrap();
    let direct = |args: &[&str]| command(&alias).args(args).output().unwrap();
    let version = run(&["skills", "--version"]);
    assert!(version.stdout.starts_with(b"vega-skills "));
    assert_eq!(version, direct(&["--version"]));
    assert_eq!(
        run(&["skills", "lib", "list", "--help"]),
        direct(&["lib", "list", "--help"])
    );
    assert_eq!(
        run(&["skills", "vega-skills"]).stdout,
        vega_skills::guide().as_bytes()
    );

    let config = host.home.join("config/vega/plugins.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        format!("[plugins.overrides]\nskills = {previous:?}\n"),
    )
    .unwrap();
    let configured = direct(&["--skill"]);
    assert_eq!(configured.stdout, b"legacy --skill\n");
    assert_eq!(
        String::from_utf8(configured.stderr).unwrap(),
        format!("vega: override skills: {}\n", previous.display())
    );
    let development = host.home.join("development");
    fs::write(&development, "#!/bin/sh\necho \"dev $*\"; exit 17\n").unwrap();
    fs::set_permissions(&development, fs::Permissions::from_mode(0o755)).unwrap();
    let override_skills = |path: &Path| {
        command(&core)
            .env("VEGA_PLUGIN_SKILLS", path)
            .args(["skills", "lib", "list", "-g"])
            .output()
            .unwrap()
    };
    let out = override_skills(&development);
    assert_eq!(out.status.code(), Some(17));
    assert_eq!(out.stdout, b"dev lib list -g\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("vega: override skills: {}\n", development.display())
    );
    for invalid in [&core, &alias, &host.home.join("missing")] {
        let out = override_skills(invalid);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains("invalid override for skills"));
    }
    fs::remove_file(config).unwrap();

    ok(run(&["install", "rollback", "skills"]));
    assert_eq!(alias.canonicalize().unwrap(), previous);
    assert_eq!(
        host.receipt()["entries"]["vega"],
        receipt["entries"]["vega"]
    );
    let rolled = run(&["skills", "--version"]);
    assert_eq!(rolled.stdout, b"legacy --version\n");
    assert!(rolled.stderr.is_empty());
    assert_eq!(rolled, direct(&["--version"]));
    ok(run(&["install", "rollback", "skills"]));
    assert_eq!(version, direct(&["--version"]));

    // On the next release a predecessor is itself a core image. Both guide
    // probes and normal dispatch must give it the selected program's argv[0].
    ok(host.install());
    ok(run(&["install", "rollback", "statusline"]));
    assert_eq!(
        run(&["skills", "statusline"]).stdout,
        include_bytes!("../../plugins/statusline/SKILL.md")
    );
    ok(run(&["install", "rollback", "skills"]));
    assert_ne!(core.canonicalize().unwrap(), alias.canonicalize().unwrap());
    assert_eq!(version, run(&["skills", "--version"]));
    assert_eq!(version, direct(&["--version"]));
}

#[test]
fn history_compatibility_override_and_rollback_keep_the_legacy_executable() {
    let host = Host::new();
    let core = host.bin("vega");
    let alias = host.bin("vega-history");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    let legacy = "#!/bin/sh\necho \"legacy $*\"\n";
    fs::write(&alias, legacy).unwrap();
    fs::set_permissions(&alias, fs::Permissions::from_mode(0o755)).unwrap();
    ok(host.run(&["install", "attest", "--reviewed", "vega-history"]));
    ok(host.install());

    let receipt = host.receipt();
    let previous = Path::new(
        receipt["previous"]["vega-history"]["artifact"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(fs::read_to_string(previous).unwrap(), legacy);
    assert_eq!(
        receipt["entries"]["vega-history"],
        receipt["entries"]["vega"]
    );
    assert_eq!(
        fs::read_link(&alias).unwrap(),
        host.root().join("current/vega-history")
    );
    assert_eq!(alias.canonicalize().unwrap(), core.canonicalize().unwrap());

    // No PATH dependency, even for the rollback. Exercise the installed dispatcher.
    let command = |exe: &Path| {
        let mut command = host.command(exe);
        command.env("PATH", &host.home);
        command
    };
    let run = |args: &[&str]| command(&core).args(args).output().unwrap();
    let direct = |args: &[&str]| command(&alias).args(args).output().unwrap();
    let version = run(&["history", "--version"]);
    assert!(version.stdout.starts_with(b"vega-history "));
    assert_eq!(version, direct(&["--version"]));
    for args in [
        vec![],
        vec!["-v"],
        vec!["-V"],
        vec!["--help"],
        vec!["read", "--help"],
        vec!["export", "--help"],
        vec!["--skill"],
        vec!["status"],
        vec!["read"],
        vec!["export"],
        vec!["status", "--host", "other"],
        vec!["export", "--unknown"],
        vec!["read", "--after", "18446744073709551616"],
        vec!["read", "--", "--viewer-key"],
    ] {
        let flags: Vec<_> = std::iter::once("history")
            .chain(args.iter().copied())
            .collect();
        let umbrella = run(&flags);
        let mut basename = direct(&args);
        if args.is_empty() {
            // current_exe may retain the invoked compatibility path on macOS.
            basename.stdout = String::from_utf8(basename.stdout)
                .unwrap()
                .replacen(
                    "bin: ~/.local/bin/vega-history\n",
                    "bin: ~/.local/bin/vega\n",
                    1,
                )
                .into_bytes();
        }
        assert_eq!(umbrella, basename, "{args:?}");
    }
    let status = run(&["history", "status"]);
    assert!(status.status.success());
    assert!(String::from_utf8_lossy(&status.stdout).contains(",null,null,0,null"));
    assert_eq!(run(&["history", "read"]).status.code(), Some(1));
    assert_eq!(
        run(&["history", "export", "--unknown"]).status.code(),
        Some(2)
    );
    assert_eq!(
        run(&["skills", "vega-history"]).stdout,
        vega_history::guide().as_bytes()
    );

    let config = host.home.join("config/vega/plugins.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        format!("[plugins.overrides]\nhistory = {previous:?}\n"),
    )
    .unwrap();
    let configured = direct(&["--skill"]);
    assert_eq!(configured.stdout, b"legacy --skill\n");
    assert_eq!(
        String::from_utf8(configured.stderr).unwrap(),
        format!("vega: override history: {}\n", previous.display())
    );
    let development = host.home.join("development");
    fs::write(&development, "#!/bin/sh\necho \"dev $*\"; exit 17\n").unwrap();
    fs::set_permissions(&development, fs::Permissions::from_mode(0o755)).unwrap();
    let override_history = |path: &Path| {
        command(&core)
            .env("VEGA_PLUGIN_HISTORY", path)
            .args(["history", "export", "--bead", "fixture"])
            .output()
            .unwrap()
    };
    let out = override_history(&development);
    assert_eq!(out.status.code(), Some(17));
    assert_eq!(out.stdout, b"dev export --bead fixture\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("vega: override history: {}\n", development.display())
    );
    for invalid in [&core, &alias, &host.home.join("missing")] {
        let out = override_history(invalid);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains("invalid override for history"));
    }
    fs::remove_file(config).unwrap();

    ok(run(&["install", "rollback", "history"]));
    assert_eq!(alias.canonicalize().unwrap(), previous);
    assert_eq!(
        host.receipt()["entries"]["vega"],
        receipt["entries"]["vega"]
    );
    let rolled = run(&["history", "--version"]);
    assert_eq!(rolled.stdout, b"legacy --version\n");
    assert!(rolled.stderr.is_empty());
    assert_eq!(rolled, direct(&["--version"]));
    ok(run(&["install", "rollback", "history"]));
    assert_eq!(version, direct(&["--version"]));

    // On the next release a predecessor is itself a core image. Both guide
    // probes and normal dispatch must give it the selected program's argv[0].
    ok(host.install());
    ok(run(&["install", "rollback", "history"]));
    assert_ne!(core.canonicalize().unwrap(), alias.canonicalize().unwrap());
    assert_eq!(
        run(&["skills", "history"]).stdout,
        vega_history::guide().as_bytes()
    );
    assert_eq!(version, run(&["history", "--version"]));
    assert_eq!(version, direct(&["--version"]));
}

#[test]
fn ci_compatibility_override_and_rollback_preserve_watch_records() {
    let host = Host::new();
    let core = host.bin("vega");
    let alias = host.bin("vega-ci");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    let legacy = "#!/bin/sh\necho \"legacy-ci $*\"\n";
    fs::write(&alias, legacy).unwrap();
    fs::set_permissions(&alias, fs::Permissions::from_mode(0o755)).unwrap();
    ok(host.run(&["install", "attest", "--reviewed", "vega-ci"]));
    ok(host.install());
    let receipt = host.receipt();
    let previous = Path::new(receipt["previous"]["vega-ci"]["artifact"].as_str().unwrap());
    assert_eq!(fs::read_to_string(previous).unwrap(), legacy);
    assert_eq!(receipt["entries"]["vega-ci"], receipt["entries"]["vega"]);
    assert_eq!(
        fs::read_link(&alias).unwrap(),
        host.root().join("current/vega-ci")
    );
    assert_eq!(alias.canonicalize().unwrap(), core.canonicalize().unwrap());

    let offline = host.home.join("offline-gh");
    fs::write(
        &offline,
        "#!/bin/sh\nprintf 'HTTP/2 200 OK\\n\\n{\"title\":\"Fixture PR\",\"state\":\"open\"}'\n",
    )
    .unwrap();
    fs::set_permissions(&offline, fs::Permissions::from_mode(0o755)).unwrap();
    let command = |exe: &Path| {
        let mut command = host.command(exe);
        command
            .env("PATH", &host.home)
            .env("VEGA_CI_GH", &offline)
            .current_dir(&host.home);
        command
    };
    let run = |args: &[&str]| command(&core).arg("ci").args(args).output().unwrap();
    let direct = |args: &[&str]| command(&alias).args(args).output().unwrap();
    for args in [
        &[][..],
        &["--help"],
        &["watch", "--help"],
        &["show", "--help"],
        &["unwatch", "--help"],
        &["--skill"],
        &["--version"],
        &["-v"],
        &["-V"],
        &["--bad"],
        &["--json", "--bad"],
        &["unknown"],
        &["watch", "--", "--bad"],
        &["--json", "show", "acme/repo#42"],
    ] {
        let mut umbrella = run(args);
        let mut basename = direct(args);
        if args.is_empty() {
            // macOS current_exe retains the invoked compatibility path.
            // Normalize only the bin field; both paths select the same image.
            for out in [&mut umbrella, &mut basename] {
                assert!(out.stdout.starts_with(b"bin: "));
                let newline = out.stdout.iter().position(|b| *b == b'\n').unwrap();
                out.stdout.drain(..=newline);
            }
        }
        assert_eq!(umbrella, basename, "{args:?}");
    }
    let version = run(&["--version"]);
    assert!(version.stdout.starts_with(b"vega-ci "));
    assert_eq!(direct(&["--skill"]).stdout, vega_ci::guide().as_bytes());
    let malformed = run(&["--json", "--bad"]);
    assert_eq!(malformed.status.code(), Some(2));
    let failure: Value = serde_json::from_slice(&malformed.stdout).unwrap();
    assert_eq!(failure["error"]["code"], "usage");

    let watched = run(&["watch", "acme/repo#42", "--for", "t7"]);
    assert!(watched.status.success(), "{watched:?}");
    assert!(String::from_utf8_lossy(&watched.stdout).contains("pr: Fixture PR (open)"));
    let watch_dir = host.state.join("vega/ci/watch");
    let record = fs::read_dir(&watch_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = fs::read(&record).unwrap();
    let watch: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(watch["pane"], "t7");
    let cached = run(&["--json", "--project", "github.com/acme/repo"]);
    assert!(cached.status.success());
    let cached: Value = serde_json::from_slice(&cached.stdout).unwrap();
    assert_eq!(cached["watches"][0]["watchers"], json!(["t7"]));
    assert_eq!(cached["watches"][0]["verdict"], "unpolled");

    let development = host.home.join("development-ci");
    fs::write(&development, "#!/bin/sh\necho \"dev-ci $*\"; exit 17\n").unwrap();
    fs::set_permissions(&development, fs::Permissions::from_mode(0o755)).unwrap();
    for exe in [&core, &alias] {
        let mut cmd = command(exe);
        if exe == &core {
            cmd.arg("ci");
        }
        let out = cmd
            .env("VEGA_PLUGIN_CI", &development)
            .args(["watch", "--", "target"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(17));
        assert_eq!(out.stdout, b"dev-ci watch -- target\n");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("vega: override ci: {}\n", development.display())
        );
    }
    for invalid in [&core, &alias, &host.home.join("missing")] {
        let out = command(&core)
            .env("VEGA_PLUGIN_CI", invalid)
            .args(["ci", "--version"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains("invalid override for ci"));
    }

    ok(command(&core)
        .args(["install", "rollback", "ci"])
        .output()
        .unwrap());
    assert_eq!(alias.canonicalize().unwrap(), previous);
    assert_eq!(
        host.receipt()["entries"]["vega"],
        receipt["entries"]["vega"]
    );
    let rolled = run(&["--version"]);
    assert_eq!(rolled.stdout, b"legacy-ci --version\n");
    assert!(rolled.stderr.is_empty());
    assert_eq!(rolled, direct(&["--version"]));
    assert_eq!(fs::read(&record).unwrap(), bytes);
    ok(command(&core)
        .args(["install", "rollback", "ci"])
        .output()
        .unwrap());
    assert_eq!(version, direct(&["--version"]));
    assert_eq!(fs::read(&record).unwrap(), bytes);
    let unwatched = direct(&["unwatch", "acme/repo#42", "--for", "t7"]);
    assert!(unwatched.status.success(), "{unwatched:?}");
    assert!(!record.exists());
}
