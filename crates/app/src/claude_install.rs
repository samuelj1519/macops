//! app 与 agent 共用 Claude Code 全局安装的呈现和写操作。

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
        Action::Pin(v) => (format!("{ID}@{v}"), format!("{ID}@<完整版本>")),
        Action::Upgrade => (ID.into(), ID.into()),
    };
    if sel.manager.as_deref() != Some("mise")
        || sel.scope.as_deref() != Some("global")
        || sel.id.as_deref() != Some(want.as_str())
    {
        return app::stop(&format!(
            "请用 --manager mise、--id {hint}、--scope global 指定全局安装。"
        ));
    }
    let (plan, ses) = match mise::open(None).and_then(|s| {
        let miss = || mise::MiseError::Text("没有 Claude Code 的全局声明。".into());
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
    let imp = "各配置范围共用这个版本。mise 可能下载、改锁文件或按其设置清理旧版本。";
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
            return Err("chezmoi 目标根或文件键已变化。未执行 pin".into());
        }
        Ok(())
    };
    let read = || {
        let found = ses.claude().map_err(|e| reason(&e))?;
        let same = |c: &ClaudeInstall| c.0 == plan.0.0 && c.1 == plan.0.1;
        let cur = found
            .filter(same)
            .ok_or_else(|| "原全局来源已无法定点".to_owned())?;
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
        let text = || writeln!(io::stdout(), "可收回本次差异 · {mo} · {nat}");
        operation::suggestion("下一步 · 可收回本次差异", None, &mo, &nat, text)?;
    }
    Ok(code)
}
fn clean_diff(p: &Path) -> Result<ObjectKey, String> {
    let dp = p.display();
    match chezmoi::strict_file_diff(p) {
        Ok((k, diff)) if diff.is_empty() => Ok(k),
        Ok(_) => Err(format!("定点 chezmoi diff 有差异 · {dp} · 未执行 pin。")),
        Err(e) => {
            let r = chezmoi::error_reason(&e);
            Err(format!(
                "无法取得空的定点 chezmoi diff · {dp} · {r} · 未执行 pin。"
            ))
        }
    }
}
pub(crate) fn description(f: &ClaudeInstall) -> String {
    let st = match &f.4 {
        Some(p) => format!("已安装 · 版本 {} · 程序 {}", f.3, p.path.display()),
        None => "只声明，尚未安装".into(),
    };
    let (k, req, cfg) = (&f.0, &f.2, f.1.display());
    format!(
        "Claude Code · {} · {} · {} · 请求 {req} · {st} · 全局配置 {cfg}",
        k.manager, k.id, k.scope
    )
}
pub(crate) fn print(facts: Option<&ClaudeInstall>) -> io::Result<()> {
    let line = facts.map_or_else(|| "Claude Code · 没有全局声明".into(), description);
    writeln!(io::stdout(), "{}", output::sanitize(&line, false))
}
pub(crate) fn reason(e: &mise::MiseError) -> String {
    match e {
        mise::MiseError::Text(m) => m.clone(),
        mise::MiseError::Native(o) => {
            format!(
                "mise 查询退出 {} · {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            )
        }
        mise::MiseError::NotFound => "找不到 mise".into(),
        mise::MiseError::Start(x) => x.to_string(),
    }
}
