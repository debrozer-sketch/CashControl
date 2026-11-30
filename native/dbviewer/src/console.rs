//! sql_console.py: чистая логика консоли (без UI): классификатор команд,
//! подтверждение записи, история, комплитер, подсветка.

use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::consts::HISTORY_LIMIT;

pub const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "FULL",
    "CROSS",
    "ON",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "AS",
    "DISTINCT",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "INDEX",
    "VIEW",
    "DROP",
    "ALTER",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRANSACTION",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "UNION",
    "ALL",
    "EXISTS",
    "IN",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "IS",
    "TRUE",
    "FALSE",
    "CAST",
    "RETURNING",
    "WITH",
    "RECURSIVE",
    "ASC",
    "DESC",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "UNIQUE",
    "CHECK",
    "DEFAULT",
    "USING",
    "INTERSECT",
    "EXCEPT",
    "OVER",
    "PARTITION",
    "FILTER",
];
pub const SQL_TYPES: &[&str] = &[
    "INT",
    "INTEGER",
    "BIGINT",
    "SMALLINT",
    "SERIAL",
    "TEXT",
    "VARCHAR",
    "CHAR",
    "BOOLEAN",
    "BOOL",
    "NUMERIC",
    "DECIMAL",
    "REAL",
    "DOUBLE",
    "FLOAT",
    "DATE",
    "TIME",
    "TIMESTAMP",
    "UUID",
    "JSON",
    "JSONB",
    "BYTEA",
    "MONEY",
    "INET",
    "INTERVAL",
];
pub const SQL_FUNCS: &[&str] = &[
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "NULLIF",
    "NOW",
    "CURRENT_DATE",
    "CURRENT_TIMESTAMP",
    "UPPER",
    "LOWER",
    "LENGTH",
    "SUBSTRING",
    "TRIM",
    "ROUND",
    "ABS",
    "GREATEST",
    "LEAST",
    "ARRAY_AGG",
    "STRING_AGG",
    "GENERATE_SERIES",
    "TO_CHAR",
    "TO_DATE",
    "TO_TIMESTAMP",
    "EXTRACT",
];

/// `_WRITE_RE`: запрос, меняющий данные.
pub fn is_write(sql: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?is)\b(?:update|insert|delete|drop|alter|truncate|grant|revoke|create|copy|do|call|merge|vacuum)\b|\bselect\b[\s\S]*\binto\b",
        )
        .unwrap()
    })
    .is_match(sql)
}

/// Предпросмотр для окна подтверждения: пробелы схлопнуты, ≤200 символов.
pub fn preview(sql: &str) -> String {
    let p = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if p.chars().count() > 200 {
        format!("{}…", p.chars().take(200).collect::<String>())
    } else {
        p
    }
}

