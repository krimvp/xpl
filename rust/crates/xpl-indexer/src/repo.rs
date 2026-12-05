//! `SourceRepoView`: the files of the repository being indexed, as the language packs see them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use indexmap::IndexSet;
use xpl_core::util::cmp;
use xpl_core::FilePath;

use crate::files::{posix_normalize, read_utf8};
use crate::languages::types::{PackCache, RepoView};

/// TypeScript's `getText` argument: the text of a path, `None` when there is none.
pub type GetText<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// `RepoView` over the indexed files of a build.
pub struct SourceRepoView<'a> {
    root: String,
    files: IndexSet<FilePath>,
    dirs: HashMap<String, Vec<FilePath>>,
    texts: RefCell<HashMap<FilePath, Option<Rc<str>>>>,
    get_text: Option<GetText<'a>>,
    cache: PackCache,
}

impl<'a> SourceRepoView<'a> {
    pub fn new(
        root: &str,
        paths: &[FilePath],
        get_text: Option<GetText<'a>>,
    ) -> SourceRepoView<'a> {
        let files: IndexSet<FilePath> = paths.iter().cloned().collect();
        let mut dirs: HashMap<String, Vec<FilePath>> = HashMap::new();
        for path in paths {
            let dir = posix_dirname(path);
            dirs.entry(if dir == "." { "" } else { dir }.to_string())
                .or_default()
                .push(path.clone());
        }
        for list in dirs.values_mut() {
            list.sort_by(|a, b| cmp(a, b));
        }
        SourceRepoView {
            root: root.to_string(),
            files,
            dirs,
            texts: RefCell::new(HashMap::new()),
            get_text,
            cache: PackCache::default(),
        }
    }
}

impl RepoView for SourceRepoView<'_> {
    fn root(&self) -> &str {
        &self.root
    }

    fn files(&self) -> &IndexSet<FilePath> {
        &self.files
    }

    fn files_in_dir(&self, dir: &str) -> &[FilePath] {
        self.dirs
            .get(if dir == "." { "" } else { dir })
            .map_or(&[], Vec::as_slice)
    }

    fn read_text(&self, path: &str) -> Option<Rc<str>> {
        if let Some(text) = self.texts.borrow().get(path) {
            return text.clone();
        }
        let mut text: Option<Rc<str>> = None;
        // A supplied reader owns its namespace (configuration capture also records ancestor paths).
        let normalized = posix_normalize(path);
        if let Some(get_text) = &self.get_text {
            text = get_text(path).map(Rc::from);
        } else if !normalized.starts_with("../") && !normalized.starts_with('/') {
            let mut file = Path::new(&self.root).to_path_buf();
            file.extend(normalized.split('/').filter(|part| !part.is_empty()));
            text = std::fs::read(file)
                .ok()
                .map(|bytes| Rc::from(read_utf8(&bytes)));
        }
        self.texts
            .borrow_mut()
            .insert(path.to_string(), text.clone());
        text
    }

    fn cache(&self) -> &PackCache {
        &self.cache
    }
}

/// `posix.dirname(path)`, with `""` where Node says `"."` for a path without a directory.
fn posix_dirname(path: &str) -> &str {
    let bytes = path.as_bytes();
    let has_root = bytes.first() == Some(&b'/');
    let mut end = None;
    let mut matched_slash = true;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            // We saw the first non-path separator
            matched_slash = false;
        }
    }
    match end {
        None if has_root => "/",
        None => "",
        Some(1) if has_root => "//",
        Some(end) => &path[..end],
    }
}
