#![cfg(test)]
use super::*;
use crate::{cli::Cli, test_support::TestResult};
use clap::Parser;
use std::fs;

fn fixture() -> std::result::Result<(tempfile::TempDir, Context), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir_in("/private/tmp")?;
    let home = tmp.path().join("home");
    fs::create_dir_all(home.join(".claude-mi"))?;
    fs::create_dir_all(home.join(".claude-glm"))?;
    let cli = Cli::try_parse_from([
        "mo",
        "--home",
        home.to_str().ok_or("fixture home")?,
        "skill",
    ])?;
    let ctx = Context::from_cli(&cli, &mut vec![])?;
    Ok((tmp, ctx))
}

fn offer() -> Result<plugin_install::Offer> {
    offer_at(&ObjectId::parse(&"a".repeat(40))?)
}

fn offer_at(commit: &ObjectId) -> Result<plugin_install::Offer> {
    let candidate = crate::agent::claude_install_source::Offer::identify(
        "owner/repo",
        commit,
        br#"{"name":"fixture","plugins":[{"name":"widget","source":"./"}]}"#,
        br#"{"name":"widget","version":"2.0.0"}"#,
    )?;
    Ok(plugin_install::Offer::Claude(
        Box::new(candidate),
        "/fixture/claude".into(),
    ))
}

#[test]
fn physical_install_is_executed_once_and_unknown_stops_only_unattempted_writes() -> TestResult {
    let (_tmp, ctx) = fixture()?;
    let profiles = resource_agents::profile_roots_matching(&ctx, |client, _| client == "claude")?;
    let agents = agents(&profiles);
    assert_eq!(agents.len(), 2);
    let options = SkillAgents::default();
    let request = Request::for_target("owner/repo", Operation::Install, &options);
    let candidates = [offer()?];
    for pending in [false, true] {
        let sites = [0, 0, 1]
            .into_iter()
            .map(|index| {
                classify(
                    &ctx,
                    &request,
                    &agents[index],
                    &candidates,
                    &[],
                    Some("owner/repo"),
                )
            })
            .collect::<Vec<_>>();
        assert!(sites.iter().all(|site| site.status == "planned"));
        let preview = preview(&ctx, &request, &sites, &candidates, &agents, None);
        assert_eq!(preview[0]["targetVersion"], "2.0.0");
        let mut called = Vec::new();
        let result = perform_with(&ctx, &request, sites, &candidates, preview, |work| {
            let Work::Install(_, target) = work else {
                return Err(selector_error());
            };
            called.push(target.directory.canonical.clone());
            if called.len() == 1 {
                return Ok(if pending {
                    json!({"continuationRequired":true})
                } else {
                    json!({"journal":{"phase":"failed","message":"fixture rejected plugin"}})
                });
            }
            Ok(json!({"journal":{"phase":"succeeded"}}))
        })?;
        let rows = result["results"].as_array().ok_or("batch results")?;
        let first = if pending { "unknown" } else { "failed" };
        assert_eq!(rows[0]["status"], first);
        assert_eq!(rows[1]["status"], first);
        assert_eq!(rows[0]["reason"], rows[1]["reason"]);
        if pending {
            assert_eq!(rows[2]["status"], "unattempted");
            assert_eq!(called, [agents[0].path.to_path_buf()]);
        } else {
            assert_eq!(rows[2]["status"], "changed");
            assert_eq!(
                called,
                [agents[0].path.to_path_buf(), agents[1].path.to_path_buf()]
            );
        }
        assert_eq!(result["incomplete"], true);
    }
    Ok(())
}

