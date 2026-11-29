use super::brew;
use crate::{
    catalog::updates, context, domain, error, operations, policy, policy::cli::attention,
    resolve_scoped, scoped_retry, skills::native_skills,
};
use serde_json::{Value, json};

pub(crate) fn object_action(
    cli: &crate::Execution<'_>,
    ctx: &context::Context,
    key: &str,
    action: domain::Action,
    version: Option<&str>,
) -> error::Result<Value> {
    for id in [Some(key), scoped_retry("app", key)].into_iter().flatten() {
        let request = brew::ObjectRequest {
            action,
            id: id.to_owned(),
            version: version.map(str::to_owned),
            doctor: false,
        };
        if let Some(value) = brew::route_object(ctx, &request, cli.dry_run, cli.yes, None)? {
            return Ok(value);
        }
        if action != domain::Action::Install
            && let Some(value) =
                native_skills::app_scoped(ctx, id, false, version, action, cli.dry_run, cli.yes)?
        {
            return Ok(value);
        }
    }
    let package = resolve_scoped(ctx, "app", key)?;
    operations::execute(
        ctx,
        operations::plan(ctx, &package, action, version, cli.dry_run)?,
        cli.dry_run,
        cli.yes,
    )
}

pub(crate) fn upgrade_all(
    cli: &crate::Execution<'_>,
    ctx: &context::Context,
    catalog: &domain::Catalog,
) -> error::Result<Value> {
    use domain::{Kind, Provider};
    let (explicit, candidates): (Vec<_>, Vec<_>) = catalog
        .packages
        .iter()
        .filter(|package| {
            matches!(package.kind, Kind::App | Kind::Cli | Kind::Runtime)
                && (matches!(package.provider, Provider::BrewFormula { .. })
                    || policy::operation::commands::available_query(&ctx.home, package).is_ok())
        })
        .partition(|package| package.exact_version_required);
    let (native, indexed): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|package| matches!(package.provider, Provider::BrewFormula { .. }));
    let explicit = explicit
        .into_iter()
        .map(|package| json!({"id":package.id,"status":"explicit_version_required"}));
    if cli.dry_run {
        let mut results = upgrade_rows(ctx, &indexed)?
            .into_iter()
            .map(|work| work.report)
            .collect::<Vec<_>>();
        results.extend(explicit);
        results.extend(
            native
                .iter()
                .map(|package| json!({"id":package.id,"status":"native_query_required"})),
        );
        return Ok(
            json!({"mode":"dry-run","results":results,"refresh":"not-run","persistentWrites":false}),
        );
    }
    let mut results = refresh_upgrade_sources(cli, ctx, &indexed, &native)?;
    let mut stopped = false;
    let mut unattempted = Vec::new();
    for work in &mut results {
        let Some(version) = work.target.as_deref() else {
            continue;
        };
        let id = &work.package.id;
        if stopped {
            unattempted.push(id.clone());
            continue;
        }
        let outcome = if matches!(work.package.provider, Provider::BrewFormula { .. }) {
            upgrade_brew(ctx, work.package, version, cli.yes)
        } else {
            upgrade_indexed(cli, ctx, work.package, version)
        };
        let row = &mut work.report;
        match outcome {
            Ok(value) => {
                let incomplete = attention(cli.command, &value);
                *row = json!({"id":id,"status":if incomplete {"unknown"} else {"upgraded"},"operation":value});
                stopped = incomplete;
            }
            Err(error) => {
                stopped = true;
                *row = json!({"id":id,"status":"unknown","error":error});
            }
        }
    }
    let mut results = results
        .into_iter()
        .map(|work| work.report)
        .collect::<Vec<_>>();
    results.extend(explicit);
    if unattempted.is_empty() {
        Ok(json!({"results":results}))
    } else {
        Ok(json!({"results":results,"unattempted":unattempted}))
    }
}

