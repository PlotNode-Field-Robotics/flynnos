//! Every page of `docs/gem` as `(kind, slug, text)`, sorted by kind then slug,
//! embedded when this crate is built. The list comes from `build.rs`.

pub mod section;

include!(concat!(env!("OUT_DIR"), "/gem_files.rs"));

#[cfg(test)]
mod tests {
    use super::PAGES;

    /// The embedded list is the files of docs/gem.
    #[test]
    fn the_embedded_list_is_the_docs_gem_directory() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/gem");
        let mut on_disk = Vec::new();
        for k in std::fs::read_dir(&root).unwrap().flatten() {
            if !k.path().is_dir() {
                continue;
            }
            for f in std::fs::read_dir(k.path()).unwrap().flatten() {
                let n = f.file_name().to_string_lossy().into_owned();
                if let Some(slug) = n.strip_suffix(".md") {
                    on_disk.push((
                        k.file_name().to_string_lossy().into_owned(),
                        slug.to_string(),
                    ));
                }
            }
        }
        on_disk.sort();
        let embedded: Vec<(String, String)> = PAGES
            .iter()
            .map(|(k, s, _)| (k.to_string(), s.to_string()))
            .collect();
        assert_eq!(embedded, on_disk);
        assert!(PAGES.iter().all(|(_, _, t)| !t.is_empty()));
    }
}
