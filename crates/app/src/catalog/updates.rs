use crate::{
    catalog::index_store::{BOOK_FILE, Book, Namespace, Registry},
    context::Context,
    domain::{Observation, Package},
    error::{Error, Result},
    operations::store::{self, Store},
};
use serde_json::{Value, json};

pub use crate::domain::Index;

pub fn latest(ctx: &Context, package: &Package) -> Result<String> {
    let spec = crate::operations::providers::resolve(
        crate::policy::operation::commands::available_query(&ctx.home, package)?,
    )?;
    let out = crate::operations::command::query(&ctx.scope, &spec)?;
    crate::policy::operation::parsers::available(package, &out)
}

pub fn load(ctx: &Context) -> Result<(Index, Option<Book>)> {
    let registry = Registry::load(ctx)?;
    let Some(namespace) = Namespace::open(ctx, false, &registry)? else {
        return Ok((Index::empty(), None));
    };
    namespace.assert_current(ctx, &registry)?;
    crate::policy::catalog::cache::registered_scope(&registry, &namespace.key, &ctx.cache)?;
    let book = registry.book(&namespace.path, &namespace.identity, &namespace.key);
    let index = if let Some(ref hash) = book.current {
        namespace.read_blob::<Index>(hash)?
    } else {
        Index::empty()
    };
    index.validate()?;
    Ok((index, Some(book)))
}

pub fn read(ctx: &Context) -> Result<Index> {
    Ok(load(ctx)?.0)
}

pub fn update(ctx: &Context, packages: &[&Package], dry_run: bool) -> Result<Value> {
    if dry_run {
        for package in packages {
            crate::software::rules::uv_local::action(
                &package.provider,
                crate::domain::Action::Update,
            )?;
        }
        return Ok(
            json!({"mode":"dry-run","action":"update","ids":packages.iter().map(|p|&p.id).collect::<Vec<_>>(),"network":"not-run","persistentWrites":false}),
        );
    }
    Ok(refresh(ctx, packages)?.into_report())
}

pub(crate) struct Refresh {
    pub versions: Vec<Result<String>>,
    ids: Vec<String>,
    cache: std::path::PathBuf,
    index: String,
    created: bool,
    owned: bool,
}

impl Refresh {
    fn into_report(self) -> Value {
        let results = self
            .ids
            .into_iter()
            .zip(self.versions)
            .map(|(id, result)| match result {
                Ok(version) => json!({"id":id,"status":"updated","version":version}),
                Err(error) => json!({"id":id,"status":"unknown","error":error}),
            })
            .collect::<Vec<_>>();
        json!({"results":results,"cache":self.cache,"index":self.index,"created":self.created,"owned":self.owned})
    }
}

pub(crate) fn refresh(ctx: &Context, packages: &[&Package]) -> Result<Refresh> {
    for package in packages {
        crate::software::rules::uv_local::action(&package.provider, crate::domain::Action::Update)?;
    }
    let store = Store::lock(ctx)?;
    store.check_pending()?;
    update_locked(ctx, &store, packages, |package| latest(ctx, package))
}

pub fn update_queried(
    ctx: &Context,
    store: &Store,
    package: &Package,
    version: &str,
) -> Result<Value> {
    store.verify_namespace()?;
    Ok(update_locked(ctx, store, &[package], |_| Ok(version.into()))?.into_report())
}

fn update_locked(
    ctx: &Context,
    store: &Store,
    packages: &[&Package],
    mut latest: impl FnMut(&Package) -> Result<String>,
) -> Result<Refresh> {
    let mut registry = Registry::load(ctx)?;
    let namespace = Namespace::open(ctx, true, &registry)?
        .ok_or_else(|| Error::new("cache_namespace_missing", "没有缓存命名空间"))?;
    let mut book = registry.book(&namespace.path, &namespace.identity, &namespace.key);
    let mut index = if let Some(ref hash) = book.current {
        namespace.read_blob::<Index>(hash)?
    } else {
        Index::empty()
    };
    index.validate()?;
    let mut results = vec![];
    for package in packages {
        match latest(package) {
            Ok(version) => {
                crate::policy::catalog::cache::apply_refresh(
                    &mut index,
                    &mut book,
                    package,
                    &ctx.scope,
                    version.clone(),
                    store::now(),
                )?;
                results.push(Ok(version));
            }
            Err(error) => results.push(Err(error)),
        }
    }
    namespace.assert_current(ctx, &registry)?;
    let (hash, created) = namespace.publish(&index)?;
    namespace.assert_current(ctx, &registry)?;
    let owned = crate::policy::catalog::cache::register_current(&mut book, &hash, created);
    registry.scopes.insert(namespace.key.clone(), book);
    Store::atomic(&store.root, BOOK_FILE, &registry)?;
    Ok(Refresh {
        versions: results,
        ids: packages.iter().map(|package| package.id.clone()).collect(),
        cache: ctx.cache.clone(),
        index: hash,
        created,
        owned,
    })
}

pub(crate) struct VersionFacts {
    pub id: String,
    pub installed: Observation,
    pub available: Option<String>,
    pub queried_at: Option<u64>,
}

pub(crate) fn version_facts(ctx: &Context, packages: &[&Package]) -> Result<Vec<VersionFacts>> {
    let (index, book) = load(ctx)?;
    packages
        .iter()
        .map(|p| {
            let installed = crate::catalog::inventory::observe(ctx, p);
            let available = crate::policy::operation::state::cache_version(
                p,
                &ctx.scope,
                index.entries.get(&p.id),
            )?;
            Ok(VersionFacts {
                id: p.id.clone(),
                installed,
                available,
                queried_at: book.as_ref().and_then(|b| b.queried_at.get(&p.id)).copied(),
            })
        })
        .collect()
}

pub fn outdated(ctx: &Context, packages: &[&Package]) -> Result<Value> {
    let rows = version_facts(ctx, packages)?
        .into_iter()
        .map(|facts| {
            crate::policy::catalog::cache::outdated_report(
                &facts.id,
                &facts.installed,
                facts.available.as_deref(),
                facts.queried_at,
            )
        })
        .collect::<Vec<_>>();
    Ok(json!(rows))
}
