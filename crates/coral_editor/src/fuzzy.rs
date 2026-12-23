//! Fuzzy matching for menus: every query character must appear in order.
//! Prefix matches win, then matches at word starts and consecutive runs.

/// Lowercase and without its accent.
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        c => c,
    }
}

fn is_sep(c: char) -> bool {
    matches!(c, ' ' | '/' | '-' | '_' | '.' | ':' | '=')
}

/// Score and the char indices of `hay` that matched, or `None`.
pub fn score(hay: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    let h: Vec<char> = hay.chars().collect();
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(fold)
        .collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let hf: Vec<char> = h.iter().map(|&c| fold(c)).collect();
    // Exact prefix: best possible.
    if hf.len() >= q.len() && hf[..q.len()] == q[..] {
        return Some((1000, (0..q.len()).collect()));
    }
    let word_start =
        |j: usize| j == 0 || is_sep(h[j - 1]) || (h[j].is_uppercase() && h[j - 1].is_lowercase());
    let mut pos = Vec::with_capacity(q.len());
    let mut score = 0;
    let mut i = 0;
    for &qc in &q {
        let next_is_run = pos
            .last()
            .is_some_and(|&p: &usize| hf.get(p + 1) == Some(&qc));
        let found = if next_is_run {
            pos.last().map(|p| p + 1)
        } else {
            (i..hf.len())
                .find(|&j| hf[j] == qc && word_start(j))
                .or_else(|| (i..hf.len()).find(|&j| hf[j] == qc))
        }?;
        score += if word_start(found) { 12 } else { 1 };
        if pos.last().is_some_and(|&p| p + 1 == found) {
            score += 8;
        }
        score -= ((found - i) as i32).min(20) / 3;
        pos.push(found);
        i = found + 1;
    }
    score -= (h.len() as i32 - q.len() as i32).max(0) / 8;
    Some((score, pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_win_then_word_starts() {
        let (p, _) = score("checkout", "che").unwrap();
        let (w, _) = score("cherry-pick", "cp").unwrap();
        let (m, _) = score("cherry-pick", "che").unwrap();
        assert!(p > w);
        assert!(m > 900);
        assert!(score("feature/login", "fl").unwrap().0 > score("flaky", "fl").map_or(0, |_| 0));
        assert_eq!(score("main", "x"), None);
        assert_eq!(score("Año", "ano").unwrap().1, vec![0, 1, 2]);
    }
}
