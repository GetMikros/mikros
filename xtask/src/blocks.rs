//! The length of the blocks of code (MIKSPEC-0023.R68): a block is a
//! maximal run of lines of one file that are not blank, and its length is
//! the number of those that are not comment lines. A block of more than
//! `WARN_LINES` lines is a warning, one of more than `FAIL_LINES` lines a
//! problem, and nothing exempts a block.

use anyhow::{Context, Result};
use std::process::Command;

/// A block of more than this many lines is a warning.
const WARN_LINES: usize = 12;

/// A block of more than this many lines is a problem.
const FAIL_LINES: usize = 24;

/// The extensions of the files that are checked.
const EXTENSIONS: [&str; 4] = [".rs", ".c", ".h", ".midl"];

/// The folders of third-party sources, which are not checked.
pub(crate) const THIRD_PARTY: [&str; 2] = ["user/ports/", "user/drivers/btrfs/linux/"];

/// A block of lines that are not blank, by the numbers of the first and the
/// last of its lines that count, which start at 1, and the number of them.
#[derive(Debug, PartialEq)]
struct Block {
    first: usize,
    last: usize,
    length: usize,
}

/// What a file has for comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comments {
    /// `//` and `/* */`, which nest, as in `.rs`.
    Nested,
    /// `//` and `/* */`, which do not nest, as in `.c` and `.h`.
    Plain,
    /// `//` only, as in `.midl`.
    Line,
}

impl Comments {
    /// The comments of the file at `path`.
    fn of(path: &str) -> Comments {
        if path.ends_with(".rs") {
            Comments::Nested
        } else if path.ends_with(".midl") {
            Comments::Line
        } else {
            Comments::Plain
        }
    }
}

/// Whether the line holds only spaces, tabs and a carriage return.
fn is_blank(line: &[u8]) -> bool {
    line.iter().all(|b| matches!(b, b' ' | b'\t' | b'\r'))
}

/// How deep inside block comments a line begins, which each line reads
/// from where the line before it ended.
#[derive(Default)]
struct Reader {
    depth: usize,
}

impl Reader {
    /// Reads `line`, which is not blank, and says whether it is a comment
    /// line: all its characters that are not spaces or tabs are part of a
    /// comment, and at least one is (MIKSPEC-0023.R68).
    fn is_comment(&mut self, line: &[u8], comments: Comments) -> bool {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut at = 0;
        let mut seen = false;

        loop {
            if self.depth > 0 {
                seen = true;
                match self.skip_block(line, at, comments) {
                    Some(end) => at = end,
                    None => return true,
                }
                continue;
            }

            while line.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
                at += 1;
            }
            let rest = &line[at..];
            if rest.is_empty() {
                return seen;
            }
            if rest.starts_with(b"//") {
                return true;
            }
            if comments != Comments::Line && rest.starts_with(b"/*") {
                self.depth = 1;
                seen = true;
                at += 2;
            } else {
                return false;
            }
        }
    }

    /// Reads the block comment that `line` is inside from `at`, and returns
    /// where it ends, or none when the line ends inside it.
    fn skip_block(&mut self, line: &[u8], mut at: usize, comments: Comments) -> Option<usize> {
        while at < line.len() {
            let rest = &line[at..];
            if comments == Comments::Nested && rest.starts_with(b"/*") {
                self.depth += 1;
                at += 2;
            } else if rest.starts_with(b"*/") {
                self.depth -= 1;
                at += 2;
                if self.depth == 0 {
                    return Some(at);
                }
            } else {
                at += 1;
            }
        }
        None
    }
}

/// The blocks of more than `WARN_LINES` lines of `data`.
fn long_blocks(data: &[u8], comments: Comments) -> Vec<Block> {
    let mut lines: Vec<&[u8]> = data.split(|b| *b == b'\n').collect();

    // The text after the last line feed is a line only when it is not empty.
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }

    let mut found = Vec::new();
    let mut reader = Reader::default();
    let mut block: Option<Block> = None;

    // A blank line after the last line ends the block that it closes.
    for (index, line) in lines.iter().chain(std::iter::once(&&b""[..])).enumerate() {
        if is_blank(line) {
            found.extend(block.take().filter(|b| b.length > WARN_LINES));
        } else if !reader.is_comment(line, comments) {
            let number = index + 1;
            let counted = block.get_or_insert(Block {
                first: number,
                last: number,
                length: 0,
            });
            counted.last = number;
            counted.length += 1;
        }
    }
    found
}

