#![cfg(test)]
use super::*;
use crate::{cli::Cli, test_support::TestResult};
use clap::Parser;
use std::{
    fs,
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Repo {
    _dir: tempfile::TempDir,
    git: Git,
    objects: PathBuf,
    ctx: Context,
    runner: Runner,
}

#[test]
fn repository_upgrade_target_uses_default_or_explicit_input_and_rejects_conflicts() -> TestResult {
    let target = Request::upgrade_target("owner/repo", None, |request| {
        assert_eq!(request.repository.key(), "owner/repo");
        assert!(matches!(request.reference, Reference::Head));
        ObjectId::parse(&"b".repeat(40))
    })?;
    assert_eq!(target.as_str(), "b".repeat(40));
    let tagged = Request::upgrade_target("source:owner/repo@v2.0.0", None, |request| {
        assert!(matches!(request.reference, Reference::Named(_)));
        ObjectId::parse(&"c".repeat(40))
    })?;
    assert_eq!(tagged.as_str(), "c".repeat(40));
    let explicit = Request::upgrade_target("owner/repo", Some(&"a".repeat(40)), |_| {
        Err(Error::attention(
            "unexpected_resolve",
            "explicit target must not resolve again",
        ))
    })?;
    assert_eq!(explicit.as_str(), "a".repeat(40));
    let conflict = Request::upgrade_target("owner/repo@v2.0.0", Some(&"a".repeat(40)), |_| {
        Err(Error::attention(
            "unexpected_resolve",
            "conflict must reject before resolution",
        ))
    })
    .err()
    .ok_or("target conflict")?;
    assert_eq!(conflict.code, "source_revision_selection");
    Ok(())
}

impl Repo {
    fn new(request: &Request) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir_in("/private/tmp")?;
        let git_dir = dir.path().join("git");
        let git = Git::create_bound(&git_dir, &request.repository)?;
        let objects = git_dir.join("objects.git");
        let home = dir.path().join("home");
        fs::create_dir(&home)?;
        let cli = Cli::try_parse_from([
            "mo",
            "--home",
            home.to_str().ok_or("fixture home")?,
            "skill",
        ])?;
        let ctx = Context::from_cli(&cli, &mut vec![])?;
        let node = home.join(".local/share/mise/installs/node/latest/bin/node");
        fs::create_dir_all(node.parent().ok_or("node directory")?)?;
        fs::copy("/usr/bin/true", &node)?;
        let package = home.join(".npm/_npx/fixture/node_modules/skills");
        let entry = package.join("bin/cli.mjs");
        fs::create_dir_all(entry.parent().ok_or("runner directory")?)?;
        fs::write(&entry, "// test")?;
        fs::write(
            package.join("package.json"),
            br#"{"name":"skills","version":"1.9.0","bin":{"skills":"./bin/cli.mjs"}}"#,
        )?;
        let runner = runner(&ctx)?;
        assert_eq!(runner.node, node);
        assert_eq!(runner.entry, entry);
        Ok(Self {
            _dir: dir,
            git,
            objects,
            ctx,
            runner,
        })
    }

    fn object(
        &self,
        cmd: &[&str],
        data: &str,
    ) -> std::result::Result<ObjectId, Box<dyn std::error::Error>> {
        let mut child = Command::new("/usr/bin/git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.ctx.home)
            .arg("--git-dir")
            .arg(&self.objects)
            .args(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("fixture stdin")?
            .write_all(data.as_bytes())?;
        let out = child.wait_with_output()?;
        assert!(out.status.success());
        Ok(ObjectId::parse(std::str::from_utf8(&out.stdout)?.trim())?)
    }

    fn blob(&self, data: &str) -> std::result::Result<ObjectId, Box<dyn std::error::Error>> {
        self.object(&["hash-object", "-w", "--stdin"], data)
    }

    fn tree(&self, data: &str) -> std::result::Result<ObjectId, Box<dyn std::error::Error>> {
        self.object(&["mktree"], data)
    }

    fn skill_tree(
        &self,
        name: &str,
        manual: bool,
    ) -> std::result::Result<ObjectId, Box<dyn std::error::Error>> {
        let blob = self.blob(&format!(
            "---\nname: {name}\ndisable-model-invocation: {manual}\n---\nBody\n"
        ))?;
        self.tree(&format!("100644 blob {}\tSKILL.md\n", blob.as_str()))
    }
}

#[test]
fn fixed_repository_tree_discovers_root_and_nested_skills_and_plugin_evidence() -> TestResult {
    let request = Request::parse("https://github.com/owner/repo@v2.0.0")?;
    let f = Repo::new(&request)?;
    let root_skill = f.blob("---\nname: root-example\n---\nBody\n")?;
    let member = f.skill_tree("nested-example", true)?;
    let empty = f.tree("")?;
    let folders = f.tree(&format!(
        "040000 tree {}\talpha\n040000 tree {}\tignored\n100644 blob {}\tREADME.md\n",
        member.as_str(),
        empty.as_str(),
        root_skill.as_str()
    ))?;
    let agents = f.tree(&format!("040000 tree {}\tskills\n", folders.as_str()))?;
    let market =
        f.blob(r#"{"name":"fixture-market","plugins":[{"name":"widget","source":"./"}]}"#)?;
    let widget = f.blob(r#"{"name":"widget","version":"2.0.0"}"#)?;
    let plugin = f.tree(&format!(
        "100644 blob {}\tmarketplace.json\n100644 blob {}\tplugin.json\n",
        market.as_str(),
        widget.as_str()
    ))?;
    let tree = f.tree(&format!(
        "100644 blob {}\tSKILL.md\n040000 tree {}\t.agents\n040000 tree {}\t.claude-plugin\n",
        root_skill.as_str(),
        agents.as_str(),
        plugin.as_str()
    ))?;
    let commit = ObjectId::parse(&"a".repeat(40))?;
    let recipes = request.skills_from_tree(&f.git, &tree, &commit, &f.runner)?;
    assert_eq!(recipes.len(), 2);
    assert_eq!(recipes[0].install_name, "root-example");
    assert_eq!(recipes[1].source.skill_directory, ".agents/skills/alpha");
    assert!(recipes[1].manual_only);
    assert!(
        recipes
            .iter()
            .all(|recipe| recipe.source.commit == commit.as_str()
                && recipe.source.tracking_ref.is_none())
    );
    let offer = request
        .claude_offer_from_tree(&f.git, &tree, &commit)?
        .ok_or("plugin offer")?;
    assert_eq!(offer.version, "2.0.0");
    let main = Request::parse("github.com/owner/repo")?;
    assert_eq!(main.tracking_ref.as_deref(), Some("HEAD"));
    assert!(Request::parse("https://example.org/owner/repo").is_err());
    Ok(())
}

#[test]
fn public_repository_empty_duplicate_and_oversized_catalogs_are_rejected() -> TestResult {
    use std::fmt::Write as _;
    let req = Request::parse("owner/repo")?;
    let f = Repo::new(&req)?;
    let empty = f.tree("")?;
    let commit = ObjectId::parse(&"a".repeat(40))?;
    assert!(
        req.claude_offer_from_tree(&f.git, &empty, &commit)?
            .is_none()
    );
    let select = |tree: &ObjectId| req.skills_from_tree(&f.git, tree, &commit, &f.runner);
    assert_eq!(
        select(&empty).err().ok_or("empty tree")?.code,
        "public_skill_members_unavailable"
    );

    let skill = f.skill_tree("same-name", false)?;
    let skills = f.tree(&format!(
        "040000 tree {}\tone\n040000 tree {}\ttwo\n",
        skill.as_str(),
        skill.as_str()
    ))?;
    let dupe = f.tree(&format!("040000 tree {}\tskills\n", skills.as_str()))?;
    assert_eq!(
        select(&dupe).err().ok_or("duplicate name")?.code,
        "public_skill_members_unavailable"
    );
    let mut rows = String::new();
    for n in 0..128 {
        writeln!(rows, "040000 tree {}\tmember-{n:03}", empty.as_str())?;
    }
    let skills = f.tree(&rows)?;
    let oversized = f.tree(&format!("040000 tree {}\tskills\n", skills.as_str()))?;
    assert_eq!(
        select(&oversized).err().ok_or("limit exceeded")?.code,
        "public_skill_member_limit"
    );
    fs::remove_file(f.runner.entry)?;
    assert!(runner(&f.ctx).is_err());
    Ok(())
}

#[test]
fn shared_skill_identity_requires_agreement_between_record_and_local_frontmatter() -> TestResult {
    let request = Request::parse("owner/repo")?;
    let f = Repo::new(&request)?;
    let target = disk::payload(&f.ctx, "fixture")?;
    fs::create_dir_all(&target)?;
    fs::write(
        target.join("SKILL.md"),
        b"---\nname: member\ndisable-model-invocation: true\n---\ntext\n",
    )?;
    let row = serde_json::json!({
        "source":"owner/repo", "sourceType":"github", "sourceUrl":"https://github.com/owner/repo.git",
        "commit":"a".repeat(40), "ref":"HEAD", "skillPath":"skills/member/SKILL.md",
        "skillFolderHash":"b".repeat(40), "skillName":"member"
    });
    let decode = |row: &Value| from_record(&f.ctx, "fixture", row, f.runner.clone());
    let valid = decode(&row)?;
    assert_eq!(valid.install_name, "fixture");
    assert_eq!(valid.source.member_name, "member");
    assert_eq!(valid.source.tracking_ref.as_deref(), Some("HEAD"));
    assert!(valid.manual_only);
    for (key, value) in [
        ("sourceType", serde_json::json!("directory")),
        (
            "sourceUrl",
            serde_json::json!("https://github.com/owner/other.git"),
        ),
        ("commit", serde_json::json!("not-a-commit")),
        ("skillPath", serde_json::json!("../../unverified")),
        ("skillFolderHash", serde_json::json!("g".repeat(40))),
        ("skillFolderHash", serde_json::json!("b".repeat(39))),
        ("skillName", serde_json::json!("different")),
    ] {
        let mut wrong = row.clone();
        wrong[key] = value;
        assert!(decode(&wrong).is_err(), "{key} must be checked");
    }
    fs::remove_file(target.join("SKILL.md"))?;
    assert!(decode(&row).is_err());
    assert!(!f.ctx.state.exists());
    Ok(())
}

#[test]
fn release_version_requires_a_matching_manifest_and_member() -> TestResult {
    let request = Request::parse("owner/repo")?;
    let f = Repo::new(&request)?;
    let member = f.skill_tree("demo", false)?;
    let explicit = f.blob("---\nname: independent\nmetadata:\n  version: '9.1.0'\n---\nBody\n")?;
    let explicit = f.tree(&format!("100644 blob {}\tSKILL.md\n", explicit.as_str()))?;
    let dir = f.tree(&format!(
        "040000 tree {}\tdemo\n040000 tree {}\tindependent\n",
        member.as_str(),
        explicit.as_str()
    ))?;
    let root_manifest = f.blob(r#"{"name":"bundle","version":"2.1.0"}"#)?;
    let source = |path: &str, name: &str| Source {
        repository: "owner/repo".into(),
        commit: "a".repeat(40),
        skill_directory: path.into(),
        member_name: name.into(),
        tracking_ref: None,
    };
    let shared = source("skills/demo", "demo");
    let independent = source("skills/independent", "independent");
    let outside = source("other/demo", "demo");
    let wrong = source("skills/demo", "other-name");
    let absent = source("skills/missing", "missing");
    for (manifest, packaged) in [
        (
            r#"{"name":"bundle","version":"2.1.0","skills":"./skills/"}"#,
            Some("2.1.0"),
        ),
        (
            r#"{"name":"unrelated","version":"2.1.0","skills":"./skills/"}"#,
            None,
        ),
        (
            r#"{"name":"bundle","version":"9.1.0","skills":"./skills/"}"#,
            None,
        ),
    ] {
        let manifest = f.blob(manifest)?;
        let cursor = f.tree(&format!("100644 blob {}\tplugin.json\n", manifest.as_str()))?;
        let root = f.tree(&format!(
            "100644 blob {}\tplugin.json\n040000 tree {}\t.cursor-plugin\n040000 tree {}\tskills\n040000 tree {}\tother\n",
            root_manifest.as_str(), cursor.as_str(), dir.as_str(), dir.as_str()
        ))?;
        let observed = member_versions_in_tree(
            &f.git,
            &root,
            &[&shared, &independent, &outside, &wrong, &absent],
        )?;
        assert_eq!(
            observed,
            [
                packaged.map(str::to_owned),
                Some("9.1.0".into()),
                None,
                None,
                None
            ]
        );
    }
    Ok(())
}

#[test]
fn unavailable_version_evidence_does_not_invent_release_versions() -> TestResult {
    let request = Request::parse("owner/repo")?;
    let f = Repo::new(&request)?;
    let empty = f.tree("")?;
    let source = Source {
        repository: request.repository.key().into(),
        commit: "a".repeat(40),
        skill_directory: "skills/missing".into(),
        member_name: "missing".into(),
        tracking_ref: None,
    };
    assert_eq!(member_versions_in_tree(&f.git, &empty, &[&source])?, [None]);
    assert!(member_versions("not a repository", &source.commit, &[&source]).is_err());
    assert!(member_versions(&source.repository, "not a SHA", &[&source]).is_err());
    Ok(())
}
