mod common;
#[path = "common/property.rs"]
pub mod property;
use common::{TestEnv, text};
use serde_json::{Value, json};
use std::process::Command;

// The child inherits only TestEnv's synthetic HOME, PATH, XDG and temp roots.
fn driver(env: &TestEnv, code: &str, args: &[&str]) -> Result<(), String> {
    let mut py = Command::new("/usr/bin/python3");
    py.env_clear().current_dir(&env.work);
    for (k, v) in env.mo().get_envs() {
        if let Some(v) = v {
            py.env(k, v);
        }
    }
    let out = py
        .env("TERM", "xterm-256color")
        .args(["-B", "-c", code, env!("CARGO_BIN_EXE_macops")])
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() || env.home.join("writes").exists() {
        return Err(text(&out));
    }
    Ok(())
}

fn codex(id: &str) -> TestEnv {
    let env = TestEnv::new("terminal");
    let root = env.root.join("fixture");
    env.write("fixture/.codex-plugin/marketplace.json", "{}");
    env.write(
        "home/.codex/config.toml",
        &format!("[marketplaces.fixture]\nsource = \"{}\"\n", root.display()),
    );
    let market = json!({
        "name":"fixture", "root":root,
        "marketplaceSource":{"sourceType":"local","source":root}
    });
    env.write(
        "home/markets",
        &json!({"marketplaces":[market]}).to_string(),
    );
    let plugin = json!({
        "pluginId":id, "marketplaceName":"fixture", "installed":true,
        "enabled":true, "version":"1.0", "source":{"source":"local","path":root}
    });
    env.write(
        "home/plugins",
        &json!({"installed":[plugin],"available":[]}).to_string(),
    );
    env.write_exec(
        "bin/codex",
        r#"#!/bin/sh
case "$*" in
 "plugin marketplace list "*) cat "$HOME/markets";;
 "plugin list "*) cat "$HOME/plugins";;
 *) echo "$*" >> "$HOME/writes"; exit 77;;
esac
"#,
    );
    env
}

#[test]
fn prop_redirected_stdout_preserves_plugin_listing_without_prompt() {
    property::check_prop(
        "redirected stdout",
        457,
        5,
        |r| (r.bool(), r.range(1000)),
        |(zh, n)| {
            let id = format!("demo{n}@fixture");
            let env = codex(&id);
            driver(
                &env,
                r"
import fcntl, os, pty, subprocess, sys, termios
mo, lang, plugin = sys.argv[1:]
def take_ctty():
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)
for fmt in [[], ['--json'], ['--format','tsv']]:
    cmd = [mo,'--lang',lang,'plugin','ls',*fmt]
    ref = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
    assert ref.returncode == 0 and plugin.encode() in ref.stdout, ref
    m,s = pty.openpty()
    try:
        original = termios.tcgetattr(m)
        out = subprocess.run(cmd, stdin=s, stdout=subprocess.PIPE, stderr=s, start_new_session=True, preexec_fn=take_ctty, timeout=4)
        assert out.returncode == ref.returncode and out.stdout == ref.stdout, (ref,out)
        assert termios.tcgetattr(m) == original
    finally:
        os.close(m)
        os.close(s)
",
                &[if *zh { "zh" } else { "en" }, &id],
            )
        },
    );
}

const FOCUS: &str = r"
import fcntl, os, pty, select, struct, subprocess, sys, termios, time
mo, width, label, args, *expected = sys.argv[1:]
m,s = pty.openpty()
fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 34, int(width), 0, 0))
original = termios.tcgetattr(m)
def take_ctty():
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)
p = subprocess.Popen([mo,*args.split()],stdin=s,stdout=s,stderr=s,start_new_session=True,preexec_fn=take_ctty)
def wait_for(text):
    data = bytearray()
    end = time.monotonic()+4
    while text.encode() not in data and time.monotonic()<end and p.poll() is None:
        if select.select([m],[],[],0.1)[0]:
            data.extend(os.read(m,8192))
    assert text.encode() in data,(text,data)
    return data