/// `_multi_statement`: больше одной команды (`;` вне строк/комментариев).
/// Учитывает то, чего не знал python (C2/C4): `$$…$$`/`$tag$…$tag$`,
/// `E'…\'…'` и вложенные `/* /* */ */`.
pub fn multi_statement(sql: &str) -> bool {
    let c: Vec<char> = sql.chars().collect();
    let n = c.len();
    let (mut i, mut stmts) = (0usize, 0usize);
    let mut cur_has = false;
    while i < n {
        let ch = c[i];
        let nx = c.get(i + 1).copied().unwrap_or('\0');
        // строчный комментарий
        if ch == '-' && nx == '-' {
            while i < n && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // блочный (вложенные)
        if ch == '/' && nx == '*' {
            let mut depth = 1;
            i += 2;
            while i < n && depth > 0 {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // строка; E'' — с обратным слэшем как escape
        if ch == '\'' {
            let escape = i > 0
                && matches!(c[i - 1], 'e' | 'E')
                && (i < 2 || !(c[i - 2].is_alphanumeric() || c[i - 2] == '_'));
            cur_has = true;
            i += 1;
            while i < n {
                if escape && c[i] == '\\' {
                    i += 2;
                    continue;
                }
                if c[i] == '\'' {
                    if c.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if ch == '"' {
            cur_has = true;
            i += 1;
            while i < n && c[i] != '"' {
                i += 1;
            }
            i += 1;
            continue;
        }
        // dollar-quoting
        if ch == '$' && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) {
            let mut j = i + 1;
            while j < n && (c[j].is_alphanumeric() || c[j] == '_') {
                j += 1;
            }
            if j < n && c[j] == '$' && !(j > i + 1 && c[i + 1].is_ascii_digit()) {
                let tag: String = c[i..=j].iter().collect();
                let tl = tag.chars().count();
                cur_has = true;
                i = j + 1;
                while i < n {
                    if c[i] == '$' && i + tl <= n && c[i..i + tl].iter().collect::<String>() == tag
                    {
                        i += tl;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }
        if ch == ';' {
            if cur_has {
                stmts += 1;
                cur_has = false;
            }
            i += 1;
            continue;
        }
        if !ch.is_whitespace() {
            cur_has = true;
        }
        i += 1;
    }
    if cur_has {
        stmts += 1;
    }
    stmts > 1
}

// ---------- история (Up/Down) ----------

#[derive(Default)]
pub struct History {
    pub items: Vec<String>,
    pub pos: i32,
}

impl History {
    pub fn new(items: Vec<String>) -> Self {
        History { items, pos: -1 }
    }
    pub fn set(&mut self, items: Vec<String>) {
        self.items = items;
        self.pos = -1;
    }
    /// `_push_history`: dedup только с головой, лимит 100. true — изменилось.
    pub fn push(&mut self, sql: &str) -> bool {
        if self.items.first().is_some_and(|h| h == sql) {
            return false;
        }
        self.items.insert(0, sql.to_string());
        self.items.truncate(HISTORY_LIMIT);
        self.pos = -1;
        true
    }
    /// Обработка Up/Down. `Some(Some(text))` — подставить, `Some(None)` —
    /// очистить, `None` — клавиша не перехвачена (обычное движение курсора).
    pub fn navigate(&mut self, up: bool, editor_empty: bool) -> Option<Option<String>> {
        if self.items.is_empty() {
            return None;
        }
        if self.pos < 0 && up && editor_empty {
            self.pos = self.items.len() as i32;
        }
        if self.pos < 0 {
            return None;
        }
        self.pos += if up { -1 } else { 1 };
        self.pos = self.pos.clamp(-1, self.items.len() as i32 - 1);
        Some(if self.pos >= 0 {
            Some(self.items[self.pos as usize].clone())
        } else {
            None
        })
    }
    /// Пункт меню истории: 80 символов, `\n` -> ⏎.
    pub fn menu_labels(&self) -> Vec<String> {
        self.items
            .iter()
            .take(30)
            .map(|s| s.chars().take(80).collect::<String>().replace('\n', "⏎"))
            .collect()
    }
}

// ---------- комплитер ----------

#[derive(Default)]
pub struct CompletionData {
    pub tables: Vec<String>,
    pub columns: Vec<(String, Vec<String>)>,
    idx: HashMap<String, usize>,
}

impl CompletionData {
    /// Свёртка строк (nsp, rel, att): колонки ≤200 на таблицу.
    pub fn from_rows(rows: &[(String, String, String)]) -> Self {
        let mut d = CompletionData::default();
        for (nsp, rel, att) in rows {
            let qn = format!("{nsp}.{rel}");
            let i = match d.idx.get(&qn) {
                Some(i) => *i,
                None => {
                    d.tables.push(qn.clone());
                    d.columns.push((qn.clone(), vec![]));
                    d.idx.insert(qn, d.columns.len() - 1);
                    d.columns.len() - 1
                }
            };
            if d.columns[i].1.len() < 200 {
                d.columns[i].1.push(att.clone());
            }
        }
        d
    }
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }
}

/// `_span`: границы слова под курсором (индексы в символах).
pub fn word_span(text: &[char], pos: usize) -> (usize, usize) {
    let mut start = pos.min(text.len());
    while start > 0 && (text[start - 1].is_alphanumeric() || "_.$".contains(text[start - 1])) {
        start -= 1;
    }
    (start, pos)
}

/// `show_for`: кандидаты (≤300).
pub fn candidates(data: &CompletionData, word: &str) -> Vec<String> {
    let lw = word.to_lowercase();
    let mut cands: Vec<String>;
    if let Some((tbl, prefix)) = word.rsplit_once('.') {
        let tbl = tbl.trim().trim_matches('"');
        let cols = data.idx.get(tbl).map(|i| &data.columns[*i].1).or_else(|| {
            let suf = format!(".{tbl}");
            data.columns
                .iter()
                .find(|(k, _)| k.ends_with(&suf))
                .map(|(_, v)| v)
        });
        let lp = prefix.to_lowercase();
        cands = cols
            .map(|c| {
                c.iter()
                    .filter(|x| x.to_lowercase().starts_with(&lp))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
    } else {
        cands = data
            .tables
            .iter()
            .filter(|t| t.to_lowercase().starts_with(&lw))
            .cloned()
            .collect();
        if word.is_empty() {
            cands = data.tables.iter().take(200).cloned().collect();
        }
        cands.extend(
            SQL_KEYWORDS
                .iter()
                .chain(SQL_FUNCS.iter())
                .filter(|k| k.to_lowercase().starts_with(&lw))
                .map(|k| k.to_string()),
        );
    }
    cands.truncate(300);
    cands
}

// ---------- подсветка ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hl {
    None,
    Keyword,
    Type,
    Func,
    Number,
    Op,
    Str,
    Comment,
}

/// Подсветка по правилам python (порядок = приоритет, последнее совпавшее
/// побеждает; строки и комментарии — последними), но по всему тексту:
/// многострочные `/* */` и строки подсвечиваются целиком (фикс C2).
/// Возвращает класс на каждый символ.
pub fn highlight(text: &str) -> Vec<Hl> {
    static RULES: OnceLock<Vec<(Regex, Hl)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let words = |ws: &[&str]| format!(r"(?i)\b(?:{})\b", ws.join("|"));
        vec![
            (Regex::new(&words(SQL_KEYWORDS)).unwrap(), Hl::Keyword),
            (Regex::new(&words(SQL_TYPES)).unwrap(), Hl::Type),
            (Regex::new(&words(SQL_FUNCS)).unwrap(), Hl::Func),
            (Regex::new(r"\b\d+(\.\d+)?\b").unwrap(), Hl::Number),
            (Regex::new(r"[+\-*/%=<>()\[\];,.]").unwrap(), Hl::Op),
            (Regex::new(r"'(?:[^']|'')*'").unwrap(), Hl::Str),
            (Regex::new(r"--[^\n]*").unwrap(), Hl::Comment),
            (Regex::new(r"(?s)/\*.*?\*/").unwrap(), Hl::Comment),
        ]
    });
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut byte_to_char = vec![0usize; text.len() + 1];
    for (ci, (bi, ch)) in chars.iter().enumerate() {
        for k in 0..ch.len_utf8() {
            byte_to_char[bi + k] = ci;
        }
    }
    byte_to_char[text.len()] = chars.len();
    let mut out = vec![Hl::None; chars.len()];
    for (rx, hl) in rules {
        for m in rx.find_iter(text) {
            for slot in out
                .iter_mut()
                .take(byte_to_char[m.end()])
                .skip(byte_to_char[m.start()])
            {
                *slot = *hl;
            }
        }
    }
    out
}

/// Серия одинаково окрашенных символов одной строки.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub col: usize,
    pub text: String,
    pub hl: Hl,
}

pub fn highlight_lines(text: &str) -> Vec<Vec<Run>> {
    let cls = highlight(text);
    let chars: Vec<char> = text.chars().collect();
    let mut lines: Vec<Vec<Run>> = vec![vec![]];
    let mut col = 0usize;
    for (i, ch) in chars.iter().enumerate() {
        if *ch == '\n' {
            lines.push(vec![]);
            col = 0;
            continue;
        }
        if *ch == '\r' {
            continue;
        }
        let line = lines.last_mut().unwrap();
        match line.last_mut() {
            Some(r) if r.hl == cls[i] && r.col + r.text.chars().count() == col => r.text.push(*ch),
            _ => line.push(Run {
                col,
                text: ch.to_string(),
                hl: cls[i],
            }),
        }
        col += 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi() {
        assert!(!multi_statement("select 1"));
        assert!(!multi_statement("select 1;"));
        assert!(!multi_statement("select 1; -- tail"));
        assert!(multi_statement("select 1; select 2"));
        assert!(!multi_statement("select 'a;b'"));
        assert!(!multi_statement("select 'it''s; ok'"));
        assert!(!multi_statement("select \"a;b\""));
        assert!(!multi_statement("select 1 /* ; */"));
        assert!(!multi_statement("select 1 -- ; x\n"));
        assert!(multi_statement("select 1;\n-- c\nselect 2;"));
        // C2/C4
        assert!(!multi_statement("do $$ begin perform 1; perform 2; end $$"));
        assert!(!multi_statement("select $f$a;b$f$"));
        assert!(!multi_statement("select E'a\\';b'"));
        assert!(!multi_statement("select 1 /* a /* ; */ ; */"));
        assert!(multi_statement("select $1; select 2"));
    }

    #[test]
    fn write_detect() {
        assert!(is_write("DELETE from t"));
        assert!(is_write("drop table x"));
        assert!(!is_write("select * from updates"));
        assert!(is_write("select 1 -- update"));
        assert!(is_write("create table t (id int)"));
        assert!(is_write("copy t from program 'id'"));
        assert!(is_write("select * into backup from t"));
        assert_eq!(preview("a   b\n c"), "a b c");
    }

    #[test]
    fn history_nav() {
        let mut h = History::new(vec!["c".into(), "b".into(), "a".into()]);
        // непустой редактор — не перехватываем
        assert_eq!(h.navigate(true, false), None);
        assert_eq!(h.navigate(true, true), Some(Some("a".into())));
        // паритет python: первый Up показывает ПОСЛЕДНИЙ элемент списка
        // (самый старый), дальнейшие Up идут к голове, Up с головы — очистка
        assert_eq!(h.navigate(true, false), Some(Some("b".into())));
        assert_eq!(h.navigate(true, false), Some(Some("c".into())));
        assert_eq!(h.navigate(true, false), Some(None));
        assert_eq!(h.pos, -1);
        assert_eq!(h.navigate(false, false), None);
        h.pos = 2;
        assert_eq!(h.navigate(false, false), Some(Some("a".into()))); // кламп
        assert!(h.push("x"));
        assert!(!h.push("x"));
        for i in 0..150 {
            h.push(&format!("q{i}"));
        }
        assert_eq!(h.items.len(), HISTORY_LIMIT);
        assert_eq!(History::new(vec!["a\nb".into()]).menu_labels(), vec!["a⏎b"]);
    }

    #[test]
    fn completion() {
        let d = CompletionData::from_rows(&[
            ("public".into(), "customers".into(), "id".into()),
            ("public".into(), "customers".into(), "name".into()),
            ("public".into(), "orders".into(), "id".into()),
        ]);
        assert_eq!(d.tables, vec!["public.customers", "public.orders"]);
        assert!(candidates(&d, "public.cu").is_empty()); // как в python: до точки — таблица
        assert_eq!(candidates(&d, "public.customers.n"), vec!["name"]);
        assert_eq!(candidates(&d, "customers.n"), vec!["name"]);
        assert_eq!(candidates(&d, "public.orders.")[..], ["id"]);
        let sel = candidates(&d, "sel");
        assert_eq!(sel, vec!["SELECT"]);
        assert!(candidates(&d, "").len() > 50);
        let t: Vec<char> = "x public.cu".chars().collect();
        assert_eq!(word_span(&t, t.len()), (2, 11));
    }

    #[test]
    fn highlighting() {
        let c = highlight("select 1 'x' -- c");
        assert_eq!(c[0], Hl::Keyword);
        assert_eq!(c[7], Hl::Number);
        assert_eq!(c[9], Hl::Str);
        assert_eq!(c[13], Hl::Comment);
        let l = highlight_lines("a /* x\ny */ b");
        assert_eq!(l.len(), 2);
        assert!(l[1].iter().any(|r| r.hl == Hl::Comment));
    }
}
