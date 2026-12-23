// Migrated from Wave 1 subprocess JSON listing (`brew::inventory`, `node::npm_records`,
// `node::pnpm_records`, `execution::digest`, `Stamp`, `query_output`):
// Wave 2–3B replaced subprocess JSON scraping and openssl hashing with direct-FS metadata
// scanning (`brew::inspect`, `node::npm`, `node::pnpm`, `observe_plan`).
// Protected behavior: every historical native_app invariant plus CE-E1..CE-E10 regressions.
use super::*;
use std::{io, os::unix::fs::symlink};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

struct Fixture(Workspace);

impl Fixture {
    fn new() -> Result<Self> {
        Workspace::open().map(Self)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.cwd.join(name)
    }

    fn write(&self, name: &str, text: &str) -> io::Result<PathBuf> {
        let path = self.path(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, text)?;
        Ok(path)
    }

    fn exec(&self, name: &str, body: &str) -> io::Result<PathBuf> {
        let path = self.write(name, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(path)
    }

    fn formula(&self, name: &str, version: &str, tap: &str) -> io::Result<PathBuf> {
        self.write(
            &format!("Cellar/{name}/{version}/INSTALL_RECEIPT.json"),
            &format!(r#"{{"source":{{"tap":"{tap}"}}}}"#),
        )
    }

    fn snapshot(&self, kind: Kind, scope: PathBuf, records: Vec<Record>) -> Arc<Snapshot> {
        let manager = match kind {
            Kind::Formula | Kind::Cask => Manager::Brew,
            Kind::Npm => Manager::Npm,
            Kind::Pnpm => Manager::Pnpm,
        };
        let entry = self.path(manager.bin());
        let launch = Launch::direct(entry.clone());
        Arc::new(Snapshot::new(
            (manager, entry, launch),
            (vec![Scope(scope, kind)], records, vec![]),
            None,
        ))
    }
}

fn run_clean_env_child(test_name: &str, child_flag: &str, extra: &[(&str, &str)]) -> TestResult {
    let home_ws = Workspace::open()?;
    let default_home = path_text(&home_ws.cwd)?.to_owned();
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args(["--exact", test_name, "--nocapture"])
        .env(child_flag, "1")
        .env("HOME", &default_home);
    for (k, _) in env::vars_os() {
        let Some(name) = k.to_str() else { continue };
        let low = name.to_ascii_lowercase();
        if name.starts_with("HOMEBREW_")
            || low.starts_with("npm_config_")
            || low.starts_with("pnpm_")
            || low.starts_with("dyld_")
            || low.starts_with("ld_")
            || matches!(
                low.as_str(),
                "node_options" | "node_path" | "node_compile_cache" | "bash_env" | "env"
            )
        {
            cmd.env_remove(&k);
        }
    }
    for &(k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    assert!(
        out.status.success(),
        "{test_name} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

#[test]
fn formula_receipts_distinguish_kegs_and_taps_and_refuse_multi_keg_commands() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_FORMULA_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::formula_receipts_distinguish_kegs_and_taps_and_refuse_multi_keg_commands",
            CHILD,
            &[],
        );
    }

    let fixture = Fixture::new()?;
    let brew_bin = fixture.exec("bin/brew", "#!/bin/sh\n")?;
    let cellar = fixture.path("Cellar");
    fs::create_dir_all(cellar.join("node/21.0.0"))?;

    // Missing receipt produces a target issue, not a valid record.
    let missing = brew::inspect(&brew_bin, &fixture.0)?;
    assert_eq!(missing.records.len(), 0);
    assert_ne!(missing.issues.len(), 0);

    let receipt = fixture.formula("node", "21.0.0", "homebrew/core")?;
    let snap = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    assert_eq!(snap.records.len(), 1);
    assert_eq!(snap.records[0].key.id, "homebrew/core/node");
    assert_eq!(snap.records[0].version, "21.0.0");

    let plan = Plan::for_record(&snap, 0, Action::Uninstall)?;
    assert_eq!(plan.args, ["uninstall", "--formula", "homebrew/core/node"]);
    assert!(plan.warning.is_none());
    assert!(snap.records[0].details().contains("21.0.0"));

    let upgrade = Plan::for_record(&snap, 0, Action::Upgrade { latest: false })?;
    assert!(
        upgrade
            .command_line()
            .contains("upgrade --formula homebrew/core/node")
    );
    assert!(upgrade.effects().contains("Homebrew"));
    assert!(Plan::for_record(&snap, 0, Action::Upgrade { latest: true }).is_err());

    // Multi-keg formula: listing_limit flags multi-install (CE-E7) and Plan refuses uninstall.
    fixture.formula("node", "22.0.0", "owner/tap")?;
    let multi = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    assert_eq!(multi.records.len(), 2);
    assert!(
        multi.listing_limit(0).is_some(),
        "CE-E7: multi-keg must be flagged"
    );
    assert!(Plan::for_record(&multi, 0, Action::Uninstall).is_err());

    // Bad tap traversal in receipt fails the formula scan.
    let bad = fixture.formula("node", "22.0.0", "../tap")?;
    let broken = brew::inspect(&brew_bin, &fixture.0)?;
    assert!(broken.records.is_empty() && !broken.issues.is_empty());
    fs::remove_file(bad)?;
    fs::remove_file(receipt)?;

    // CE-E3: Inventory::rows matches versioned formula short name `python@3.13`.
    fixture.formula("python@3.13", "3.13.2", "homebrew/core")?;
    let ver_snap = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    let inv = Inventory {
        workspaces: BTreeMap::new(),
        entries: vec![ver_snap],
        notices: Vec::new(),
    };
    assert_eq!(inv.rows(Some("python@3.13"), None).len(), 1);
    assert_eq!(inv.rows(Some("homebrew/core/python@3.13"), None).len(), 1);

    assert!(brew::qualified_name("homebrew/core/node@22").is_ok());
    for name in [
        "node",
        "homebrew/core/--force",
        "a/b/.",
        "file:///tmp/node",
        "a/b/node/c",
    ] {
        assert!(brew::qualified_name(name).is_err(), "{name}");
    }
    Ok(())
}

#[test]
fn cask_selection_uses_the_receipt_and_rejects_multiple_installations() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_CASK_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::cask_selection_uses_the_receipt_and_rejects_multiple_installations",
            CHILD,
            &[],
        );
    }

    let fixture = Fixture::new()?;
    let brew_bin = fixture.exec("bin/brew", "#!/bin/sh\n")?;
    fixture.write(
        "Caskroom/node/.metadata/INSTALL_RECEIPT.json",
        r#"{"source":{"tap":"homebrew/cask","version":"latest"}}"#,
    )?;
    fixture.write(
        "Caskroom/node/.metadata/latest/123/Casks/node.json",
        r#"{"token":"node"}"#,
    )?;

    let before = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    assert_eq!(before.records.len(), 1);
    assert_eq!(before.records[0].key.id, "homebrew/cask/node");
    assert!(before.records[0].path.ends_with(".metadata/latest/123"));
    let uninstall = Plan::for_record(&before, 0, Action::Uninstall)?;
    assert_eq!(
        uninstall.args,
        ["uninstall", "--cask", "homebrew/cask/node"]
    );
    assert!(uninstall.warning.is_none());

    // Second timestamp installation makes it multi-install -> flagged by listing_limit & refused.
    fixture.write(
        "Caskroom/node/.metadata/latest/124/Casks/node.json",
        r#"{"token":"node"}"#,
    )?;
    let multiple = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    assert_eq!(multiple.records.len(), 2);
    assert!(multiple.listing_limit(1).is_some());
    assert!(Plan::for_record(&multiple, 1, Action::Uninstall).is_err());

    // Receipt version mismatch fails cask scan.
    fixture.write(
        "Caskroom/node/.metadata/INSTALL_RECEIPT.json",
        r#"{"source":{"tap":"homebrew/cask","version":"9.9.9"}}"#,
    )?;
    let mismatched = brew::inspect(&brew_bin, &fixture.0)?;
    assert!(mismatched.records.is_empty() && !mismatched.issues.is_empty());
    Ok(())
}