try:
    if args == 'pack':
        wait_for('Specific host')
        os.write(m,b'\x1b[B\r')
        wait_for('Continue')
        os.write(m,b'\x1b[B\r')
    wait_for(label)
    for i,cmd in enumerate(expected):
        if cmd.startswith('!'):
            assert cmd[1:].encode() not in data, data
            continue
        if cmd.startswith('+'):
            assert cmd[1:].encode() in data, data
            continue
        os.write(m, b'\r' if i==0 else b'\x1b[B')
        data = wait_for(cmd)
    os.write(m,b'\x1b')
    wait_for(label)
    os.write(m,b'q')
    end = time.monotonic()+4
    while p.poll() is None and time.monotonic()<end:
        if select.select([m],[],[],0.05)[0]:
            try:
                if not os.read(m,8192): break
            except OSError: break
    assert p.wait(timeout=max(0.1, end-time.monotonic()))==0
    assert termios.tcgetattr(m)==original
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
    os.close(m)
    os.close(s)
";

fn preview(env: &TestEnv, args: &[&str]) -> Result<Value, String> {
    let out = env
        .mo()
        .args(args)
        .args(["--preview", "--json"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() || env.home.join("writes").exists() {
        return Err(text(&out));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))
}

#[test]
fn prop_codex_remove_focus_and_market_impact_before_enter() {
    property::check_prop(
        "Codex remove scope",
        458,
        5,
        |r| (r.range(65), r.range(10000)),
        |(width, n)| {
            let id = format!("demo{n}@fixture");
            let env = codex(&id);
            let row = preview(&env, &["market", "remove", "fixture", "--host", "codex"])?;
            if !row["impact"].as_str().is_some_and(|s| s.contains(&id)) {
                return Err(row.to_string());
            }
            let cmd = format!(
                "CODEX_HOME={}/.codex codex plugin remove {id}",
                env.home.display()
            );
            driver(
                &env,
                FOCUS,
                &[
                    &(240 + width).to_string(),
                    &id,
                    "plugin ls --host codex",
                    &cmd,
                ],
            )
        },
    );
}

#[test]
fn prop_codex_install_focus_and_preview_agree_on_scope_and_impact() {
    property::check_prop(
        "Codex plugin installation",
        459,
        4,
        |r| (r.range(65), r.range(10000)),
        |(width, n)| {
            let id = format!("new{n}@fixture");
            let env = codex(&id);
            let root = env.root.join("fixture");
            let candidate = json!({
                "pluginId": id, "marketplaceName": "fixture",
                "installed": false, "enabled": false,
                "source": {"source":"local", "path":root}
            });
            env.write(
                "home/plugins",
                &json!({"installed":[],"available":[candidate]}).to_string(),
            );
            let row = preview(&env, &["plugin", "install", &id, "--host", "codex"])?;
            let args = ["plugin", "add", &id];
            if !row["impact"]
                .as_str()
                .is_some_and(|s| s.contains(&id) && s.contains(&root.display().to_string()))
                || !row["argv"]
                    .as_array()
                    .is_some_and(|a| a.ends_with(&args.map(Value::from)))
            {
                return Err(row.to_string());
            }
            let command = format!(
                "CODEX_HOME={}/.codex codex {}",
                env.home.display(),
                args.join(" ")
            );
            driver(
                &env,
                FOCUS,
                &[&(240 + width).to_string(), &id, "plugin ls", &command],
            )
        },
    );
}

#[test]
fn prop_dock_keeps_manager_specific_targets_and_scope_flags() {
    property::check_prop(
        "manager focus",
        460,
        3,
        |r| (r.range(65), r.range(999)),
        |(width, n)| {
            let env = TestEnv::new("terminal-actions");
            let cols = (width + 240).to_string();
            let run = |label: &str, args: &str, cmd: &str| {
                driver(&env, FOCUS, &[&cols, label, args, cmd])
            };
            let name = format!("member{n}");
            let src = format!("org/pack{n}");
            let skill = json!({
                "source":src, "installMode":"copy", "updatedAt":"2099-01-01T00:00:00.000Z"
            });
            let lock = json!({"version":3,"skills":{&name:skill}}).to_string();
            for base in [".agents", ".continue"] {
                env.write(
                    &format!("home/{base}/skills/{name}/SKILL.md"),
                    &format!("---\nname: {name}\n---\n"),
                );
            }
            env.write("xdg/state/skills/.skill-lock.json", &lock);
            env.write("home/.continue/.local/state/skills/.skill-lock.json", &lock);
            let trap = "#!/bin/sh\necho \"$*\" >> \"$HOME/writes\"\nexit 70\n";
            env.write_exec("bin/npx", trap);
            run(
                &name,
                "skill ls --scope user",
                &format!("npx skills remove {name} --agent codex --global"),
            )?;
            run(
                &src,
                "pack ls --scope user",
                &format!("npx skills update --global --source {src}"),
            )?;
            run(
                &src,
                "pack",
                &format!("npx skills add {src} --global --agent continue --skill '*' --copy"),
            )?;
            env.write_exec(
                &format!("xdg/data/mise/installs/http-grok/1.{n}.0/bin/grok"),
                trap,
            );
            let cfg = env.write(
                "xdg/config/mise/config.toml",
                &format!("[tools]\nnode = \"22.{n}\"\n"),
            );
            env.write_exec("bin/mise",r#"#!/bin/sh
case "$*" in
 *"config ls --json"*) printf '[{"path":"%s","tools":["node"],"override":false}]' "$XDG_CONFIG_HOME/mise/config.toml";;
 *"ls "*) echo '[]';;
 *) echo "$*" >> "$HOME/writes"; exit 77;;
esac
"#);
            run("Grok", "agent", "mise upgrade --global http:grok")?;
            run(
                "Node",
                "app",
                &format!("mise unuse --no-prune --path {} node@22.{n}", cfg.display()),
            )
        },
    );
}

