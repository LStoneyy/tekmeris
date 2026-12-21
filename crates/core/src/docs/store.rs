//! Builds the on-disk paths for an asset version's files, all of them
//! relative to `files_dir` (the same root sources are stored under) so
//! the DB only ever records relative paths.
//!
//! Every path here is built exclusively from server-generated ids and a
//! plain integer version, never from user input, so there is no path
//! traversal surface.

use std::path::PathBuf;

/// Directory a specific asset version's files live in, relative to
/// `files_dir`: `<project_id>/assets/<asset_id>/v<version>/`.
pub fn version_dir(project_id: &str, asset_id: &str, version: i64) -> PathBuf {
    PathBuf::from(project_id)
        .join("assets")
        .join(asset_id)
        .join(format!("v{version}"))
}

/// Path of a version's source file. `ext` is the source kind's file
/// extension (`"typ"` for Typst, `"tex"` for LaTeX) - never user input, so
/// still no path traversal surface.
pub fn source_path(project_id: &str, asset_id: &str, version: i64, ext: &str) -> PathBuf {
    version_dir(project_id, asset_id, version).join(format!("source.{ext}"))
}

/// Path of a version's rendered output file. `ext` is the output kind's
/// file extension (`"pdf"` for Typst/LaTeX, `"pptx"` for an Office deck) -
/// never user input, so still no path traversal surface.
pub fn output_path(project_id: &str, asset_id: &str, version: i64, ext: &str) -> PathBuf {
    version_dir(project_id, asset_id, version).join(format!("output.{ext}"))
}

/// Path of one (1-based) preview page's SVG.
pub fn preview_path(project_id: &str, asset_id: &str, version: i64, page: i64) -> PathBuf {
    version_dir(project_id, asset_id, version).join(format!("preview-{page}.svg"))
}

/// Directory an entire asset's files live in, relative to `files_dir`:
/// `<project_id>/assets/<asset_id>/`. Removing this removes every
/// version's files at once.
pub fn asset_dir(project_id: &str, asset_id: &str) -> PathBuf {
    PathBuf::from(project_id).join("assets").join(asset_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_paths_nest_under_the_project_and_asset() {
        assert_eq!(
            source_path("proj-1", "asset-1", 3, "typ"),
            PathBuf::from("proj-1/assets/asset-1/v3/source.typ")
        );
        assert_eq!(
            source_path("proj-1", "asset-1", 3, "tex"),
            PathBuf::from("proj-1/assets/asset-1/v3/source.tex")
        );
        assert_eq!(
            output_path("proj-1", "asset-1", 3, "pdf"),
            PathBuf::from("proj-1/assets/asset-1/v3/output.pdf")
        );
        assert_eq!(
            output_path("proj-1", "asset-1", 3, "pptx"),
            PathBuf::from("proj-1/assets/asset-1/v3/output.pptx")
        );
        assert_eq!(
            preview_path("proj-1", "asset-1", 3, 1),
            PathBuf::from("proj-1/assets/asset-1/v3/preview-1.svg")
        );
    }

    #[test]
    fn asset_dir_is_the_parent_of_every_version_dir() {
        let dir = asset_dir("proj-1", "asset-1");
        assert!(version_dir("proj-1", "asset-1", 1).starts_with(&dir));
        assert!(version_dir("proj-1", "asset-1", 2).starts_with(&dir));
    }
}