#[test]
fn npm_global_lifecycle_preserves_scoped_identity_and_ignores_scoped_regular_files() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_NPM_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::npm_global_lifecycle_preserves_scoped_identity_and_ignores_scoped_regular_files",
            CHILD,
            &[],
        );
    }

    let fixture = Fixture::new()?;
    let prefix = fixture.path("npm");
    let root = prefix.join("lib/node_modules");
    let bin = prefix.join("bin");
    fs::create_dir_all(&root)?;
    fs::create_dir_all(&bin)?;
    let node_bin = fixture.exec("npm/bin/node", "#!/bin/sh\n")?;
    let npm_cli = fixture.exec("vendor/npm/bin/npm-cli.js", "#!/bin/sh\n")?;
    let npm_entry = bin.join("npm");
    symlink(&npm_cli, &npm_entry)?;
    assert!(node_bin.is_file());

    let empty = Arc::new(node::npm(&npm_entry, &fixture.0)?);
    let mut inventory = Inventory {
        workspaces: BTreeMap::new(),
        entries: vec![Arc::clone(&empty)],
        notices: Vec::new(),
    };
    let plan = inventory.install_plan("npm", "@scope/tool@1.0.0", "global")?;
    assert_eq!(plan.args[0..3], ["install", "-g", "--prefix"]);
    assert_eq!(plan.args[3], path_text(&prefix)?);
    assert_eq!(plan.args[4], "@scope/tool@1.0.0");
    assert!(observe_plan(&plan, &empty)?.1.contains("did not appear"));

    // CE-E6: regular files inside `@scope/` (like README or .DS_Store) must not break npm_names.
    fixture.write("npm/lib/node_modules/@scope/README", "doc")?;
    fixture.write("npm/lib/node_modules/@scope/.DS_Store", "meta")?;
    let entry = fixture.write(
        "npm/lib/node_modules/@scope/tool/package.json",
        r#"{"name":"@scope/tool","version":"1.0.0","bin":{"cmd":"./cli.js"}}"#,
    )?;
    let script = fixture.write("npm/lib/node_modules/@scope/tool/cli.js", "")?;
    symlink(&script, bin.join("cmd"))?;

    let installed = Arc::new(node::npm(&npm_entry, &fixture.0)?);
    assert_eq!(installed.records.len(), 1);
    assert_eq!(installed.records[0].key.id, "@scope/tool");
    assert!(installed.records[0].blocked.is_none());
    assert!(
        observe_plan(&plan, &installed)?
            .1
            .contains("Verified installation")
    );

    let upgrade = Plan::for_record(&installed, 0, Action::Upgrade { latest: false })?;
    assert!(
        observe_plan(&upgrade, &installed)?
            .1
            .contains("Previous version still present")
    );

    fs::write(
        &entry,
        r#"{"name":"@scope/tool","version":"0.9.0","bin":{"cmd":"./cli.js"}}"#,
    )?;
    let updated = Arc::new(node::npm(&npm_entry, &fixture.0)?);
    let (changed, msg) = observe_plan(&upgrade, &updated)?;
    assert!(changed && msg.contains("1.0.0 → 0.9.0"), "{msg}");

    inventory.entries[0] = Arc::clone(&updated);
    assert!(
        inventory
            .install_plan("npm", "@scope/tool", path_text(&prefix)?)
            .is_err()
    );
    assert_eq!(inventory.rows(Some("@scope/tool"), None).len(), 1);
    assert_eq!(inventory.rows(Some("cmd"), None), []);
    assert_eq!(inventory.rows(None, Some("/wrong-prefix")), []);

    let other = fixture.path("other-prefix");
    inventory
        .entries
        .push(fixture.snapshot(Kind::Npm, other, Vec::new()));
    assert!(!inventory.unique_global(Manager::Npm));
    assert!(
        inventory
            .install_plan("npm", "@scope/tool", "global")
            .is_err()
    );

    let uninstall = Plan::for_record(&updated, 0, Action::Uninstall)?;
    assert_eq!(uninstall.args[0], "uninstall");
    assert!(!observe_plan(&uninstall, &updated)?.0);
    fs::remove_dir_all(root.join("@scope/tool"))?;
    let after_rm = node::npm(&npm_entry, &fixture.0)?;
    assert!(observe_plan(&uninstall, &after_rm)?.0);
    // Spec migration: an upgrade after which the target installation vanished now returns
    // ConfirmedFailure { exit_code: 5, changed: true } per docs/design/architecture.md.
    let gone = observe_plan_outcome(&upgrade, &after_rm);
    assert!(
        matches!(
            &gone,
            ReadbackOutcome::ConfirmedFailure { exit_code: 5, changed: true, facts }
                if facts.contains("new installation pending verification")
        ),
        "expected ConfirmedFailure(5) for vanished upgrade, got {gone:?}"
    );
    Ok(())
}