#[test]
fn prop_details_show_observed_paths_and_keep_fallback_records_read_only() {
    property::check_prop(
        "detail evidence",
        1072,
        3,
        |r| r.range(1000),
        |n| {
            let env = TestEnv::new("read-only-detail");
            let id = format!("plugin{n}@demo");
            env.write(
                "home/.codex/config.toml",
                &format!("[plugins.\"{id}\"]\nenabled=true\n"),
            );
            env.write_exec("bin/codex","#!/bin/sh\ncase \"$*\" in *list*) exit 1;; *) echo error > \"$HOME/writes\";; esac\n");
            driver(
                &env,
                FOCUS,
                &["260", &id, "plugin ls", "Read-only", "!plugin remove"],
            )?;
            let env = TestEnv::new("agent-paths");
            let version = format!("1.0.{n}");
            let install = env.write_exec(
                &format!("xdg/data/mise/installs/http-grok/{version}/bin/grok"),
                "#!/bin/sh\nexit 93\n",
            );
            let launcher = env.write_exec("bin/grok", "#!/bin/sh\nexit 93\n");
            driver(
                &env,
                FOCUS,
                &[
                    "260",
                    "Grok",
                    "agent",
                    &install.to_string_lossy(),
                    &format!("+{}", launcher.display()),
                ],
            )
        },
    );
}

#[test]
fn prop_unverified_markets_and_duplicate_plugin_ids_never_offer_removal() {
    property::check_prop(
        "Codex read-only plugin rows",
        1073,
        2,
        |r| r.range(1000),
        |n| {
            let id = format!("demo{n}@fixture");
            for issue in ["missing", "partial", "duplicate"] {
                let env = codex(&id);
                let file = if issue == "duplicate" {
                    "plugins"
                } else {
                    "markets"
                };
                let path = env.home.join(file);
                let input = std::fs::read(path).map_err(|e| e.to_string())?;
                let mut doc: Value = serde_json::from_slice(&input).map_err(|e| e.to_string())?;
                match issue {
                    "missing" => doc = json!({}),
                    "partial" => doc["marketplaces"] = json!([doc["marketplaces"][0], {}]),
                    _ => doc["available"] = doc["installed"].clone(),
                }
                env.write(&format!("home/{file}"), &doc.to_string());
                let preview =
                    env.run(&["plugin", "uninstall", &id, "--host", "codex", "--preview"]);
                let code = if issue == "duplicate" { 3 } else { 4 };
                if preview.status.code() != Some(code) || !preview.stdout.is_empty() {
                    return Err(text(&preview));
                }
                driver(
                    &env,
                    FOCUS,
                    &["260", &id, "plugin ls", "Read-only", "!plugin remove"],
                )
                .map_err(|err| format!("{issue}: {err}"))?;
            }
            Ok(())
        },
    );
}