#[test]
fn batch_results_distinguish_local_failure_from_original_pending_operation() -> TestResult {
    let (_tmp, ctx) = fixture()?;
    for (value, expected) in [
        (json!({"skipped":true}), "blocked"),
        (
            json!({"skipped":true,"message":"existing plugin"}),
            "blocked",
        ),
        (json!({"incomplete":true}), "failed"),
        (json!({"journal":{"phase":"failed"}}), "failed"),
        (json!({"status":"current"}), "current"),
    ] {
        assert_eq!(result_status(&ctx, Ok(value))?.0, expected);
    }
    let rejected = || Error::attention("fixture", "native read failed");
    assert_eq!(result_status(&ctx, Err(rejected()))?.0, "failed");

    let mut journal = crate::test_support::journal()?;
    journal.state.clone_from(&ctx.state);
    journal.home.clone_from(&ctx.home);
    journal.scope.clone_from(&ctx.scope);
    journal.scope_sha256 = crate::domain::fingerprint(&ctx.scope)?;
    journal.settings.clone_from(&ctx.settings);
    journal.cache.clone_from(&ctx.cache);
    let store = crate::operations::store::Store::lock(&ctx)?;
    store.save(&journal)?;
    assert_eq!(result_status(&ctx, Err(rejected()))?.0, "unknown");
    assert_eq!(
        result_status(&ctx, Ok(json!({"incomplete":true})))?.0,
        "unknown"
    );
    Ok(())
}

#[test]
fn plugin_catalog_keeps_only_verified_target_commit_and_uses_exact_fallback() -> TestResult {
    let (_temp, ctx) = fixture()?;
    let profiles = resource_agents::profile_roots_matching(&ctx, |client, _| client == "claude")?;
    let agents = agents(&profiles);
    let names = SkillAgents::default();
    let mut request = Request::for_target("owner/repo", Operation::Install, &names);
    let sources = PluginSources {
        initial: |_, source| {
            assert_eq!(source, "owner/repo");
            Ok(vec![offer()?])
        },
        resolve: |repo| {
            assert_eq!(repo.repository.key(), "owner/repo");
            ObjectId::parse(&"b".repeat(40))
        },
        claude_at: |_, repo, commit| {
            assert_eq!(repo.repository.key(), "owner/repo");
            assert_eq!(commit.as_str(), "b".repeat(40));
            Ok(Some(offer_at(commit)?))
        },
    };
    let repo = public_skill::Request::parse(request.name)?;
    let first = verified_offers(&ctx, &request, Some(&repo), &agents, &[0], &[], &sources)?.offers;
    assert_eq!(first[0].plugin_info()?.3, "a".repeat(40));

    request.name = "owner/repo@v2.0.0";
    let pinned = public_skill::Request::parse(request.name)?;
    let tagged =
        verified_offers(&ctx, &request, Some(&pinned), &agents, &[0], &[], &sources)?.offers;
    assert_eq!(tagged.len(), 1);
    assert_eq!(tagged[0].plugin_info()?.3, "b".repeat(40));
    let a = "a".repeat(40);
    request.revision = Some(a.as_str());
    assert!(verified_offers(&ctx, &request, Some(&pinned), &agents, &[0], &[], &sources).is_err());

    request.name = "owner/repo";
    let exact = verified_offers(&ctx, &request, Some(&repo), &agents, &[0], &[], &sources)?.offers;
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].plugin_info()?.3, a);
    request.kind = Operation::Upgrade;
    let no_install =
        verified_offers(&ctx, &request, Some(&repo), &agents, &[0], &[], &sources)?.offers;
    assert_eq!(no_install.len(), 0);
    assert!(!ctx.state.exists());
    Ok(())
}

fn observed_claude_plugin(profile: &Path) -> TestResult {
    let path = profile.join("plugins/cache/fixture/widget/1.0.0");
    let manifest = path.join(".claude-plugin");
    fs::create_dir_all(&manifest)?;
    fs::write(
        manifest.join("plugin.json"),
        br#"{"name":"widget","version":"1.0.0"}"#,
    )?;
    fs::write(
        profile.join("settings.json"),
        br#"{"enabledPlugins":{"widget@fixture":true}}"#,
    )?;
    fs::write(
        profile.join("plugins/installed_plugins.json"),
        serde_json::to_vec(&json!({
            "version":2,"plugins":{"widget@fixture":[{"scope":"user","version":"1.0.0","installPath":path}]}
        }))?,
    )?;
    Ok(())
}