#[test]
fn install_specifiers_and_settings_parser_cover_ce_e5_and_ce_e9() -> TestResult {
    for bad in [
        "--force",
        "file:/tmp/pkg",
        "@scope",
        "pkg@npm:other",
        "pkg@https://host/a",
        "a/b",
        "pkg@",
    ] {
        assert!(node::package_spec(bad).is_err(), "{bad}");
    }
    assert_eq!(
        node::package_spec("@scope/foo@^1.0.0")?,
        ("@scope/foo", Some("^1.0.0"))
    );

    // CE-E5: pnpm `config.yaml` with `:` separator handles `@scope:registry:` and `//host/:_authToken:`.
    let parsed = node::parse_settings(
        "@scope:registry: https://registry.npmjs.org/\n//registry.npmjs.org/:_authToken: tok123\n",
        ':',
        true,
    )?;
    assert_eq!(
        parsed.get("@scope:registry").map(String::as_str),
        Some("https://registry.npmjs.org/")
    );
    assert_eq!(
        parsed
            .get("//registry.npmjs.org/:_authToken")
            .map(String::as_str),
        Some("tok123")
    );

    // CE-E9: `safe_key` rejects whitespace and control characters in scoped/auth keys.
    for bad in [
        "@a b:registry",
        "//host\n:evil/:_authToken",
        "@\x00:registry",
        "@:registry",
        "//:_authToken",
        "@a:b:registry",
    ] {
        assert!(!node::safe_key(bad, true), "CE-E9 accepted {bad:?}");
        assert!(!node::safe_key(bad, false), "CE-E9 accepted {bad:?}");
    }
    Ok(())
}

