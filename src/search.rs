use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppEntry {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub enum SearchResultKind {
    Window { hwnd_raw: isize, subtitle: String },
    App { path: PathBuf },
    Calculator { expression: String, result: String },
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub title: String,
    pub kind: SearchResultKind,
    pub score: i32,
}

pub fn index_start_menu_apps() -> Vec<AppEntry> {
    let mut roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    let mut entries = Vec::new();
    for root in roots {
        collect_shortcuts(&root, 0, &mut entries);
    }

    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    entries
}

fn collect_shortcuts(dir: &Path, depth: usize, out: &mut Vec<AppEntry>) {
    if depth > 4 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let lower = stem.to_lowercase();
                    if lower.contains("uninstall") || lower.contains("readme") || lower.contains("help") {
                        continue;
                    }
                    out.push(AppEntry {
                        name: stem.to_string(),
                        path,
                    });
                }
            }
        }
    }
}

pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let c = candidate.to_lowercase();
    if c == q {
        return Some(1000);
    }
    if c.starts_with(&q) {
        return Some(850 - (c.len() as i32 - q.len() as i32).min(200));
    }
    if let Some(pos) = c.find(&q) {
        return Some(650 - (pos as i32 * 4).min(250));
    }
    // Subsequence match
    let mut qi = q.chars().peekable();
    let mut consecutive = 0;
    let mut score = 200;
    for ch in c.chars() {
        if qi.peek() == Some(&ch) {
            qi.next();
            consecutive += 1;
            score += 12 + consecutive * 6;
        } else {
            consecutive = 0;
        }
    }
    if qi.peek().is_none() {
        Some(score)
    } else {
        None
    }
}

pub fn search_all(
    query: &str,
    windows: &[(isize, String, String)],
    apps: &[AppEntry],
) -> Vec<SearchResult> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }

    let mut results = Vec::new();

    // 1. Live math expression evaluation (GNOME Shell calculator provider)
    if let Some(val) = eval_math(q) {
        let formatted = if (val - val.round()).abs() < 1e-9 && val.abs() < 1e15 {
            format!("{}", val.round() as i64)
        } else {
            format!("{:.6}", val)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string()
        };
        results.push(SearchResult {
            title: format!("= {}", formatted),
            kind: SearchResultKind::Calculator {
                expression: q.to_string(),
                result: formatted,
            },
            score: 1200,
        });
    }

    // 2. Open windows (prioritized slightly above launching new apps)
    for (hwnd_raw, title, proc_name) in windows {
        let best = fuzzy_score(q, title)
            .into_iter()
            .chain(fuzzy_score(q, proc_name))
            .max();
        if let Some(s) = best {
            results.push(SearchResult {
                title: title.clone(),
                kind: SearchResultKind::Window {
                    hwnd_raw: *hwnd_raw,
                    subtitle: format!("Running window • {}", proc_name),
                },
                score: s + 80,
            });
        }
    }

    // 3. Installed Start Menu apps
    for app in apps {
        if let Some(s) = fuzzy_score(q, &app.name) {
            results.push(SearchResult {
                title: app.name.clone(),
                kind: SearchResultKind::App {
                    path: app.path.clone(),
                },
                score: s,
            });
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score));
    results.truncate(8);
    results
}

/// Safe recursive-descent arithmetic parser supporting +, -, *, /, %, ^, and parentheses.
pub fn eval_math(input: &str) -> Option<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Require at least one operator so plain numbers don't trigger calculator mode
    if !trimmed.chars().any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^')) {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | '*' | '/' | '%' | '^' | '(' | ')' | ' '))
    {
        return None;
    }

    let bytes: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let mut pos = 0;
    let val = parse_expr(&bytes, &mut pos)?;
    if pos == bytes.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

fn parse_expr(s: &[char], pos: &mut usize) -> Option<f64> {
    let mut left = parse_term(s, pos)?;
    while *pos < s.len() {
        match s[*pos] {
            '+' => {
                *pos += 1;
                left += parse_term(s, pos)?;
            }
            '-' => {
                *pos += 1;
                left -= parse_term(s, pos)?;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_term(s: &[char], pos: &mut usize) -> Option<f64> {
    let mut left = parse_power(s, pos)?;
    while *pos < s.len() {
        match s[*pos] {
            '*' => {
                *pos += 1;
                left *= parse_power(s, pos)?;
            }
            '/' => {
                *pos += 1;
                let r = parse_power(s, pos)?;
                if r == 0.0 {
                    return None;
                }
                left /= r;
            }
            '%' => {
                *pos += 1;
                let r = parse_power(s, pos)?;
                if r == 0.0 {
                    return None;
                }
                left %= r;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_power(s: &[char], pos: &mut usize) -> Option<f64> {
    let base = parse_unary(s, pos)?;
    if *pos < s.len() && s[*pos] == '^' {
        *pos += 1;
        let exp = parse_power(s, pos)?;
        Some(base.powf(exp))
    } else {
        Some(base)
    }
}

fn parse_unary(s: &[char], pos: &mut usize) -> Option<f64> {
    if *pos < s.len() {
        if s[*pos] == '-' {
            *pos += 1;
            return Some(-parse_unary(s, pos)?);
        } else if s[*pos] == '+' {
            *pos += 1;
            return parse_unary(s, pos);
        }
    }
    parse_primary(s, pos)
}

fn parse_primary(s: &[char], pos: &mut usize) -> Option<f64> {
    if *pos >= s.len() {
        return None;
    }
    if s[*pos] == '(' {
        *pos += 1;
        let val = parse_expr(s, pos)?;
        if *pos < s.len() && s[*pos] == ')' {
            *pos += 1;
            return Some(val);
        }
        return None;
    }
    let start = *pos;
    let mut seen_dot = false;
    while *pos < s.len() {
        let c = s[*pos];
        if c.is_ascii_digit() {
            *pos += 1;
        } else if c == '.' && !seen_dot {
            seen_dot = true;
            *pos += 1;
        } else {
            break;
        }
    }
    if *pos == start {
        return None;
    }
    let num_str: String = s[start..*pos].iter().collect();
    num_str.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_math_expressions() {
        assert_eq!(eval_math("2 + 2 * 3"), Some(8.0));
        assert_eq!(eval_math("(1920 - 80) / 2"), Some(920.0));
        assert_eq!(eval_math("2 ^ 10"), Some(1024.0));
        assert_eq!(eval_math("42"), None);
        assert_eq!(eval_math("firefox"), None);
    }

    #[test]
    fn ranks_prefix_matches_higher() {
        let exact = fuzzy_score("code", "Code").unwrap();
        let sub = fuzzy_score("code", "Visual Studio Code").unwrap();
        assert!(exact > sub);
    }
}
