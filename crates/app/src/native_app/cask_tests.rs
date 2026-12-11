// Migrated from legacy `substitute_snapshot` + `execution::digest` (openssl):
// Wave 2–3B eliminated openssl hashing and subprocess JSON listing in favor of direct-FS
// `brew::inspect` reading `Cellar` / `Caskroom` receipts directly.
// Protected behavior: full cask install -> payload drift -> upgrade -> uninstall lifecycle
// delegates to native `brew`, reads real disk receipts via `brew::inspect`, and observes
// exact version/removal transitions via `observe_plan`.
use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const ID: &str = "example/fixture/bundle";
const SCRIPT: &str = r#"#!/bin/sh
set -eu
PREFIX=$(dirname "$(dirname "$0")")
test "$#" = 3 && test "$2" = --cask && test "$3" = example/fixture/bundle || exit 29
printf '%s\n' "$*" >> "$PREFIX/calls"
room="$PREFIX/Caskroom/bundle"
appdir="$PREFIX/Applications"
app="$appdir/Different Name.app"
case "$1" in
  install|upgrade)
    version=$(cat "$PREFIX/next")
    rm -rf "$room" "$app"
    metadata="$room/.metadata"
    dir="$metadata/$version/123/Casks"
    mkdir -p "$dir" "$room/$version" "$app/Contents"
    printf 'payload %s' "$version" > "$app/Contents/payload"
    ln -s "$app" "$room/$version/Different Name.app"
    printf '{"source":{"tap":"example/fixture","version":"%s"}}' "$version" > "$metadata/INSTALL_RECEIPT.json"
    printf '{"artifacts":[{"app":["Different Name.app"]}]}' > "$dir/bundle.json"
    ;;
  uninstall)
    rm -rf "$room" "$app"
    ;;
  *) exit 30 ;;
esac
"#;

#[test]
fn cask_lifecycle_delegates_deployment_and_reads_homebrew_records() -> TestResult {
    const CHILD: &str = "MACOPS_CASK_LIFECYCLE_CHILD";
    if env::var_os(CHILD).is_none() {
        let home_ws = Workspace::open()?;
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args([
            "--exact",
            "native_app::cask_tests::cask_lifecycle_delegates_deployment_and_reads_homebrew_records",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HOME", &home_ws.cwd);
        for (k, _) in env::vars_os() {
            if k.to_str().is_some_and(|s| {
                s.starts_with("HOMEBREW_")
                    || s.to_ascii_lowercase().starts_with("dyld_")
                    || s.to_ascii_lowercase().starts_with("ld_")
            }) {
                cmd.env_remove(&k);
            }
        }
        let out = cmd.output()?;
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return Ok(());
    }

    let workspace = Workspace::open()?;
    let root = workspace.cwd.clone();
    for dir in ["bin", "Applications", "Cellar", "Caskroom"] {
        fs::create_dir_all(root.join(dir))?;
    }
    let program = root.join("bin/brew");
    fs::write(&program, SCRIPT)?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;

    let mut inventory = Inventory {
        workspaces: BTreeMap::from([(Manager::Brew, workspace)]),
        entries: Vec::new(),
        notices: Vec::new(),
    };
    let reload = |inv: &mut Inventory| -> Result<()> {
        let ws = inv.ws(Manager::Brew)?;
        let snap = Arc::new(brew::inspect(&program, ws)?);
        inv.entries = vec![snap];
        Ok(())
    };

    let scope = path_text(&root.join("Caskroom"))?.to_owned();
    fs::write(root.join("next"), "1.0")?;
    reload(&mut inventory)?;
    let install = inventory.install_plan("homebrew", ID, &scope)?;
    assert!(install.warning.is_none(), "{:?}", install.warning);
    assert!(!root.join("calls").exists());
    inventory.recheck(&install)?;
    assert!(inventory.command(&install)?.status()?.success());
    let after_install = brew::inspect(&program, inventory.ws(Manager::Brew)?)?;
    let (changed, msg) = observe_plan(&install, &after_install)?;
    assert!(changed && msg.contains("1.0"), "{msg}");

    // Payload change inside .app does not break uninstall planning.
    let app = root.join("Applications/Different Name.app");
    let payload = app.join("Contents/payload");
    fs::write(&payload, "different app")?;
    reload(&mut inventory)?;
    assert!(Plan::for_record(&inventory.entries[0], 0, Action::Uninstall).is_ok());
    assert_eq!(fs::read_to_string(root.join("calls"))?.lines().count(), 1);

    // Upgrade 1.0 -> 2.0.
    fs::write(root.join("next"), "2.0")?;
    reload(&mut inventory)?;
    let upgrade = Plan::for_record(&inventory.entries[0], 0, Action::Upgrade { latest: false })?;
    inventory.recheck(&upgrade)?;
    assert!(inventory.command(&upgrade)?.status()?.success());
    let after_upgrade = brew::inspect(&program, inventory.ws(Manager::Brew)?)?;
    let (changed, msg) = observe_plan(&upgrade, &after_upgrade)?;
    assert!(changed && msg.contains("1.0 → 2.0"), "{msg}");
    assert_eq!(fs::read_to_string(&payload)?, "payload 2.0");

    // Uninstall.
    reload(&mut inventory)?;
    let uninstall = Plan::for_record(&inventory.entries[0], 0, Action::Uninstall)?;
    inventory.recheck(&uninstall)?;
    assert!(inventory.command(&uninstall)?.status()?.success());
    let after_uninstall = brew::inspect(&program, inventory.ws(Manager::Brew)?)?;
    let (changed, msg) = observe_plan(&uninstall, &after_uninstall)?;
    assert!(changed && msg.contains("managed record removed"), "{msg}");
    assert!(!app.exists());
    assert_eq!(
        fs::read_to_string(root.join("calls"))?
            .lines()
            .collect::<Vec<_>>(),
        [
            "install --cask example/fixture/bundle",
            "upgrade --cask example/fixture/bundle",
            "uninstall --cask example/fixture/bundle",
        ]
    );
    Ok(())
}