#[test]
fn npm_refuses_external_links_and_bins_owned_elsewhere() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_NPM_LINKS_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::npm_refuses_external_links_and_bins_owned_elsewhere",
            CHILD,
            &[],
        );
    }

    let fixture = Fixture::new()?;
    let prefix = fixture.path("npm");
    let root = prefix.join("lib/node_modules");
    let bin = prefix.join("bin");
    fs::create_dir_all(&root)?;
    fs::create_dir_all(&bin)?;
    fixture.exec("npm/bin/node", "#!/bin/sh\n")?;
    let npm_cli = fixture.exec("vendor/npm/bin/npm-cli.js", "#!/bin/sh\n")?;
    let npm_entry = bin.join("npm");
    symlink(&npm_cli, &npm_entry)?;

    fixture.write(
        "external/package.json",
        r#"{"name":"tool","version":"1.0.0"}"#,
    )?;
    symlink(fixture.path("external"), root.join("tool"))?;
    let snap = node::npm(&npm_entry, &fixture.0)?;
    assert!(
        snap.records[0]
            .blocked
            .as_deref()
            .is_some_and(|why| why.contains("symlink"))
    );

    fs::remove_file(root.join("tool"))?;
    fixture.write(
        "npm/lib/node_modules/tool/package.json",
        r#"{"name":"tool","version":"1.0.0","bin":"script"}"#,
    )?;
    fixture.write("npm/lib/node_modules/tool/script", "")?;
    symlink(fixture.path("external/package.json"), bin.join("tool"))?;
    let snap = Arc::new(node::npm(&npm_entry, &fixture.0)?);
    assert!(snap.listing_limit(0).is_some());
    assert!(Plan::for_record(&snap, 0, Action::Uninstall).is_err());
    Ok(())
}