/// Whether the file at `path`, relative to the root, is checked.
fn is_checked(path: &str) -> bool {
    EXTENSIONS.iter().any(|ext| path.ends_with(ext))
        && !THIRD_PARTY.iter().any(|folder| path.starts_with(folder))
}

/// The paths of the files that the index of git holds and that are checked.
fn paths() -> Result<Vec<String>> {
    let output = Command::new("git")
        .current_dir(crate::workspace_root())
        .args(["ls-files", "-z"])
        .output()
        .context("failed to run git")?;
    anyhow::ensure!(output.status.success(), "`git ls-files` failed");
    let text = String::from_utf8(output.stdout).context("git ls-files")?;

    Ok(text
        .split('\0')
        .filter(|path| is_checked(path))
        .map(str::to_owned)
        .collect())
}

/// Prints a warning for each block of more than `WARN_LINES` lines of
/// the checked files, and returns a problem for each of more than
/// `FAIL_LINES` lines.
pub fn problems() -> Result<Vec<String>> {
    let root = crate::workspace_root();
    let mut problems = Vec::new();

    for path in paths()? {
        // A file that is in the index but no longer in the tree has no blocks.
        let Ok(data) = std::fs::read(root.join(&path)) else {
            continue;
        };

        for block in long_blocks(&data, Comments::of(&path)) {
            let what = format!(
                "{path}:{}-{}: {} lines of code in one block",
                block.first, block.last, block.length
            );
            if block.length > FAIL_LINES {
                problems.push(format!("{what}, more than {FAIL_LINES}"));
            } else {
                println!("warning  {what}, more than {WARN_LINES}");
            }
        }
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: usize) -> String {
        "x\n".repeat(lines)
    }

    /// The blocks of `data` as (first, last, length), for a `.c` file.
    fn blocks(data: &str) -> Vec<(usize, usize, usize)> {
        blocks_in(data, Comments::Plain)
    }

    fn blocks_in(data: &str, comments: Comments) -> Vec<(usize, usize, usize)> {
        long_blocks(data.as_bytes(), comments)
            .iter()
            .map(|b| (b.first, b.last, b.length))
            .collect()
    }

    /// Whether the lines of `data` are comment lines, in `comments`.
    fn comment_lines(data: &str, comments: Comments) -> Vec<bool> {
        let mut reader = Reader::default();
        data.lines()
            .filter(|l| !is_blank(l.as_bytes()))
            .map(|l| reader.is_comment(l.as_bytes(), comments))
            .collect()
    }

    #[test]
    fn finds_only_blocks_of_more_than_twelve_lines() {
        assert!(blocks(&text(12)).is_empty());
        assert_eq!(blocks(&text(13)), [(1, 13, 13)]);
    }

    #[test]
    fn a_blank_line_ends_a_block() {
        let data = format!("{}\n{}", text(8), text(13));
        assert_eq!(blocks(&data), [(10, 22, 13)]);
        assert!(blocks(&format!("{}\n{}", text(12), text(12))).is_empty());
    }

    #[test]
    fn spaces_tabs_and_carriage_returns_make_a_line_blank() {
        let blank = " \t\r\n";
        assert!(blocks(&format!("{}{blank}{}", text(7), text(7))).is_empty());
        let data = format!("{}\r\n{}", "x\r\n".repeat(7), "x\r\n".repeat(7));
        assert!(blocks(&data).is_empty());
    }

    #[test]
    fn counts_a_last_line_without_a_line_feed() {
        assert_eq!(blocks(&format!("{}x", text(12))), [(1, 13, 13)]);
        assert!(blocks("").is_empty());
    }

    #[test]
    fn comment_lines_do_not_count_and_do_not_end_a_block() {
        // 13 lines of code and 12 comment lines are 25 lines in a row, a
        // warning and not a problem.
        let data = "x\n// c\n".repeat(12) + "x\n";
        assert_eq!(blocks(&data), [(1, 25, 13)]);

        // A comment between two runs of code leaves one block.
        let data = format!("{}// c\n{}", text(7), text(7));
        assert_eq!(blocks(&data), [(1, 15, 14)]);

        // The first and the last line that count are reported.
        let data = format!("// a\n/// b\n{}// c\n", text(13));
        assert_eq!(blocks(&data), [(3, 15, 13)]);
        assert!(blocks(&"// c\n".repeat(40)).is_empty());
    }

    #[test]
    fn a_blank_line_between_comments_still_ends_a_block() {
        let data = format!("{}// c\n\n// c\n{}", text(7), text(7));
        assert!(blocks(&data).is_empty());
    }

    #[test]
    fn line_comments_are_whole_lines_that_start_with_two_slashes() {
        let kinds = comment_lines("// a\n  \t/// b\n//! c\nx // d\n/ /\n", Comments::Plain);
        assert_eq!(kinds, [true, true, true, false, false]);
        assert_eq!(
            comment_lines("// a\r\nx\r\n", Comments::Plain),
            [true, false]
        );
    }

    #[test]
    fn block_comments_carry_from_line_to_line() {
        let data = "/* a\nb\n  c */\nx\n/* d */\n";
        assert_eq!(
            comment_lines(data, Comments::Plain),
            [true, true, true, false, true]
        );
        // A blank line inside one does not end it.
        let data = "/* a\n\nb */\nx\n";
        assert_eq!(comment_lines(data, Comments::Plain), [true, true, false]);
    }

    #[test]
    fn code_before_or_after_a_comment_makes_a_code_line() {
        let data = "x /* a */\n/* a */ x\n/* a */ // b\n/* a */ /* b */\n*/\n";
        let kinds = comment_lines(data, Comments::Plain);
        assert_eq!(kinds, [false, false, true, true, false]);

        // A `/*` after code does not begin a block comment.
        let kinds = comment_lines("x /* a\ny\n*/\n", Comments::Plain);
        assert_eq!(kinds, [false, false, false]);

        // Code after the end of a block comment ends the comment line.
        let kinds = comment_lines("/* a\nb */ y\nz\n", Comments::Plain);
        assert_eq!(kinds, [true, false, false]);
    }

    #[test]
    fn rust_block_comments_nest_and_c_ones_do_not() {
        let data = "/* a /* b */\nc\n*/\nx\n";
        assert_eq!(
            comment_lines(data, Comments::Nested),
            [true, true, true, false]
        );
        assert_eq!(
            comment_lines(data, Comments::Plain),
            [true, false, false, false]
        );
    }

    #[test]
    fn midl_has_line_comments_only() {
        let data = "// a\n/* b */\n/* c\nx\n";
        assert_eq!(
            comment_lines(data, Comments::Line),
            [true, false, false, false]
        );
    }

    #[test]
    fn a_line_is_read_the_same_way_in_a_string() {
        let data = "let s = \"\n/* not a comment\nx\n*/\";\n";
        assert_eq!(
            comment_lines(data, Comments::Nested),
            [false, true, true, false]
        );
    }

    #[test]
    fn the_extension_says_what_comments_a_file_has() {
        assert_eq!(Comments::of("a/b.rs"), Comments::Nested);
        assert_eq!(Comments::of("a/b.c"), Comments::Plain);
        assert_eq!(Comments::of("a/b.h"), Comments::Plain);
        assert_eq!(Comments::of("a/b.midl"), Comments::Line);
    }

    #[test]
    fn checks_the_files_of_the_repository_but_not_third_party_sources() {
        assert!(is_checked("xtask/src/blocks.rs"));
        assert!(is_checked("user/drivers/btrfs/shim/share.c"));
        assert!(is_checked("midl/files/files.midl"));
        assert!(is_checked("kernel/core/include/a.h"));
        assert!(!is_checked("user/ports/sdl/patches/a.c"));
        assert!(!is_checked("user/drivers/btrfs/linux/fs/btrfs/ctree.c"));
        assert!(!is_checked("README.md"));
        assert!(!is_checked("Cargo.toml"));
    }
}
