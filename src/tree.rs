use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 8;
const SKIPPED_DIRS: &[&str] = &["node_modules", "target", "bin", "obj", "dist", "build"];

pub enum Node {
    Dir {
        name: String,
        path: PathBuf,
        children: Vec<Node>,
    },
    File {
        name: String,
        path: PathBuf,
    },
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

/// Markdown files under `root`, directories first. Directories without any Markdown are pruned.
pub fn scan(root: &Path) -> Vec<Node> {
    scan_dir(root, 0)
}

fn scan_dir(dir: &Path, depth: usize) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth >= MAX_DEPTH || SKIPPED_DIRS.contains(&name.as_str()) {
                continue;
            }
            let children = scan_dir(&path, depth + 1);
            if !children.is_empty() {
                dirs.push(Node::Dir {
                    name,
                    path,
                    children,
                });
            }
        } else if is_markdown(&path) {
            files.push(Node::File { name, path });
        }
    }
    let key = |node: &Node| match node {
        Node::Dir { name, .. } | Node::File { name, .. } => name.to_lowercase(),
    };
    dirs.sort_by_key(key);
    files.sort_by_key(key);
    dirs.extend(files);
    dirs
}