#[test]
fn pnpm_native_groups_store_symlinks_and_dot_slash_shims_work_ce_e4_ce_e7_ce_e10() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_PNPM_CHILD";
    if env::var_os(CHILD).is_none() {
        let fixture = Fixture::new()?;
        let home = fixture.path("home");
        fs::create_dir_all(&home)?;
        let home_s = path_text(&home)?.to_owned();
        let pnpm_home = path_text(&fixture.path("pnpm-home"))?.to_owned();
        return run_clean_env_child(
            "native_app::tests::pnpm_native_groups_store_symlinks_and_dot_slash_shims_work_ce_e4_ce_e7_ce_e10",
            CHILD,
            &[("HOME", &home_s), ("PNPM_HOME", &pnpm_home)],
        );
    }

    let fixture = Fixture::new()?;
    let pnpm_home = PathBuf::from(env::var("PNPM_HOME")?);
    let root = pnpm_home.join("global/v11");
    let group = root.join("123-456");
    let bin = pnpm_home.join("bin");
    let store = fixture.path("store/v11");
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(group.join("node_modules/@scope"))?;
    let pnpm_bin = fixture.exec("pnpm", "#!/bin/sh\n")?;

    // CE-E4: `./bin/cli.js` leading `./` normalized so cmd-shim matches cleanly.
    // CE-E10: store symlink target outside group works even when store-dir is unset.
    let tool_dir = store.join("tool");
    fs::create_dir_all(tool_dir.join("bin"))?;
    fs::write(
        tool_dir.join("package.json"),
        r#"{"name":"tool","version":"1","bin":{"mycli":"./bin/cli.js"}}"#,
    )?;
    fs::write(tool_dir.join("bin/cli.js"), "#!/bin/sh\n")?;
    fs::write(
        group.join("package.json"),
        r#"{"dependencies":{"@scope/tool":"npm:tool@^1"}}"#,
    )?;
    let member_entry = group.join("node_modules/@scope/tool");
    symlink(&tool_dir, &member_entry)?;
    symlink(&group, root.join("one"))?;
    fs::write(
        bin.join("mycli"),
        format!(
            "#!/bin/sh\n# cmd-shim-target={}\n",
            member_entry.join("bin/cli.js").display()
        ),
    )?;

    let snap = Arc::new(node::pnpm(&pnpm_bin, &fixture.0)?);
    assert_eq!(snap.records.len(), 1);
    assert_eq!(snap.records[0].version, "1");
    assert_eq!(snap.records[0].group.as_ref(), Some(&group));
    assert!(
        snap.records[0].blocked.is_none(),
        "CE-E4: ./bin/cli.js shim must not be blocked: {:?}",
        snap.records[0].blocked
    );

    let default = Plan::for_record(&snap, 0, Action::Upgrade { latest: false })?;
    assert_eq!(default.args, ["update", "-g", "@scope/tool"]);
    let latest = Plan::for_record(&snap, 0, Action::Upgrade { latest: true })?;
    assert_eq!(latest.args, ["update", "-g", "--latest", "@scope/tool"]);
    assert!(
        latest
            .effects()
            .contains("cross the original request range")
    );

    // Duplicate group link -> listing_limit + Plan refuse uninstall.
    symlink(&group, root.join("duplicate"))?;
    let repeated = Arc::new(node::pnpm(&pnpm_bin, &fixture.0)?);
    assert_eq!(repeated.records.len(), 2);
    assert!(repeated.listing_limit(0).is_some());
    assert!(Plan::for_record(&repeated, 0, Action::Uninstall).is_err());
    fs::remove_file(root.join("duplicate"))?;

    // CE-E7: multi-member pnpm group flagged by listing_limit and refused by Plan.
    fs::write(
        group.join("package.json"),
        r#"{"dependencies":{"@scope/tool":"npm:tool@^1","side":"1"}}"#,
    )?;
    fs::create_dir_all(group.join("node_modules/side"))?;
    fs::write(
        group.join("node_modules/side/package.json"),
        r#"{"name":"side","version":"1"}"#,
    )?;
    let grouped = Arc::new(node::pnpm(&pnpm_bin, &fixture.0)?);
    assert_eq!(grouped.records.len(), 2);
    assert_eq!(grouped.records[0].members, 2);
    assert!(
        grouped.listing_limit(0).is_some(),
        "CE-E7: multi-member group"
    );
    assert!(Plan::for_record(&grouped, 0, Action::Uninstall).is_err());

    fs::remove_dir_all(&group)?;
    fs::remove_file(root.join("one"))?;
    let after = node::pnpm(&pnpm_bin, &fixture.0)?;
    let remove = Plan::for_record(&snap, 0, Action::Uninstall)?;
    assert_eq!(remove.args, ["remove", "-g", "@scope/tool"]);
    assert!(
        observe_plan(&remove, &after)?
            .1
            .contains("Managed record removed")
    );
    assert!(store.join("tool/package.json").is_file());
    fs::remove_dir_all(&tool_dir)?;
    assert!(observe_plan(&remove, &after)?.0);
    Ok(())
}