#[test]
fn repository_upgrade_catalog_resolves_a_new_target_without_an_explicit_revision() -> TestResult {
    let (_temp, ctx) = fixture()?;
    observed_claude_plugin(&ctx.home.join(".claude-mi"))?;
    observed_claude_plugin(&ctx.home.join(".claude-glm"))?;
    let profiles = resource_agents::profile_roots_matching(&ctx, |client, _| client == "claude")?;
    let agents = agents(&profiles);
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let names = SkillAgents::default();
    let request = Request::for_target("owner/repo", Operation::Upgrade, &names);
    let repo = public_skill::Request::parse(request.name)?;
    let sources = PluginSources {
        initial: |_, _| Ok(vec![offer()?]),
        resolve: |_| ObjectId::parse(&"b".repeat(40)),
        claude_at: |_, _, commit| Ok(Some(offer_at(commit)?)),
    };
    let plan = verified_offers(&ctx, &request, Some(&repo), &agents, &[0], &local, &sources)?;
    assert_eq!(
        plan.target.as_ref().map(ObjectId::as_str),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    let offers = plan.offers;
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].plugin_info()?.3, "b".repeat(40));
    assert!(!ctx.state.exists());
    Ok(())
}

fn shared_repository_fixture(ctx: &Context) -> TestResult {
    let root = ctx.home.join(".agents/skills");
    let mut records = serde_json::Map::new();
    for (name, revision, version) in [("demo", "a", "1.0.0"), ("helper", "b", "2.0.0")] {
        let path = root.join(name);
        fs::create_dir_all(&path)?;
        fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\nmetadata:\n  version: '{version}'\n---\nbody\n"),
        )?;
        records.insert(
            name.into(),
            json!({"source":"owner/repo","sourceType":"github",
            "sourceUrl":"https://github.com/owner/repo","commit":revision.repeat(40),
            "ref":revision.repeat(40),"skillPath":format!("skills/{name}/SKILL.md"),
            "skillFolderHash":"a".repeat(40),"installMode":"copy",
            "installedAt":"2026-11-20T00:00:00.000Z","updatedAt":"2026-11-20T00:00:00.000Z"}),
        );
    }
    fs::write(
        ctx.home.join(".agents/.skill-lock.json"),
        serde_json::to_vec(&json!({"version":3,"skills":records}))?,
    )?;
    let node = ctx
        .home
        .join(".local/share/mise/installs/node/latest/bin/node");
    fs::create_dir_all(node.parent().ok_or("node parent")?)?;
    fs::copy("/usr/bin/true", node)?;
    let runner = ctx.home.join(".npm/_npx/fixture/node_modules/skills");
    fs::create_dir_all(runner.join("bin"))?;
    fs::write(runner.join("bin/cli.mjs"), "// Synthetic plan fixture")?;
    fs::write(
        runner.join("package.json"),
        br#"{"name":"skills","version":"1.9.0","bin":{"skills":"./bin/cli.mjs"}}"#,
    )?;
    fs::create_dir(ctx.home.join(".codex"))?;
    fs::create_dir(ctx.home.join(".cursor"))?;
    Ok(())
}

