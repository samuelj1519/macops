use crate::{
    agent::native_plugins::valid_name,
    error::{Error, Result},
    policy::source_git::{ObjectId, Reference, Repository},
    source::source_git::Git,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const MARKET: &str = ".agents/plugins/marketplace.json";
const PLUGIN: &str = ".codex-plugin/plugin.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    pub repository: String,
    pub marketplace: String,
    pub plugin: String,
    pub declared_version: String,
    pub marketplace_commit: String,
    pub payload_commit: String,
    pub payload_ref: String,
    pub marketplace_sha256: String,
    pub plugin_manifest_sha256: String,
}

pub(crate) fn invalid() -> Error {
    Error::attention(
        "codex_install_source_unverified",
        "无法将 Codex 插件安装绑定到已核验提交",
    )
}

impl Offer {
    pub fn parse(value: &Value) -> Result<Self> {
        let offer: Self = serde_json::from_value(value.clone())?;
        offer.validate()?;
        Ok(offer)
    }

    pub fn validate(&self) -> Result<()> {
        Repository::parse(&self.repository)?;
        ObjectId::parse(&self.marketplace_commit)?;
        if self.marketplace_commit != self.payload_commit
            || !matches!(
                Reference::parse(Some(&self.payload_ref))?,
                Reference::Named(_)
            )
            || !valid_name(&self.payload_ref)
            || ![&self.marketplace, &self.plugin, &self.declared_version]
                .into_iter()
                .all(|value| valid_name(value))
            || ![&self.marketplace_sha256, &self.plugin_manifest_sha256]
                .into_iter()
                .all(|hash| crate::policy::config_local::valid_digest(hash))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn url(&self) -> Result<String> {
        Ok(Repository::parse(&self.repository)?.url())
    }

    pub fn native_id(&self) -> String {
        format!("{}@{}", self.plugin, self.marketplace)
    }
}

pub(crate) type Files = Vec<(String, bool, String)>;

pub(crate) fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn acquire(offer: &Offer, root: &Path) -> Result<(PathBuf, Files)> {
    acquire_using(offer, root, |git, repository, commit, branch| {
        git.fetch_full_mirror(repository, commit, branch)
            .map(|(tree, _)| tree)
    })
}

pub(crate) fn acquire_using(
    offer: &Offer,
    root: &Path,
    fetch: impl FnOnce(&Git, &Repository, &ObjectId, &str) -> Result<ObjectId>,
) -> Result<(PathBuf, Files)> {
    offer.validate()?;
    let git = Git::create(root)?;
    let tree = fetch(
        &git,
        &Repository::parse(&offer.repository)?,
        &ObjectId::parse(&offer.payload_commit)?,
        &offer.payload_ref,
    )?;
    Ok((
        root.join("objects.git"),
        verified_mirror_contents(&git, &tree, offer)?,
    ))
}

pub(crate) fn verified_mirror_contents(git: &Git, tree: &ObjectId, offer: &Offer) -> Result<Files> {
    with_verified_files(git, tree, |contents| verify_codex_contents(contents, offer))
}

fn verify_codex_contents(contents: &[VerifiedFile<'_>], offer: &Offer) -> Result<Files> {
    let select = |path: &str| {
        contents
            .iter()
            .find(|(name, _, _)| *name == path)
            .map(|(_, _, data)| *data)
    };
    let market = select(MARKET).ok_or_else(invalid)?;
    let plugin = select(PLUGIN).ok_or_else(invalid)?;
    if sha(market) != offer.marketplace_sha256 || sha(plugin) != offer.plugin_manifest_sha256 {
        return Err(invalid());
    }
    verify_manifests(offer, market, plugin)?;
    if let Some(bytes) = select("plugin.json") {
        let portable = crate::policy::json::parse(bytes)?;
        if portable["$schema"]
            .as_str()
            .is_some_and(|schema| schema.starts_with("https://agent-plugins.org/schemas/"))
        {
            return Err(invalid());
        }
    }
    let mut files: Files = contents
        .iter()
        .map(|(name, executable, data)| ((*name).into(), *executable, sha(data)))
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn verify_manifests(offer: &Offer, market: &[u8], plugin: &[u8]) -> Result<()> {
    let market = crate::policy::json::parse(market)?;
    let plugin = crate::policy::json::parse(plugin)?;
    let [member] = market["plugins"].as_array().ok_or_else(invalid)?.as_slice() else {
        return Err(invalid());
    };
    let source = &member["source"];
    let url = offer.url()?;
    if market["name"] != offer.marketplace
        || member["name"] != offer.plugin
        || source["source"] != "url"
        || source["ref"] != offer.payload_ref
        || !source["path"].is_null()
        || !source["sha"].is_null()
        || !(source["url"] == url || source["url"].as_str() == url.strip_suffix(".git"))
        || plugin["name"] != offer.plugin
        || plugin["version"] != offer.declared_version
    {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) use crate::source::git_files::VerifiedFile;

pub(crate) fn with_verified_files<T>(
    git: &Git,
    tree: &ObjectId,
    use_files: impl FnOnce(&[VerifiedFile<'_>]) -> Result<T>,
) -> Result<T> {
    crate::source::git_files::with_verified_files(git, tree, invalid, use_files)
}

#[cfg(test)]
#[path = "../../tests/unit/codex_install_source.rs"]
mod tests;
