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
        let home = temp.path().join("home");
        let data = temp.path().join("data");
        let state = temp.path().join("state");
        let artifacts = temp.path().join("artifacts");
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
    // Forwarding shims cannot self-identify; stale Cargo names are insufficient.
    let out = host.install();
    assert!(!out.status.success());
    assert!(!host.root().join("current").exists());
    // An exact new-artifact match is sufficient even without a receipt.
    fs::copy(host.artifacts.join("git"), shim_root.join("bin/git")).unwrap();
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