#[test]
fn repository_upgrade_freezes_one_default_target_for_plugins_and_shared_members() -> TestResult {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static RESOLUTIONS: AtomicUsize = AtomicUsize::new(0);
    RESOLUTIONS.store(0, Ordering::SeqCst);
    let (_temp, ctx) = fixture()?;
    shared_repository_fixture(&ctx)?;
    observed_claude_plugin(&ctx.home.join(".claude-mi"))?;
    observed_claude_plugin(&ctx.home.join(".claude-glm"))?;
    let profiles = supported_profiles(&ctx)?;
    let agents = agents(&profiles);
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let names = SkillAgents {
        shared: true,
        ..SkillAgents::default()
    };
    let request = Request::for_target("owner/repo", Operation::Upgrade, &names);
    let repo = public_skill::Request::parse(request.name)?;
    let sources = PluginSources {
        initial: |_, _| Ok(vec![offer()?]),
        resolve: |_| {
            let calls = RESOLUTIONS.fetch_add(1, Ordering::SeqCst);
            ObjectId::parse(&if calls == 0 { "b" } else { "c" }.repeat(40))
        },
        claude_at: |_, _, commit| Ok(Some(offer_at(commit)?)),
    };
    let picked = (0..agents.len()).collect::<Vec<_>>();
    let plan = verified_offers(
        &ctx,
        &request,
        Some(&repo),
        &agents,
        &picked,
        &local,
        &sources,
    )?;
    let frozen = plan.request(request, Some(repo.repository.key()));
    assert_eq!(RESOLUTIONS.load(Ordering::SeqCst), 1);
    assert_eq!(plan.offers.len(), 1);
    assert_eq!(plan.offers[0].plugin_info()?.3, "b".repeat(40));
    assert_eq!(
        frozen.revision,
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    for _ in 0..2 {
        let shared = native_skills::plan_shared(&ctx, frozen.name, frozen.kind, frozen.revision)?;
        let summary = shared.preview().ok_or("shared maintenance")?;
        assert_eq!(summary.target_revision.as_deref(), frozen.revision);
        assert_eq!(summary.current_revision, None);
        assert_eq!(summary.current_version, None);
        assert!(summary.changes);
        assert_eq!(summary.commands.len(), 1);
        let command = &summary.commands[0];
        assert!(command.args.iter().any(|arg| arg.contains(&"b".repeat(40))));
        assert!(command.args.iter().any(|arg| arg == "demo"));
        assert!(!command.args.iter().any(|arg| arg == "helper"));
    }
    assert_eq!(RESOLUTIONS.load(Ordering::SeqCst), 1);
    assert!(!ctx.state.exists());
    Ok(())
}

#[test]
fn shared_version_columns_show_verified_revisions_when_metadata_is_missing() {
    let rows = [
        json!({"agent":"codex","status":"planned","directory":"/fixture/shared",
        "currentVersion":null,"targetVersion":null,
        "currentRevision":"a".repeat(40),"targetRevision":"b".repeat(40)}),
    ];
    let text = batch_text(&rows, 140, true);
    assert!(text.contains("提交 aaaaaaa"), "{text}");
    assert!(text.contains("提交 bbbbbbb"), "{text}");
    let result = batch_text(&rows, 140, false);
    assert!(result.contains("当前版本"), "{result}");
    assert!(result.contains("提交 aaaaaaa"), "{result}");
    let unknown = batch_text(
        &[json!({"agent":"cursor-agent","status":"blocked"})],
        140,
        true,
    );
    assert!(unknown.contains("未知"), "{unknown}");
}

#[test]
fn source_switch_requires_authorization_and_reuses_one_failed_source_check_for_all_selected_sites()
-> TestResult {
    let (_temp, ctx) = fixture()?;
    observed_claude_plugin(&ctx.home.join(".claude-mi"))?;
    observed_claude_plugin(&ctx.home.join(".claude-glm"))?;
    let profiles = resource_agents::profile_roots_matching(&ctx, |client, _| client == "claude")?;
    let agents = agents(&profiles);
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let names = SkillAgents::default();
    let request = Request {
        switch_source: true,
        ..Request::for_target("owner/repo", Operation::Upgrade, &names)
    };
    let offers = [offer()?];
    for allow_change in [false, true] {
        let mut sites = agents
            .iter()
            .map(|agent| classify(&ctx, &request, agent, &offers, &local, Some("owner/repo")))
            .collect::<Vec<_>>();
        let mut reads = 0;
        plan_source_switches(
            &ctx,
            &request,
            &mut sites,
            &offers,
            &local,
            SwitchRequest {
                repository: "owner/repo",
                allow_change,
            },
            |_, _| {
                reads += 1;
                Err(Error::attention("fixture", "固定来源不可核验"))
            },
        );
        assert_eq!(reads, usize::from(allow_change));
        assert!(
            sites
                .iter()
                .all(|site| site.status == "blocked" && site.work.is_none())
        );
        if allow_change {
            assert!(sites.iter().all(|site| site.reason == "固定来源不可核验"));
        }
    }
    assert!(!ctx.state.exists());
    Ok(())
}

#[test]
fn selected_plugin_plans_are_blocked_if_configuration_roots_overlap() -> TestResult {
    let (_temp, ctx) = fixture()?;
    let profiles = resource_agents::profile_roots_matching(&ctx, |client, _| client == "claude")?;
    let mut agents = agents(&profiles);
    let nested = agents[0].path.join("another-config");
    agents[1].path = &nested;
    let installed = [offer()?];
    let names = SkillAgents::default();
    let request = Request::for_target("owner/repo", Operation::Install, &names);
    let mut sites = agents
        .iter()
        .map(|agent| classify(&ctx, &request, agent, &installed, &[], Some("owner/repo")))
        .collect::<Vec<_>>();
    assert!(sites.iter().all(|site| site.work.is_some()));
    check_target_scope(&mut sites, &agents, true);
    assert!(sites.iter().all(|site| site.status == "blocked"
        && site.work.is_none()
        && site.reason.contains("目录重叠")));
    assert!(!ctx.state.exists());
    Ok(())
}

#[test]
fn published_claude_at_target_keeps_both_revisions_without_switching_market() -> TestResult {
    let (_temp, ctx, offer, binary) = crate::test_support::PluginTargetFixture::published_claude()?;
    let id = offer.native_id();
    let version = offer.version.clone();
    let commit = offer.commit.clone();
    let profiles = supported_profiles(&ctx)?;
    let agents = agents(&profiles);
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let name = SkillAgents::default();
    let request = Request::for_target(&id, Operation::Upgrade, &name);
    let offers = [plugin_install::Offer::Claude(Box::new(offer), binary)];
    let sites = agents
        .iter()
        .map(|agent| classify(&ctx, &request, agent, &offers, &local, None))
        .collect::<Vec<_>>();
    let rows = preview(&ctx, &request, &sites, &offers, &agents, None);
    let row = rows
        .iter()
        .find(|row| row["status"] == "current")
        .ok_or_else(|| format!("installed plugin should be current: {rows:?}"))?;
    assert_eq!(row["currentVersion"], version);
    assert_eq!(row["targetVersion"], version);
    assert_eq!(row["currentRevision"], commit);
    assert_eq!(row["targetRevision"], commit);
    Ok(())
}

#[test]
fn verified_source_switch_previews_new_version_and_skips_already_verified_target() -> TestResult {
    for installed in [false, true] {
        let (_temp, ctx, offer, basis) =
            crate::test_support::PluginTargetFixture::planned_switch(installed)?;
        let roots = supported_profiles(&ctx)?;
        let agents = agents(&roots);
        let (local, _) =
            crate::capability::resource_capabilities::collect_observed(&ctx, &roots, None, false)?;
        let target = "owner/repo";
        let names = SkillAgents::default();
        let request = Request {
            switch_source: true,
            ..Request::for_target(target, Operation::Upgrade, &names)
        };
        let offers = [plugin_install::Offer::Claude(
            Box::new(offer),
            "/fixture/native".into(),
        )];
        let mut sites = agents
            .iter()
            .map(|agent| classify(&ctx, &request, agent, &offers, &local, Some(target)))
            .collect::<Vec<_>>();
        let mut prepared = Some(basis);
        plan_source_switches(
            &ctx,
            &request,
            &mut sites,
            &offers,
            &local,
            SwitchRequest {
                repository: target,
                allow_change: true,
            },
            |_, _| prepared.take().ok_or_else(selector_error),
        );
        let mut rows = preview(&ctx, &request, &sites, &offers, &agents, None);
        if installed {
            assert_eq!(rows[0]["status"], "current");
            assert!(sites[0].work.is_none());
            assert_eq!(rows[0]["targetVersion"], "2.0.0");
            assert_eq!(rows[0]["targetVersion"], rows[0]["currentVersion"]);
            assert!(rows[0]["currentRevision"].is_string());
            assert_eq!(rows[0]["targetRevision"], rows[0]["currentRevision"]);
            let report = perform_with(&ctx, &request, sites, &offers, rows, |_| {
                Err(Error::new(
                    "unexpected_write",
                    "current plugin must not execute",
                ))
            })?;
            assert_eq!(report["results"][0]["status"], "current");
        } else {
            assert_eq!(rows[0]["status"], "planned");
            assert_eq!(rows[0]["targetVersion"], "2.0.0");
            assert!(
                rows[0]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("换源并升级")
            );
            assert!(matches!(sites[0].work, Some(Work::Switch(_))));
            review_source_changes(&mut sites, &mut rows, |plan| {
                let (summary, commands) = plan.confirmation();
                assert!(summary.contains("目标版本 2.0.0"));
                assert!(commands[0].contains("plugin marketplace add"));
                assert!(commands[1].contains("plugin update"));
                Ok(true)
            })?;
            assert_eq!(rows[0]["status"], "planned");
            review_source_changes(&mut sites, &mut rows, |_| Ok(false))?;
            assert_eq!(rows[0]["status"], "skipped");
            assert_eq!(rows[0]["targetVersion"], "2.0.0");
            let result = perform_with(&ctx, &request, sites, &offers, rows, |_| {
                panic!("refused source change must not run Native")
            })?;
            assert_eq!(result["incomplete"], false);
        }
        assert!(prepared.is_none());
        assert!(!ctx.state.exists());
    }
    Ok(())
}

#[test]
fn inventory_offers_match_only_the_selected_market_plugin_and_repository() -> TestResult {
    use crate::{domain::resource::Origin, policy::source_git::Repository};
    let (_temp, ctx) = fixture()?;
    let origin = Origin {
        repository: Some(Repository::parse("owner/repo")?),
        manager: "claude-plugin".into(),
        label: None,
        record: ctx.home.join(".claude/plugins/installed_plugins.json"),
        native_key: "widget@fixture".into(),
    };
    let mut foreign = offer()?;
    let plugin_install::Offer::Claude(remote, _) = &mut foreign else {
        return Err("fixture offer".into());
    };
    remote.repository = "other/repo".into();
    let (repo, found) = inventory_plugin_offers(&ctx, &origin, "widget@fixture", |_, queried| {
        assert_eq!(queried, "owner/repo");
        Ok(vec![foreign, offer()?])
    })?;
    assert_eq!(repo.as_ref().map(Repository::key), Some("owner/repo"));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].plugin_info()?.0, "widget@fixture");
    let (repo, found) =
        inventory_plugin_offers(&ctx, &origin, "else@fixture", |_, _| Ok(vec![offer()?]))?;
    assert!(repo.is_none() && found.is_empty());
    assert!(!ctx.state.exists());
    Ok(())
}

