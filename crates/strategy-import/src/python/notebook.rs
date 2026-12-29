//! A Jupyter notebook as one script.

use serde_json::Value;

/// Cells in another language, or that only write a file.
const OTHER: &[&str] = &[
    "bash",
    "sh",
    "script",
    "html",
    "HTML",
    "javascript",
    "js",
    "latex",
    "markdown",
    "perl",
    "ruby",
    "sql",
    "svg",
    "writefile",
    "system",
    "cmd",
];

/// The code of a notebook's cells in order, or nothing when this is no
/// notebook.
pub fn script(source: &str) -> Option<String> {
    if !source.trim_start().starts_with('{') {
        return None;
    }
    let notebook: Value = serde_json::from_str(source.trim_start_matches('\u{feff}')).ok()?;
    let cells = notebook.get("cells")?.as_array()?;
    let code = cells
        .iter()
        .filter(|cell| cell.get("cell_type").and_then(Value::as_str) == Some("code"))
        .filter_map(|cell| {
            Some(match cell.get("source")? {
                Value::String(text) => text.clone(),
                Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
                _ => return None,
            })
        });
    let code: Vec<String> = code.map(|cell| plain(cell.trim_end())).collect();
    Some(code.join("\n\n"))
}

/// A cell with the notebook's own commands made into comments.
fn plain(cell: &str) -> String {
    if ruff_python_parser::parse_module(cell).is_ok() {
        return cell.to_owned();
    }
    let first = cell.trim_start().strip_prefix("%%");
    let word = first.and_then(|rest| rest.split_whitespace().next());
    let is_other = word.is_some_and(|word| OTHER.contains(&word));
    let lines = cell.lines().map(|line| {
        let text = line.trim_start();
        let before = &line[..line.len() - text.len()];
        let is_command = is_other && !text.is_empty() || is_command(text);
        match (is_command, before) {
            (false, _) => line.to_owned(),
            (true, "") => format!("# {text}"),
            // Something has to stand under an `if`.
            (true, _) => format!("{before}pass  # {text}"),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `%matplotlib inline`, `!pip install …`, `?name`, `name?` or `x = !ls`.
fn is_command(line: &str) -> bool {
    let starts = |text: &str| {
        text.starts_with('!')
            || text
                .trim_start_matches('%')
                .starts_with(|c: char| c.is_ascii_alphabetic())
                && text.starts_with('%')
    };
    let given = line.split_once('=').map(|(_, value)| value.trim_start());
    starts(line)
        || line.starts_with('?')
        || line.ends_with('?') && !line.contains('#')
        || given.is_some_and(starts) && !line.contains("!=")
}
