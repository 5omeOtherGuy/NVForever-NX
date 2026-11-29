//! The Tools tab's list of outside programs: `<home>/tools.txt`, one tool a line,
//! `name<TAB>path<TAB>arguments<TAB>folder` (docs/design/launcher-mods.md). A path inside the
//! game folder is stored relative to it, so a copied home still finds the program. A tool is
//! started with its arguments as typed; nothing is downloaded or bundled.

use std::path::{Path, PathBuf};

/// One outside program: its name on the page, its path, the arguments it is started with and
/// the folder it starts in (empty: the program's own folder).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub path: String,
    pub args: String,
    pub workdir: String,
}

/// The tools a `tools.txt` holds, in its order. A missing file is no tools. Lines with a
/// comment, an empty name or path, or more fields than a line holds are skipped, never guessed
/// at.
pub fn read_tools(text: &str) -> Vec<Tool> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() > 4 {
            continue;
        }
        let name = fields[0].trim();
        let path = fields.get(1).map_or("", |f| f.trim());
        if name.is_empty() || path.is_empty() {
            continue;
        }
        out.push(Tool {
            name: name.to_string(),
            path: path.to_string(),
            args: fields.get(2).map_or("", |f| *f).to_string(),
            workdir: fields.get(3).map_or("", |f| f.trim()).to_string(),
        });
    }
    out
}

/// `tools` as `tools.txt` writes them, one line each, in the order given. A tool whose name,
/// path, arguments or folder holds a tab or a line break cannot go on a line: it is left out
/// rather than written wrong.
pub fn tools_text(tools: &[Tool]) -> String {
    let one_line = |s: &str| !s.contains(['\t', '\n', '\r']);
    let mut out = String::new();
    for tool in tools {
        let (name, path) = (tool.name.trim(), tool.path.trim());
        if name.is_empty() || path.is_empty() || !one_line(name) || !one_line(path) || !one_line(&tool.args) || !one_line(&tool.workdir) {
            continue;
        }
        out.push_str(&format!("{}\t{}\t{}\t{}\n", name, path, tool.args.trim(), tool.workdir.trim()));
    }
    out
}

/// A tool's arguments, split where whitespace is outside double quotes. The quotes themselves
/// are not passed on and nothing is escaped inside them, so a path with spaces keeps them.
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in text.chars() {
        if c == '"' {
            quoted = !quoted;
            started = true;
        } else if c.is_whitespace() && !quoted {
            if started {
                out.push(std::mem::take(&mut current));
                started = false;
            }
        } else {
            current.push(c);
            started = true;
        }
    }
    if started {
        out.push(current);
    }
    out
}

/// A tool's path: an absolute path as stored, a relative one beside the game's program (the
/// launcher keeps a path inside the game folder that way).
pub fn resolved_path(path: &str, game_root: Option<&Path>) -> PathBuf {
    let path = PathBuf::from(path.trim());
    if path.is_absolute() {
        return path;
    }
    match game_root {
        Some(root) => root.join(path),
        None => path,
    }
}

/// `path` as `tools.txt` stores it: relative to `game_root` when it is inside it, forward
/// slashes and all, else as it is.
pub fn stored_path(path: &Path, game_root: Option<&Path>) -> String {
    if let Some(root) = game_root {
        if let Ok(rel) = path.strip_prefix(root) {
            if !rel.as_os_str().is_empty() {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, path: &str, args: &str, workdir: &str) -> Tool {
        Tool { name: name.into(), path: path.into(), args: args.into(), workdir: workdir.into() }
    }

    #[test]
    fn the_tools_file_round_trips() {
        let tools = vec![tool("FNVEdit", "FNVEdit.exe", "-FNV -edit", "Data"), tool("BSArch", "C:/Tools/bsarch.exe", "", "")];
        let text = tools_text(&tools);
        assert_eq!(text, "FNVEdit\tFNVEdit.exe\t-FNV -edit\tData\nBSArch\tC:/Tools/bsarch.exe\t\t\n");
        assert_eq!(read_tools(&text), tools);
        // An empty list is an empty file, and an empty file is no tools.
        assert!(tools_text(&[]).is_empty());
        assert!(read_tools("").is_empty());
    }

    #[test]
    fn what_a_line_cannot_hold_is_skipped() {
        // A comment, a blank line, a line with no path and one with too many fields.
        assert!(read_tools("# Tools.\n\nFNVEdit\nFNVEdit\ta\tb\tc\td\n").is_empty());
        // A tab in a field would split the tool in two: it is left out.
        assert!(tools_text(&[tool("A\tB", "a.exe", "", "")]).is_empty());
        assert!(tools_text(&[tool("A", "a.exe", "x\ty", "")]).is_empty());
        assert!(tools_text(&[tool("", "a.exe", "", "")]).is_empty());
        // A name and a path with spaces are fine: the tab only separates fields.
        assert_eq!(read_tools(&tools_text(&[tool("My Tool", "/home/a tool/x", "", "")]))[0].name, "My Tool");
    }

    #[test]
    fn arguments_split_outside_quotes_only() {
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("  -FNV   -edit  "), ["-FNV", "-edit"]);
        assert_eq!(split_args("-p \"My Mods/Quests\""), ["-p", "My Mods/Quests"]);
        assert_eq!(split_args("\"\""), [""]);
        // Unclosed quotes keep the run together to the end.
        assert_eq!(split_args("-p \"two words"), ["-p", "two words"]);
    }

    #[test]
    fn a_path_inside_the_game_folder_is_stored_relative() {
        let root = Path::new("/games/FNV");
        assert_eq!(stored_path(Path::new("/games/FNV/FNVEdit.exe"), Some(root)), "FNVEdit.exe");
        assert_eq!(stored_path(Path::new("/games/FNV/tools/x.exe"), Some(root)), "tools/x.exe");
        // Outside it, or with no game folder, the path is kept as it is.
        assert_eq!(stored_path(Path::new("/usr/bin/bsarch"), Some(root)), "/usr/bin/bsarch");
        assert_eq!(stored_path(Path::new("/usr/bin/bsarch"), None), "/usr/bin/bsarch");
        // Reading it back gives the file again.
        assert_eq!(resolved_path("tools/x.exe", Some(root)), root.join("tools/x.exe"));
        assert_eq!(resolved_path("/usr/bin/bsarch", Some(root)), PathBuf::from("/usr/bin/bsarch"));
        assert_eq!(resolved_path("x.exe", None), PathBuf::from("x.exe"));
    }
}