#[test]
fn inventory_market_upgrade_can_be_skipped_in_the_actual_terminal_picker() -> TestResult {
    const CHILD: &str = "MACOPS_PORTFOLIO_SKIP_TEST";
    if std::env::var_os(CHILD).is_none() {
        let exe = std::env::current_exe()?;
        let output = std::process::Command::new("/usr/bin/python3")
            .args(["-I", "-S", "-c", include_str!("../cli/browser_pty.py"), "portfolio-source-skip", "unused", "160", "0"])
            .arg(exe)
            .args(["--exact", "skills::portfolio::tests::inventory_market_upgrade_can_be_skipped_in_the_actual_terminal_picker", "--nocapture"])
            .env(CHILD, "1")
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }

    let (_temp, ctx, offer, basis) =
        crate::test_support::PluginTargetFixture::planned_switch(false)?;
    let profile = ctx.home.join(".claude");
    let market = &offer.marketplace;
    let registry = profile.join("plugins/known_marketplaces.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&registry)?)?;
    let old_checkout = std::path::PathBuf::from(
        book[market]["installLocation"]
            .as_str()
            .ok_or("old location")?,
    );
    let slot = profile.join("plugins/marketplaces").join(market);
    fs::create_dir_all(slot.parent().ok_or("market parent")?)?;
    fs::rename(old_checkout, &slot)?;
    fs::create_dir(slot.join(".git"))?;
    let old = "b".repeat(40);
    fs::write(slot.join(".git/HEAD"), &old)?;
    let pinned = json!({"source":"github","repo":offer.repository,"ref":old});
    book[market]["source"] = pinned.clone();
    book[market]["installLocation"] = json!(slot);
    fs::write(registry, serde_json::to_vec(&book)?)?;
    let settings = profile.join("settings.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&settings)?)?;
    config["extraKnownMarketplaces"][market]["source"] = pinned;
    let before = serde_json::to_vec(&config)?;
    fs::write(&settings, &before)?;

    let profiles = supported_profiles(&ctx)?;
    let (installed, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let native_id = offer.native_id();
    let selected = installed.iter().find(|item| matches!(&item.data, Data::Capability { native_id: id, origin, .. } if *id == native_id && origin.manager == "claude-plugin")).ok_or("selected plugin")?;
    let mut basis = Some(basis);
    let report = maintain_inventory_using(
        &ctx,
        &selected.id,
        Operation::Upgrade,
        |_, repository| {
            assert_eq!(repository, offer.repository);
            Ok(vec![plugin_install::Offer::Claude(
                Box::new(offer.clone()),
                "/fixture/native".into(),
            )])
        },
        |_, _| basis.take().ok_or_else(selector_error),
    )?;
    assert!(basis.is_none());
    assert_eq!(report["results"][0]["status"], "skipped");
    assert_eq!(report["incomplete"], false);
    assert_eq!(fs::read(&settings)?, before);
    assert!(!ctx.state.exists());
    Ok(())
}

#[test]
fn batch_text_shows_same_release_version_and_distinct_commit_ids() {
    let row = json!({
        "agent": "codex", "status": "planned", "directory": "/fixture",
        "currentVersion": "2.1.0", "targetVersion": "2.1.0",
        "currentRevision": "a".repeat(40), "targetRevision": "b".repeat(40),
    });
    let text = batch_text(&[row], 100, true);
    assert!(text.contains("2.1.0 · aaaaaaa"), "{text}");
    assert!(text.contains("2.1.0 · bbbbbbb"), "{text}");
}

#[test]
fn install_request_for_a_verified_claude_plugin_reports_current_without_a_writer() -> TestResult {
    let (_temp, ctx, offer, binary) = crate::test_support::PluginTargetFixture::published_claude()?;
    let id = offer.native_id();
    let commit = offer.commit.clone();
    let version = offer.version.clone();
    let profiles = supported_profiles(&ctx)?;
    let agents = agents(&profiles);
    let profile = ctx.home.join(".claude-glm");
    let registry = profile.join("plugins/installed_plugins.json");
    let mut entries: Value = serde_json::from_slice(&fs::read(&registry)?)?;
    entries["plugins"][&id][0]["gitCommitSha"] = json!(commit);
    fs::write(&registry, serde_json::to_vec(&entries)?)?;
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(&ctx, &profiles, None, false)?;
    let names = SkillAgents::default();
    let request = Request::for_target(&id, Operation::Install, &names);
    let offers = [plugin_install::Offer::Claude(Box::new(offer), binary)];
    let sites = agents
        .iter()
        .map(|agent| classify(&ctx, &request, agent, &offers, &local, None))
        .collect::<Vec<_>>();
    let rows = preview(&ctx, &request, &sites, &offers, &agents, None);
    let row = rows
        .iter()
        .find(|row| row["agent"] == "claude-glm")
        .ok_or("profile")?;
    assert_eq!(row["status"], "current");
    assert_eq!(row["currentVersion"], version);
    assert_eq!(row["targetVersion"], version);
    assert_eq!(row["currentRevision"], commit);
    assert_eq!(row["targetRevision"], commit);
    let before = fs::read(&registry)?;
    let report = perform_with(&ctx, &request, sites, &offers, rows, |_| {
        Err(Error::new("unexpected_writer", "already installed"))
    })?;
    assert_eq!(report["incomplete"], false);
    assert_eq!(fs::read(registry)?, before);
    Ok(())
}