fn upgrade_brew(
    ctx: &context::Context,
    package: &domain::Package,
    version: &str,
    yes: bool,
) -> error::Result<Value> {
    let request = brew::ObjectRequest {
        action: domain::Action::Upgrade,
        id: package.id.clone(),
        version: None,
        doctor: false,
    };
    match brew::route(ctx, &request, false, yes, None, Some((package, version)))? {
        Some(brew::ObjectResult::Report(report)) => Ok(report),
        _ => Err(error::Error::attention(
            "plan_stale",
            "Homebrew 计划已不可用，请重新检查",
        )),
    }
}

fn upgrade_indexed(
    cli: &crate::Execution<'_>,
    ctx: &context::Context,
    package: &domain::Package,
    version: &str,
) -> error::Result<Value> {
    let explicit = (!matches!(package.provider, domain::Provider::Brew { .. })).then_some(version);
    let plan = operations::plan(ctx, package, domain::Action::Upgrade, explicit, false)?;
    if plan.target.as_deref() != Some(version) {
        return Err(error::Error::attention(
            "plan_stale",
            "查询到的版本已改变，请重新检查",
        ));
    }
    operations::execute(ctx, plan, false, cli.yes)
}

struct UpgradeWork<'a> {
    package: &'a domain::Package,
    target: Option<String>,
    report: Value,
}

fn upgrade_rows<'a>(
    ctx: &context::Context,
    packages: &[&'a domain::Package],
) -> error::Result<Vec<UpgradeWork<'a>>> {
    use domain::Observation;
    Ok(updates::version_facts(ctx, packages)?
        .into_iter()
        .zip(packages.iter().copied())
        .map(|(facts, package)| {
            let mut row = crate::policy::catalog::cache::outdated_report(
                &facts.id,
                &facts.installed,
                facts.available.as_deref(),
                facts.queried_at,
            );
            let target = match facts.installed.version() {
                _ if matches!(facts.installed, Observation::Missing { .. }) => {
                    row["status"] = json!("not_installed");
                    None
                }
                None => {
                    row["status"] = json!("unknown");
                    None
                }
                Some(version) => facts.available.filter(|target| target != version),
            };
            UpgradeWork {
                package,
                target,
                report: row,
            }
        })
        .collect())
}

fn refresh_upgrade_sources<'a>(
    cli: &crate::Execution<'_>,
    ctx: &context::Context,
    indexed: &[&'a domain::Package],
    native: &[&'a domain::Package],
) -> error::Result<Vec<UpgradeWork<'a>>> {
    let mut rows = if indexed.is_empty() {
        vec![]
    } else {
        let refreshed = updates::refresh(ctx, indexed)?;
        let mut rows = upgrade_rows(ctx, indexed)?;
        for (work, refresh) in rows.iter_mut().zip(refreshed.versions) {
            if let Err(error) = refresh {
                work.target = None;
                work.report["status"] = json!("unknown");
                work.report["error"] = json!(error);
            }
        }
        rows
    };
    for package in native {
        let request = brew::ObjectRequest {
            action: domain::Action::Update,
            id: package.id.clone(),
            version: None,
            doctor: false,
        };
        let (row, target) = match brew::route(ctx, &request, false, cli.yes, None, None) {
            Ok(Some(brew::ObjectResult::Refreshed {
                observed,
                available,
                ..
            })) => {
                let status = if matches!(*observed, domain::Observation::BrewMissing { .. }) {
                    "not_installed"
                } else if observed.version() == Some(available.as_str()) {
                    "current"
                } else {
                    "different"
                };
                let target = observed
                    .version()
                    .filter(|version| *version != available)
                    .map(|_| available.clone());
                (
                    json!({"id":package.id,"status":status,"available":available,"installed":observed}),
                    target,
                )
            }
            Ok(Some(brew::ObjectResult::Report(_)) | None) => {
                (json!({"id":package.id,"status":"unknown"}), None)
            }
            Err(error) if error.code == "cancelled" => return Err(error),
            Err(error) => (
                json!({"id":package.id,"status":"unknown","error":error}),
                None,
            ),
        };
        rows.push(UpgradeWork {
            package,
            target,
            report: row,
        });
    }
    Ok(rows)
}
