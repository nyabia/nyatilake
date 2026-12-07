use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

const MAX_GRAPHEMES: usize = 256;
const MAX_DETAIL_BYTES: usize = 32 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Run<'a> {
    Equal(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

pub(super) fn normalized(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn compare<'a>(older: &'a str, newer: &'a str) -> Vec<Run<'a>> {
    if older == newer {
        return if newer.is_empty() {
            Vec::new()
        } else {
            vec![Run::Equal(newer)]
        };
    }
    let mut runs = Vec::new();
    if older.is_empty() || newer.is_empty() || older.len().max(newer.len()) > MAX_DETAIL_BYTES {
        replacement(&mut runs, older, newer);
        return runs;
    }

    let prefix = common_bytes(older.graphemes(true), newer.graphemes(true));
    let (head, older) = older.split_at(prefix);
    let (_, newer) = newer.split_at(prefix);
    let suffix = common_bytes(older.graphemes(true).rev(), newer.graphemes(true).rev());
    let (older, tail) = older.split_at(older.len() - suffix);
    let (newer, _) = newer.split_at(newer.len() - suffix);

    if !head.is_empty() {
        runs.push(Run::Equal(head));
    }
    compare_middle(&mut runs, older, newer);
    if !tail.is_empty() {
        runs.push(Run::Equal(tail));
    }
    runs
}

fn common_bytes<'a>(
    left: impl Iterator<Item = &'a str>,
    right: impl Iterator<Item = &'a str>,
) -> usize {
    left.zip(right)
        .take_while(|(left, right)| left == right)
        .map(|(text, _)| text.len())
        .sum()
}

fn replacement<'a>(runs: &mut Vec<Run<'a>>, older: &'a str, newer: &'a str) {
    if !older.is_empty() {
        runs.push(Run::Removed(older));
    }
    if !newer.is_empty() {
        runs.push(Run::Added(newer));
    }
}

fn compare_middle<'a>(runs: &mut Vec<Run<'a>>, older: &'a str, newer: &'a str) {
    if older.is_empty() || newer.is_empty() {
        replacement(runs, older, newer);
        return;
    }
    let before: Vec<_> = older
        .grapheme_indices(true)
        .take(MAX_GRAPHEMES + 1)
        .collect();
    let after: Vec<_> = newer
        .grapheme_indices(true)
        .take(MAX_GRAPHEMES + 1)
        .collect();
    if before.len().max(after.len()) > MAX_GRAPHEMES {
        replacement(runs, older, newer);
        return;
    }

    // Limit the LCS matrix to the changed middles. Long replacements still
    // display both sides without quadratic work or dropping any text.
    let width = after.len() + 1;
    let mut matches = vec![0u16; (before.len() + 1) * width];
    for (i, (_, left)) in before.iter().enumerate().rev() {
        for (j, (_, right)) in after.iter().enumerate().rev() {
            matches[i * width + j] = if left == right {
                1 + matches[(i + 1) * width + j + 1]
            } else {
                matches[(i + 1) * width + j].max(matches[i * width + j + 1])
            };
        }
    }

    let (mut i, mut j) = (0, 0);
    let (mut old_start, mut new_start) = (0, 0);
    while i < before.len() && j < after.len() {
        if before[i].1 != after[j].1 {
            if matches[(i + 1) * width + j] >= matches[i * width + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
            continue;
        }
        let equal_start = after[j].0;
        replacement(
            runs,
            &older[old_start..before[i].0],
            &newer[new_start..equal_start],
        );
        while i < before.len() && j < after.len() && before[i].1 == after[j].1 {
            i += 1;
            j += 1;
        }
        old_start = before.get(i).map_or(older.len(), |part| part.0);
        new_start = after.get(j).map_or(newer.len(), |part| part.0);
        runs.push(Run::Equal(&newer[equal_start..new_start]));
    }
    replacement(runs, &older[old_start..], &newer[new_start..]);
}

#[cfg(test)]
mod tests {
    use super::{compare, normalized, Run::*};

    #[test]
    fn inline_diff_preserves_korean_and_english_context() {
        assert_eq!(
            compare("검은 고양이 / black cat", "작은 고양이 / blue cat"),
            vec![
                Removed("검"),
                Added("작"),
                Equal("은 고양이 / bl"),
                Removed("ack"),
                Added("ue"),
                Equal(" cat")
            ]
        );
        assert_eq!(
            compare("첫 줄\n👩‍👧", "첫 줄\n👩‍👦"),
            vec![Equal("첫 줄\n"), Removed("👩‍👧"), Added("👩‍👦")]
        );
    }

    #[test]
    fn line_endings_and_empty_sides_do_not_make_phantom_changes() {
        assert_eq!(
            compare(&normalized("첫 줄\r\nsecond\r\n"), "첫 줄\nsecond\n"),
            vec![Equal("첫 줄\nsecond\n")]
        );
        assert_eq!(compare("원문", ""), vec![Removed("원문")]);
        assert_eq!(compare("", "내용 경고"), vec![Added("내용 경고")]);
        assert!(compare("", "").is_empty());
    }

    #[test]
    fn large_replacement_keeps_both_sides_in_a_bounded_number_of_runs() {
        let older = "가".repeat(40_000);
        let newer = "b".repeat(40_000);
        assert_eq!(
            compare(&older, &newer),
            vec![Removed(&older), Added(&newer)]
        );

        let older = format!("start:{}:end", "가".repeat(400));
        let newer = format!("start:{}:end", "b".repeat(400));
        assert_eq!(
            compare(&older, &newer),
            vec![
                Equal("start:"),
                Removed(&older[6..older.len() - 4]),
                Added(&newer[6..newer.len() - 4]),
                Equal(":end")
            ]
        );
    }
}