const NARROW_SCRIPT: &str = r"
import fcntl, os, pty, select, signal, struct, subprocess, sys, termios, time
mo, cols = sys.argv[1:]
cols = int(cols)
m, s = pty.openpty()
fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 24, cols, 0, 0))
original = termios.tcgetattr(m)
def take_ctty():
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)
p = subprocess.Popen(
    [mo, 'plugin', 'ls', '--host', 'codex'],
    stdin=s, stdout=s, stderr=s,
    start_new_session=True, preexec_fn=take_ctty,
)
def wait_for(token):
    data = bytearray()
    end = time.monotonic() + 6
    while token.encode() not in data and time.monotonic() < end:
        if select.select([m], [], [], 0.1)[0]:
            try:
                chunk = os.read(m, 8192)
                if not chunk:
                    break
                data.extend(chunk)
            except OSError:
                break
        elif p.poll() is not None:
            break
    assert token.encode() in data, (token, data)
    return data
try:
    wait_for('search')
    fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 28, cols + 10, 0, 0))
    time.sleep(0.1)
    fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 24, cols, 0, 0))
    os.write(m, b'/target9')
    wait_for('/ target9')
    os.write(m, b'\r')
    detail = wait_for('Esc back')
    assert b'fixture' in detail and b'Remove' in detail, detail
    os.write(m, b'\x1b')
    wait_for('search')
    os.write(m, b'/target9')
    wait_for('/ target9')
    os.write(m, b'\r')
    wait_for('Esc back')
    os.write(m, b'\r')
    wait_for('HANDOFF_READY')
    os.write(m, b'\x03')
    wait_for('Back')
    os.write(m, b'\r')
    wait_for('search')
    os.write(m, b'q')
    end = time.monotonic() + 5
    while p.poll() is None and time.monotonic() < end:
        if select.select([m], [], [], 0.05)[0]:
            try:
                if not os.read(m, 8192):
                    break
            except OSError:
                break
    assert p.wait(timeout=max(0.1, end - time.monotonic())) == 0
    assert termios.tcgetattr(m) == original
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
    os.close(m)
    os.close(s)
";

#[test]
fn narrow_and_80_col_tty_handles_resize_search_cancel_handoff_and_interrupt() {
    let env = codex("target9@fixture");
    let root = env.root.join("fixture");
    let p1 = json!({
        "pluginId": "alpha1@fixture", "marketplaceName": "fixture", "installed": true,
        "enabled": true, "version": "1.0", "source": {"source": "local", "path": root}
    });
    let p2 = json!({
        "pluginId": "target9@fixture", "marketplaceName": "fixture", "installed": true,
        "enabled": true, "version": "2.0", "source": {"source": "local", "path": root}
    });
    env.write(
        "home/plugins",
        &json!({"installed": [p1, p2], "available": []}).to_string(),
    );
    env.write_exec(
        "bin/codex",
        r#"#!/bin/sh
case "$*" in
 "plugin marketplace list "*) cat "$HOME/markets";;
 "plugin list "*) cat "$HOME/plugins";;
 "plugin remove target9@fixture")
   trap 'exit 130' INT
   printf 'HANDOFF_READY\n'
   while :; do sleep 1; done
   ;;
 *) exit 77;;
esac
"#,
    );
    for cols in ["80", "56"] {
        driver(&env, NARROW_SCRIPT, &[cols]).unwrap_or_else(|e| panic!("cols={cols}: {e}"));
    }
}