#[test]
fn brew_preserves_verified_targets_when_neighbor_lacks_receipt() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_NEIGHBOR_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::brew_preserves_verified_targets_when_neighbor_lacks_receipt",
            CHILD,
            &[],
        );
    }

    let fixture = Fixture::new()?;
    let brew_bin = fixture.exec("bin/brew", "#!/bin/sh\n")?;
    let cellar = fixture.path("Cellar");
    let receipt = fixture.formula("chosen", "1", "homebrew/core")?;
    let neighbor = fixture.formula("neighbor", "1", "homebrew/core")?;
    fs::remove_file(&neighbor)?;
    fs::create_dir(cellar.join("unlisted"))?;

    let before = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    assert_eq!(before.records.len(), 1);
    assert_eq!(before.records[0].name, "chosen");
    assert!(before.listing_limit(0).is_none());
    assert_ne!(before.issues.len(), 0);

    let remove = Plan::for_record(&before, 0, Action::Uninstall)?;
    let upgrade = Plan::for_record(&before, 0, Action::Upgrade { latest: false })?;
    assert_eq!(
        remove.args,
        ["uninstall", "--formula", "homebrew/core/chosen"]
    );
    assert_eq!(
        upgrade.args,
        ["upgrade", "--formula", "homebrew/core/chosen"]
    );

    // Removing chosen's receipt blocks readback/recheck.
    fs::remove_file(receipt)?;
    let broken = brew::inspect(&brew_bin, &fixture.0)?;
    assert!(observe_plan(&remove, &broken).is_err());

    fs::remove_dir(cellar.join("chosen/1"))?;
    let still_dir = brew::inspect(&brew_bin, &fixture.0)?;
    assert!(observe_plan(&remove, &still_dir).is_err());

    fs::remove_dir(cellar.join("chosen"))?;
    let after = brew::inspect(&brew_bin, &fixture.0)?;
    assert!(observe_plan(&remove, &after)?.0);
    Ok(())
}

