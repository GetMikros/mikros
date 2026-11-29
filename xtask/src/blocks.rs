//! The length of the blocks of code (MIKSPEC-0023.R65): a block is a
//! maximal run of lines of one file that are not blank. A block of more
//! than `WARN_LINES` lines is a warning, one of more than `FAIL_LINES`
//! lines a problem, and nothing exempts a block.

use anyhow::{Context, Result};
use std::process::Command;

/// A block of more than this many lines is a warning.
const WARN_LINES: usize = 12;

/// A block of more than this many lines is a problem.
const FAIL_LINES: usize = 24;

/// The extensions of the files that are checked.
const EXTENSIONS: [&str; 4] = [".rs", ".c", ".h", ".midl"];

/// The folders of third-party sources, which are not checked.
const THIRD_PARTY: [&str; 2] = ["user/ports/", "user/drivers/btrfs/linux/"];

/// A block of lines that are not blank, by the numbers of its first and
/// last line, which start at 1.
#[derive(Debug, PartialEq)]
struct Block {
    first: usize,
    last: usize,
}

impl Block {
    fn lines(&self) -> usize {
        self.last - self.first + 1
    }
}

/// Whether the line holds only spaces, tabs and a carriage return.
fn is_blank(line: &[u8]) -> bool {
    line.iter().all(|b| matches!(b, b' ' | b'\t' | b'\r'))
}

/// The blocks of more than `WARN_LINES` lines of `data`.
fn long_blocks(data: &[u8]) -> Vec<Block> {
    let mut lines: Vec<&[u8]> = data.split(|b| *b == b'\n').collect();

    // The text after the last line feed is a line only when it is not empty.
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }

    let mut found = Vec::new();
    let mut start = None;

    // A blank line after the last line ends the block that it closes.
    for (index, line) in lines.iter().chain(std::iter::once(&&b""[..])).enumerate() {
        match (is_blank(line), start) {
            (false, None) => start = Some(index + 1),
            (true, Some(first)) => {
                let block = Block { first, last: index };
                if block.lines() > WARN_LINES {
                    found.push(block);
                }
                start = None;
            }
            _ => {}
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

        for block in long_blocks(&data) {
            let what = format!(
                "{path}:{}-{}: {} lines in a row without a blank line",
                block.first,
                block.last,
                block.lines()
            );
            if block.lines() > FAIL_LINES {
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

    #[test]
    fn finds_only_blocks_of_more_than_twelve_lines() {
        assert!(long_blocks(text(12).as_bytes()).is_empty());
        let found = long_blocks(text(13).as_bytes());
        assert_eq!(found, [Block { first: 1, last: 13 }]);
        assert_eq!(found[0].lines(), 13);
    }

    #[test]
    fn a_blank_line_ends_a_block() {
        let data = format!("{}\n{}", text(8), text(13));
        assert_eq!(
            long_blocks(data.as_bytes()),
            [Block {
                first: 10,
                last: 22
            }]
        );
        assert!(long_blocks(format!("{}\n{}", text(12), text(12)).as_bytes()).is_empty());
    }

    #[test]
    fn spaces_tabs_and_carriage_returns_make_a_line_blank() {
        let blank = " \t\r\n";
        let data = format!("{}{blank}{}", text(7), text(7));
        assert!(long_blocks(data.as_bytes()).is_empty());
        let data = format!("{}\r\n{}", "x\r\n".repeat(7), "x\r\n".repeat(7));
        assert!(long_blocks(data.as_bytes()).is_empty());
    }

    #[test]
    fn counts_a_last_line_without_a_line_feed() {
        let data = format!("{}x", text(12));
        assert_eq!(long_blocks(data.as_bytes()), [Block { first: 1, last: 13 }]);
        assert!(long_blocks(b"").is_empty());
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
