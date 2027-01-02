//! Code inside a longer text, such as an AI chat's answer or a `README`.

use crate::{Import, Mark};

/// The longest block of code between lines of three backticks, with the
/// lines around it emptied so that every line keeps its number. Nothing when
/// the text has no such block, or is a script itself.
pub fn code(source: &str) -> Option<String> {
    let is_fence = |line: &str| line.trim_start().starts_with("```");
    if !source.lines().any(is_fence) || ruff_python_parser::parse_module(source).is_ok() {
        return None;
    }
    let mut longest = 0..0;
    let mut start = None;
    let mut count = 0;
    for (index, line) in source.lines().enumerate() {
        count = index + 1;
        if is_fence(line) {
            match start.take() {
                None => start = Some(index + 1),
                Some(from) if index - from > longest.len() => longest = from..index,
                Some(_) => {}
            }
        }
    }
    // An answer that was cut off has no last fence.
    if let Some(from) = start
        && count - from > longest.len()
    {
        longest = from..count;
    }
    if longest.is_empty() {
        return None;
    }
    let lines = source.lines().enumerate();
    let kept: Vec<&str> = lines
        .map(|(index, line)| if longest.contains(&index) { line } else { "" })
        .collect();
    Some(kept.join("\n") + "\n")
}

/// Puts the lines around the code back into the report.
pub fn restore(source: &str, mut import: Import) -> Import {
    for (line, text) in import.report.lines.iter_mut().zip(source.lines()) {
        if line.source.is_empty() && !text.trim().is_empty() {
            text.clone_into(&mut line.source);
            line.mark = Mark::LeftOut;
        }
    }
    if import.report.runs_as_is {
        import.report.runs_as_is = false;
        import.report.notes.push(
            "This script places its own orders. Import the code alone, without the text around it, to run it as it is."
                .to_owned(),
        );
    } else {
        import
            .report
            .notes
            .push("Only the longest block of code in the text was read.".to_owned());
    }
    import
}