/// CE-E1 + B8.3 (kills M6c): `<prefix>/etc/homebrew/brew.env` is audited before user `brew.env`,
/// whitespace around key names is trimmed without bypassing allowlist, and `HOMEBREW_PREFIX`
/// is stripped from `launch.env` while allowed caller settings are inherited.
#[test]
fn brew_audits_xdg_redirected_brew_env_trims_keys_and_strips_homebrew_prefix() -> TestResult {
    const CHILD: &str = "MACOPS_NATIVE_BREW_ENV_CHILD";
    if env::var_os(CHILD).is_none() {
        return run_clean_env_child(
            "native_app::tests::brew_audits_xdg_redirected_brew_env_trims_keys_and_strips_homebrew_prefix",
            CHILD,
            &[
                ("HOMEBREW_PREFIX", "/attacker/prefix"),
                ("HOMEBREW_NO_AUTOREMOVE", "1"),
            ],
        );
    }

    let fixture = Fixture::new()?;
    let brew_bin = fixture.exec(
        "bin/brew",
        "#!/bin/sh\nprintf '%s|%s\\n' \"${HOMEBREW_PREFIX-}\" \"${HOMEBREW_NO_AUTOREMOVE-}\"\n",
    )?;
    fixture.formula("demo", "1", "homebrew/core")?;

    // Valid prefix brew.env with padded whitespace around key (B8.3) pointing to clean XDG dir.
    let xdg = fixture.path("custom-xdg");
    fixture.write(
        "etc/homebrew/brew.env",
        &format!(
            "# comment\n  HOMEBREW_NO_AUTO_UPDATE \t = 1\n\tHOMEBREW_XDG_CONFIG_HOME = {}\n",
            xdg.display()
        ),
    )?;
    fixture.write(
        "custom-xdg/homebrew/brew.env",
        "  HOMEBREW_NO_INSTALL_CLEANUP = 1\n",
    )?;

    let snap = Arc::new(brew::inspect(&brew_bin, &fixture.0)?);
    let plan = Plan::for_record(&snap, 0, Action::Uninstall)?;
    let inv = Inventory {
        workspaces: BTreeMap::new(),
        entries: vec![snap],
        notices: Vec::new(),
    };
    // CE-E1a: Inventory::command uses launch.env (HOMEBREW_PREFIX stripped, HOMEBREW_NO_AUTOREMOVE kept).
    let out = inv.command(&plan)?.output()?;
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout)?, "|1\n");

    // CE-E1b: attacker key inside the XDG-redirected user brew.env MUST be caught!
    fixture.write(
        "custom-xdg/homebrew/brew.env",
        "  HOMEBREW_RUBY_PATH \t = /evil/ruby\n",
    )?;
    let err = brew::inspect(&brew_bin, &fixture.0).unwrap_err();
    assert!(
        err.contains("HOMEBREW_RUBY_PATH"),
        "CE-E1b missed redirected brew.env: {err}"
    );
    Ok(())
}

// Migrated from `Stamp` / `execution::digest`: Wave 3B dropped openssl hashing and `Stamp`.
// Protected behavior: `physical` resolves canonical paths & absent descendants while rejecting
// relative paths, `..` traversal, and control chars in `path_text`.
#[test]
fn canonical_paths_and_path_text_reject_traversal_and_control_chars() -> TestResult {
    let fixture = Fixture::new()?;
    let path = fixture.write("data/record", "abc")?;
    assert!(!execution::present(&fixture.path("missing"))?);
    let link = fixture.path("link");
    symlink(&path, &link)?;
    assert_eq!(physical(&link)?, path);
    assert_eq!(
        physical(&fixture.path("data/absent/descendant"))?,
        fixture.path("data/absent/descendant")
    );
    assert!(physical(Path::new("relative")).is_err());
    assert!(physical(Path::new("/some/../path")).is_err());
    assert!(path_text(Path::new("/invalid\npath")).is_err());
    Ok(())
}
