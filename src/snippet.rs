pub fn make_snippet(text: &str, needles: &[String], before: usize, after: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return String::new();
    }

    let characters: Vec<char> = collapsed.chars().collect();
    let lower = collapsed.to_lowercase();
    let hit = needles
        .iter()
        .map(|needle| needle.trim().to_lowercase())
        .filter(|needle| !needle.is_empty())
        .filter_map(|needle| lower.find(&needle))
        .min()
        .map(|byte_index| collapsed[..byte_index].chars().count());

    let (start, end) = match hit {
        Some(position) => (
            position.saturating_sub(before),
            (position + after).min(characters.len()),
        ),
        None => (0, after.min(characters.len())),
    };

    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.extend(characters[start..end].iter());
    if end < characters.len() {
        snippet.push('…');
    }
    snippet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_on_first_match() {
        let text = "跨学院转专业需要网上报名并提交报名意见表，逾期不予受理。";
        let snippet = make_snippet(text, &["报名".to_string()], 3, 12);
        assert!(snippet.contains("报名"));
        assert!(snippet.starts_with('…'));
    }

    #[test]
    fn falls_back_to_prefix() {
        let text = "这是一段没有命中词的正文内容。";
        let snippet = make_snippet(text, &["不存在".to_string()], 30, 5);
        assert_eq!(snippet, "这是一段没…");
    }
}
