use crate::{
    error::{Error, Result},
    policy::source_git::{ObjectId, RelativePath},
    source::source_git::Git,
};
use std::collections::BTreeMap;

const MAX_TREE_BYTES: usize = 15 * 1024 * 1024;

pub(crate) type VerifiedFile<'a> = (&'a str, bool, &'a [u8]);

fn invalid() -> Error {
    Error::attention("unverified_git_files", "无法核验 Git 文件对象")
}

pub(crate) fn with_verified_files<T>(
    git: &Git,
    tree: &ObjectId,
    invalid: fn() -> Error,
    use_files: impl FnOnce(&[VerifiedFile<'_>]) -> Result<T>,
) -> Result<T> {
    with_verified_listing(git, &git.mirror_listing(tree)?, invalid, use_files)
}

pub(crate) fn with_verified_paths<T>(
    git: &Git,
    tree: &ObjectId,
    paths: &[&str],
    use_files: impl FnOnce(&[VerifiedFile<'_>]) -> Result<T>,
) -> Result<T> {
    let listing = git.mirror_listing_paths(tree, paths)?;
    if listing.is_empty() {
        return use_files(&[]);
    }
    with_verified_listing(git, &listing, invalid, use_files)
}

fn with_verified_listing<T>(
    git: &Git,
    listing: &[u8],
    invalid: fn() -> Error,
    use_files: impl FnOnce(&[VerifiedFile<'_>]) -> Result<T>,
) -> Result<T> {
    let listing = parse_listing(listing).map_err(|_| invalid())?;
    let objects = listing.iter().map(|file| &file.object).collect::<Vec<_>>();
    let bytes = git.mirror_blobs(&objects, 16 * 1024 * 1024)?;
    let contents = parse_batch(&listing, &bytes)
        .map_err(|_| invalid())?
        .into_iter()
        .map(|(file, bytes)| (file.path.as_str(), file.executable, bytes))
        .collect::<Vec<_>>();
    use_files(&contents)
}

#[derive(Debug)]
pub(crate) struct GitFile {
    pub(crate) path: String,
    pub(crate) object: ObjectId,
    pub(crate) executable: bool,
    size: usize,
}

pub(crate) fn parse_listing(raw: &[u8]) -> Result<Vec<GitFile>> {
    let raw = raw.strip_suffix(&[0]).ok_or_else(invalid)?;
    let mut names = BTreeMap::new();
    let mut total = 0usize;
    let mut files = Vec::new();
    for row in raw.split(|b| *b == 0) {
        let row = std::str::from_utf8(row).map_err(|_| invalid())?;
        let (head, path) = row.split_once('\t').ok_or_else(invalid)?;
        let parts: Vec<_> = head.split_ascii_whitespace().collect();
        let [mode @ ("100644" | "100755"), "blob", object, size] = parts.as_slice() else {
            return Err(invalid());
        };
        let size = size.parse::<usize>().map_err(|_| invalid())?;
        total = total.checked_add(size).ok_or_else(invalid)?;
        if files.len() == 10_000 || total > MAX_TREE_BYTES || path == "." || !path.is_ascii() {
            return Err(invalid());
        }
        RelativePath::parse(path)?;
        for (index, _) in path.match_indices('/') {
            validate_name(&mut names, &path[..index], false)?;
        }
        validate_name(&mut names, path, true)?;
        files.push(GitFile {
            path: path.into(),
            object: ObjectId::parse(object)?,
            executable: *mode == "100755",
            size,
        });
    }
    Ok(files)
}

fn validate_name(
    names: &mut BTreeMap<String, (String, bool)>,
    path: &str,
    file: bool,
) -> Result<()> {
    let folded = path.to_ascii_lowercase();
    if let Some((existing, regular)) = names.get(&folded) {
        if *regular || file || existing != path {
            return Err(invalid());
        }
    } else {
        names.insert(folded, (path.into(), file));
    }
    Ok(())
}

pub(crate) fn parse_batch<'a, 'b>(
    listing: &'a [GitFile],
    mut rest: &'b [u8],
) -> Result<Vec<(&'a GitFile, &'b [u8])>> {
    let mut contents = Vec::with_capacity(listing.len());
    for file in listing {
        let boundary = rest.iter().position(|b| *b == b'\n').ok_or_else(invalid)?;
        let (header, following) = rest.split_at(boundary);
        let following = &following[1..];
        let expected = format!("{} blob {}", file.object.as_str(), file.size);
        let (blob, following) = following.split_at_checked(file.size).ok_or_else(invalid)?;
        if header != expected.as_bytes() {
            return Err(invalid());
        }
        rest = following.strip_prefix(b"\n").ok_or_else(invalid)?;
        contents.push((file, blob));
    }
    if !rest.is_empty() {
        return Err(invalid());
    }
    Ok(contents)
}
