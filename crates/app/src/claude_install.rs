//! Shared presentation and write operations for global Claude Code installation across app and agent.

use crate::i18n::{t, tf};
use crate::mise::claude::{Action, ClaudeInstall, ID};
use crate::{app, chezmoi, cli::ObjectArgs, dispatch::Operation, mise, object::ObjectKey, output};
use crate::{terminal::operation, util};
use std::io::{self, Write as _};
use std::{path::Path, process::ExitCode};

pub(crate) fn pin(sel: &ObjectArgs, preview: bool) -> io::Result<ExitCode> {
    let ver = sel
        .id
        .as_deref()
        .and_then(|s| s.strip_prefix(ID)?.strip_prefix('@'))
        .unwrap_or("");
    run(Action::Pin(ver), sel, preview)
}
pub(crate) fn run(action: Action<'_>, sel: &ObjectArgs, preview: bool) -> io::Result<ExitCode> {
    let (want, hint) = match action {
        Action::Pin(v) => (
            format!("{ID}@{v}"),
            format!("{ID}@{}", t("claude_install.exact_version_placeholder")),
        ),
        Action::Upgrade => (ID.into(), ID.into()),
    };
    if sel.manager.as_deref() != Some("mise")
        || sel.scope.as_deref() != Some("global")
        || sel.id.as_deref() != Some(want.as_str())
    {
        return app::stop(&tf(
            "claude_install.err.global_selector",
            &[("hint", &hint)],
        ));
    }
    let (plan, ses) = match mise::open(None).and_then(|s| {
        let miss = || mise::MiseError::Text(t("claude_install.err.no_global_decl").to_owned());
        let facts = s.claude()?.ok_or_else(miss)?;
        Ok((s.claude_plan(action, facts)?, s))
    }) {
        Ok(v) => v,
        Err(e) => return app::adapt(e),
    };
    let gate = match action {
        Action::Pin(_) => match clean_diff(&plan.0.1) {
            Ok(k) => Some(k),
            Err(m) => return app::stop(&m),
        },
        Action::Upgrade => None,
    };
    let launch = plan.launch();
    let name = ["upgrade", "pin"][usize::from(matches!(action, Action::Pin(_)))];
    let imp = t("claude_install.impact.global");
    let op = Operation::new(
        (name, &plan.0.0, imp),
        (&launch, &plan.1, &plan.4),
        (false, &["MISE_CEILING_PATHS"]),
    );
    let check = || {
        ses.recheck_claude(&plan).map_err(|e| reason(&e))?;
        if let Some(exp) = &gate
            && clean_diff(&plan.0.1)? != *exp
        {
            return Err(t("claude_install.err.chezmoi_changed").to_owned());
        }
        Ok(())
    };
    let read = || {
        let found = ses.claude().map_err(|e| reason(&e))?;
        let same = |c: &ClaudeInstall| c.0 == plan.0.0 && c.1 == plan.0.1;
        let cur = found
            .filter(same)
            .ok_or_else(|| t("claude_install.err.origin_lost").to_owned())?;
        Ok((cur.2 != plan.0.2 || cur.3 != plan.0.3, description(&cur)))
    };
    let (code, ver_ok) = op.run_plan(preview, check, Some(&read))?;
    if let (Some(exp), Action::Pin(ver)) = (gate, action)
        && ver_ok == Some(true)
        && plan.0.2 != ver
        && let Ok((key, diff)) = chezmoi::strict_file_diff(&plan.0.1)
        && key == exp
        && !diff.is_empty()
    {
        let cfg = &plan.0.1;
        let mo = format!("mo config re-add {}", util::quote(&util::disp(cfg)));
        let nat = chezmoi::preview_line(&chezmoi::write_args("re-add", Path::new(&key.scope), cfg));
        let text = || {
            writeln!(
                io::stdout(),
                "{}",
                tf(
                    "claude_install.hint.readd_line",
                    &[("mo", &mo), ("nat", &nat)],
                )
            )
        };
        operation::suggestion(t("claude_install.hint.readd_title"), None, &mo, &nat, text)?;
    }
    Ok(code)
}
fn clean_diff(p: &Path) -> Result<ObjectKey, String> {
    let dp = p.display().to_string();
    match chezmoi::strict_file_diff(p) {
        Ok((k, diff)) if diff.is_empty() => Ok(k),
        Ok(_) => Err(tf("claude_install.err.chezmoi_dirty", &[("path", &dp)])),
        Err(e) => {
            let r = chezmoi::error_reason(&e);
            Err(tf(
                "claude_install.err.chezmoi_diff_failed",
                &[("path", &dp), ("reason", &r)],
            ))
        }
    }
}
pub(crate) fn description(f: &ClaudeInstall) -> String {
    let st = match &f.4 {
        Some(p) => tf(
            "claude_install.desc.installed",
            &[("version", &f.3), ("path", &p.path.display().to_string())],
        ),
        None => t("claude_install.desc.declared_only").to_owned(),
    };
    let (k, cfg) = (&f.0, f.1.display().to_string());
    tf(
        "claude_install.desc.summary",
        &[
            ("manager", &k.manager),
            ("id", &k.id),
            ("scope", &k.scope),
            ("request", &f.2),
            ("status", &st),
            ("config", &cfg),
        ],
    )
}
pub(crate) fn print(facts: Option<&ClaudeInstall>) -> io::Result<()> {
    let line = facts.map_or_else(
        || t("claude_install.desc.no_global").to_owned(),
        description,
    );
    writeln!(io::stdout(), "{}", output::sanitize(&line, false))
}
pub(crate) fn reason(e: &mise::MiseError) -> String {
    match e {
        mise::MiseError::Text(m) => m.clone(),
        mise::MiseError::Native(o) => tf(
            "claude_install.err.mise_exit",
            &[
                ("status", &o.status.to_string()),
                ("stderr", String::from_utf8_lossy(&o.stderr).trim()),
            ],
        ),
        mise::MiseError::NotFound => t("claude_install.err.mise_not_found").to_owned(),
        mise::MiseError::Start(x) => x.to_string(),
    }
}
