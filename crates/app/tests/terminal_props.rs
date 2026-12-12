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
import os, pty, subprocess, sys, termios
mo, lang, plugin = sys.argv[1:]
for fmt in [[], ['--json'], ['--format','tsv']]:
    cmd = [mo,'--lang',lang,'plugin','ls',*fmt]
    ref = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
    assert ref.returncode == 0 and plugin.encode() in ref.stdout, ref
    m,s = pty.openpty()
    try:
        original = termios.tcgetattr(s)
        out = subprocess.run(cmd, stdin=s, stdout=subprocess.PIPE, stderr=s, timeout=4)
        assert out.returncode == ref.returncode and out.stdout == ref.stdout, (ref,out)
        assert termios.tcgetattr(s) == original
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
original = termios.tcgetattr(s)
p = subprocess.Popen([mo,*args.split()],stdin=s,stdout=s,stderr=s)
def wait_for(text):
    data = bytearray()
    end = time.monotonic()+4
    while text.encode() not in data and time.monotonic()<end and p.poll() is None:
        if select.select([m],[],[],0.1)[0]:
            data.extend(os.read(m,8192))
    assert text.encode() in data,(text,data)
try:
    if args == 'pack':
        wait_for('Specific host')
        os.write(m,b'\x1b[B\r')
        wait_for('Claude Code')
        os.write(m,b'\r')
    wait_for(label)
    for i,cmd in enumerate(expected):
        os.write(m, b'\r' if i==0 else b'\x1b[B')
        wait_for(cmd)
    os.write(m,b'\x1b')
    wait_for(label)
    os.write(m,b'q')
    assert p.wait(timeout=4)==0
    assert termios.tcgetattr(s)==original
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
fn prop_claude_focus_and_preview_agree_on_scope_and_impact() {
    property::check_prop(
        "Claude plugin focus",
        459,
        4,
        |r| (r.range(65), r.range(10000)),
        |(width, n)| {
            let id = format!("demo{n}@fixture");
            let env = TestEnv::new("terminal-claude");
            let root = env.home.join(".claude/plugins/marketplaces/fixture");
            env.write(
                "home/.claude/plugins/marketplaces/fixture/.claude-plugin/marketplace.json",
                &json!({"plugins":[{"name":format!("demo{n}")},{"name":"other"}]}).to_string(),
            );
            env.write(
                "home/.claude/plugins/known_marketplaces.json",
                &json!({"fixture":{"source":{"source":"path","path":root},"installLocation":root}})
                    .to_string(),
            );
            env.write(
                "home/.claude/plugins/installed_plugins.json",
                &json!({"plugins":{&id:[{"scope":"user","version":"1.0"}]}}).to_string(),
            );
            env.write(
                "home/.claude/settings.json",
                &json!({"enabledPlugins":{&id:false}}).to_string(),
            );
            env.write(
                "xdg/config/mise/config.toml",
                "[tools]\n\"aqua:anthropics/claude-code\"=\"2.1.332\"\n",
            );
            env.write_exec(
                "xdg/data/mise/installs/aqua-anthropics-claude-code/2.1.332/claude",
                "#!/bin/sh\necho \"$*\" >> \"$HOME/writes\"\nexit 77\n",
            );
            env.write_exec("bin/mise",r#"#!/bin/sh
cfg="$XDG_CONFIG_HOME/mise/config.toml"
case "$*" in
 *"config ls --json"*) printf '[{"path":"%s","tools":["aqua:anthropics/claude-code"],"override":false}]' "$cfg";;
 *"ls --global --json aqua:anthropics/claude-code"*) printf '[{"source":{"path":"%s"},"requested_version":"2.1.332","version":"2.1.332","installed":true,"active":true,"install_path":"%s"}]' "$cfg" "$XDG_DATA_HOME/mise/installs/aqua-anthropics-claude-code/2.1.332";;
 *) echo "$*" >> "$HOME/writes"; exit 77;;
esac
"#);
            let mut commands = vec![];
            for (verb, native, impact) in [
                ("enable", "enable", "dependencies"),
                ("upgrade", "update", "restart"),
                ("uninstall", "uninstall", "remove plugin data"),
                ("install", "install", "dependencies"),
            ] {
                let target = if verb == "install" {
                    "other@fixture"
                } else {
                    &id
                };
                let row = preview(&env, &["plugin", verb, target])?;
                let tail = ["plugin", native, "--scope", "user", target];
                if !row["impact"].as_str().is_some_and(|s| s.contains(impact))
                    || !row["argv"]
                        .as_array()
                        .is_some_and(|a| a.ends_with(&tail.map(Value::from)))
                {
                    return Err(row.to_string());
                }
                commands.push(format!(
                    "CLAUDE_CONFIG_DIR={}/.claude claude {}",
                    env.home.display(),
                    tail.join(" ")
                ));
            }
            driver(
                &env,
                FOCUS,
                &[
                    &(240 + width).to_string(),
                    &id,
                    "plugin ls --host claude",
                    &commands[0],
                    &commands[1],
                    &commands[2],
                ],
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
            for base in [".agents", ".claude"] {
                env.write(
                    &format!("home/{base}/skills/{name}/SKILL.md"),
                    &format!("---\nname: {name}\n---\n"),
                );
            }
            env.write("xdg/state/skills/.skill-lock.json", &lock);
            env.write("home/.claude/.local/state/skills/.skill-lock.json", &lock);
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
                &format!("npx skills add {src} --global --agent claude-code --skill '*' --copy"),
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
