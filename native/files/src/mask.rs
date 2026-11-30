//! Маски выделения в стиле WinSCP/Far: `*.log;*.txt`, `a?.dat`, исключения после `|`.

fn glob_match(pat: &[char], s: &[char]) -> bool {
    let (mut p, mut i) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while i < s.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == s[i]) {
            p += 1;
            i += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            mark = i;
            p += 1;
        } else if let Some(sp) = star {
            p = sp + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

#[derive(Clone, Debug, Default)]
pub struct Mask {
    include: Vec<Vec<char>>,
    exclude: Vec<Vec<char>>,
}

fn parse_list(s: &str) -> Vec<Vec<char>> {
    s.split([';', ','])
        .map(|x| x.trim().to_lowercase())
        .filter(|x| !x.is_empty())
        .map(|x| x.chars().collect())
        .collect()
}

impl Mask {
    /// Пустая маска или `*.*` — всё. Файлы без точки подходят под `*.*`
    /// (как в WinSCP, а не как в DOS).
    pub fn parse(text: &str) -> Mask {
        let (inc, exc) = match text.split_once('|') {
            Some((a, b)) => (a, b),
            None => (text, ""),
        };
        let mut include = parse_list(inc);
        include.retain(|p| p.iter().collect::<String>() != "*.*");
        let mut m = Mask {
            include,
            exclude: parse_list(exc),
        };
        if text.trim().is_empty() {
            m.include.clear();
        }
        m
    }

    pub fn is_match(&self, name: &str) -> bool {
        let n: Vec<char> = name.to_lowercase().chars().collect();
        if self.exclude.iter().any(|p| glob_match(p, &n)) {
            return false;
        }
        self.include.is_empty() || self.include.iter().any(|p| glob_match(p, &n))
    }
}

/// Простой фильтр списка: подстрока без учёта регистра, либо маска, если есть `*`/`?`.
pub fn filter_match(filter: &str, name: &str) -> bool {
    let f = filter.trim();
    if f.is_empty() {
        return true;
    }
    if f.contains('*') || f.contains('?') {
        return Mask::parse(f).is_match(name);
    }
    name.to_lowercase().contains(&f.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let m = Mask::parse("*.log;*.TXT");
        assert!(m.is_match("a.log") && m.is_match("B.txt") && !m.is_match("c.dat"));
        assert!(Mask::parse("").is_match("anything"));
        assert!(Mask::parse("*.*").is_match("noext"));
        assert!(Mask::parse("a?c").is_match("abc") && !Mask::parse("a?c").is_match("abbc"));
        let e = Mask::parse("*.log | old*");
        assert!(e.is_match("a.log") && !e.is_match("old.log"));
        assert!(Mask::parse("*").is_match(".hidden"));
        assert!(Mask::parse("файл*").is_match("Файл 1.txt"));
        assert!(Mask::parse("*a*b*").is_match("xxaybz"));
        assert!(!Mask::parse("*a*b*").is_match("xxbya"));
    }

    #[test]
    fn filter() {
        assert!(filter_match("", "x"));
        assert!(filter_match("LOG", "server.log"));
        assert!(filter_match("*.log", "server.log"));
        assert!(!filter_match("*.log", "server.txt"));
    }
}
