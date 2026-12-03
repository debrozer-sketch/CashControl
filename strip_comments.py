#!/usr/bin/env python3
"""Безопасное удаление комментариев из исходников (.rs, .js, .css, .html, .iss)
с сохранением строковых литералов, URL ("https://..."), атрибутов Rust (#[...]),
raw-строк Rust (r"...", r#"..."#), JS-шаблонов `...${}...` и regex-литералов.
Запуск: python strip_comments.py <путь_к_папке_проекта>
"""
import re
import sys
from pathlib import Path

SKIP_DIRS = {"target", ".git", "node_modules", "dist", "docs"}

KEYWORDS_RE = ("return", "typeof", "case", "in", "of", "new", "delete",
               "void", "do", "else", "yield", "await")


class Stripper:
    def __init__(self, text: str, lang: str):
        self.t = text
        self.n = len(text)
        self.lang = lang
        self.out = []
        self.had_comment = False
        self.line_has_code = False

    def emit(self, s: str):
        self.out.append(s)
        if "\n" in s:
            self.line_has_code = False
            self.had_comment = False
        elif not s.isspace():
            self.line_has_code = True

    def newline(self):
        if self.line_has_code or not self.had_comment:
            self.out.append("\n")
        self.line_has_code = False
        self.had_comment = False

    def scan_str(self, i, q):
        start = i
        i += 1
        while i < self.n:
            c = self.t[i]
            if c == "\\":
                i += 2
                continue
            if c == q:
                return i + 1, self.t[start:i + 1]
            i += 1
        raise ValueError(f"незакрытая строка на позиции {start}")

    def scan_raw(self, i):
        m = re.match(r"r(#*)\"", self.t[i:])
        hashes = len(m.group(1))
        start = i
        i += m.end()
        term = '"' + "#" * hashes
        j = self.t.find(term, i)
        if j < 0:
            raise ValueError(f"незакрытая raw-строка на позиции {start}")
        end = j + len(term)
        return end, self.t[start:end]

    def scan_tpl(self, i):
        """i — на открывающем бэктике. Комментарии внутри ${...} вырезаются."""
        start = i
        buf = ["`"]
        i += 1
        while i < self.n:
            c = self.t[i]
            if c == "\\":
                buf.append(self.t[i:i + 2])
                i += 2
                continue
            if c == "`":
                buf.append("`")
                return i + 1, "".join(buf)
            if c == "$" and self.t[i + 1:i + 2] == "{":
                j, code = self.scan_braces(i + 2)
                buf.append("${" + code + "}")
                i = j + 1
                continue
            buf.append(c)
            i += 1
        raise ValueError(f"незакрытый шаблон на позиции {start}")

    def scan_regex(self, i):
        start = i
        i += 1
        cls = False
        while i < self.n:
            c = self.t[i]
            if c == "\\":
                i += 2
                continue
            if c == "[":
                cls = True
            elif c == "]":
                cls = False
            elif c == "/" and not cls:
                i += 1
                while i < self.n and self.t[i].isalpha():
                    i += 1
                return i, self.t[start:i]
            elif c == "\n":
                raise ValueError(f"regex с переносом на позиции {start}")
            i += 1
        raise ValueError(f"незакрытый regex на позиции {start}")

    def is_regex_start(self, i):
        k = i - 1
        while k >= 0 and self.t[k] in " \t\n\r":
            k -= 1
        if k < 0:
            return True
        c = self.t[k]
        if c in "(=:[!&|?{;,+*%~^<>-":
            return True
        if c.isalnum() or c in "_$":
            k2 = k
            while k2 >= 0 and (self.t[k2].isalnum() or self.t[k2] in "_$"):
                k2 -= 1
            word = self.t[k2 + 1:k + 1]
            return word in KEYWORDS_RE
        return False

    def scan_braces(self, i):
        """i — сразу после '{'. Возвращает (индекс '}', код без комментариев)."""
        depth = 1
        buf = []
        while i < self.n:
            c = self.t[i]
            if c in ('"', "'") and self.lang == "js":
                j, seg = self.scan_str(i, c)
                buf.append(seg)
                i = j
                continue
            if c == "`" and self.lang == "js":
                j, seg = self.scan_tpl(i)
                buf.append(seg)
                i = j
                continue
            if c == "/" and self.t[i:i + 2] == "//":
                i = self.skip_line_comment(i)
                continue
            if c == "/" and self.t[i:i + 2] == "/*":
                i = self.skip_block_comment(i)
                continue
            if c == "/" and self.lang == "js" and self.is_regex_start(i):
                j, seg = self.scan_regex(i)
                buf.append(seg)
                i = j
                continue
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
                if depth == 0:
                    return i, "".join(buf)
            buf.append(c)
            i += 1
        raise ValueError("незакрытая фигурная скобка")

    def skip_line_comment(self, i):
        j = self.t.find("\n", i)
        self.had_comment = True
        return j if j >= 0 else self.n

    def skip_block_comment(self, i):
        j = self.t.find("*/", i)
        self.had_comment = True
        end = (j + 2) if j >= 0 else self.n
        for _ in range(self.t.count("\n", i, end)):
            self.out.append("\n")
        return end

    def run(self):
        i = 0
        rs = self.lang == "rs"
        while i < self.n:
            c = self.t[i]
            if c == "\n":
                self.newline()
                i += 1
                continue
            if c in ('"', "'") and (self.lang == "js" or c == '"'):
                j, seg = self.scan_str(i, c)
                self.emit(seg)
                i = j
                continue
            if rs and c == "'":
                m = re.match(r"'(\\.[^']*|[^\\'])'", self.t[i:])
                if m:
                    self.emit(m.group(0))
                    i += m.end()
                    continue
                self.emit(c)
                i += 1
                self.line_has_code = True
                continue
            if rs and c == "r" and re.match(r'r(#*)"', self.t[i:]):
                j, seg = self.scan_raw(i)
                self.emit(seg)
                i = j
                continue
            if c == "`" and self.lang == "js":
                j, seg = self.scan_tpl(i)
                self.emit(seg)
                i = j
                continue
            if c == "/" and self.t[i:i + 2] == "//":
                i = self.skip_line_comment(i)
                continue
            if c == "/" and self.t[i:i + 2] == "/*":
                i = self.skip_block_comment(i)
                continue
            if c == "/" and self.lang == "js" and self.is_regex_start(i):
                j, seg = self.scan_regex(i)
                self.emit(seg)
                i = j
                continue
            self.emit(c)
            i += 1
        return "".join(self.out)


def strip_c_like(text: str, lang: str = "rs") -> str:
    st = Stripper(text, lang)
    res = st.run()
    lines = [ln.rstrip() for ln in res.splitlines()]
    return "\n".join(lines) + "\n"


def strip_html(text: str) -> str:
    return re.sub(r"[ \t]*<!--.*?-->[ \t]*\n?", "", text, flags=re.DOTALL)


def strip_iss(text: str) -> str:
    lines = []
    for ln in text.splitlines():
        s = ln.lstrip()
        if s.startswith(";") or s.startswith("//"):
            continue
        lines.append(ln)
    return "\n".join(lines) + "\n"


def main():
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(".")
    changed = 0
    for path in sorted(root.rglob("*")):
        if not path.is_file() or any(p in SKIP_DIRS for p in path.parts):
            continue
        ext = path.suffix.lower()
        try:
            raw = path.read_text(encoding="utf-8")
        except Exception:
            continue
        try:
            if ext == ".rs":
                new = strip_c_like(raw, "rs")
            elif ext == ".js":
                new = strip_c_like(raw, "js")
            elif ext == ".css":
                new = strip_c_like(raw, "css")
            elif ext == ".html":
                new = strip_html(raw)
            elif ext == ".iss":
                new = strip_iss(raw)
            else:
                continue
        except ValueError as e:
            print(f"ПРОПУСК (ошибка сканера): {path}: {e}")
            continue
        if new != raw:
            path.write_text(new, encoding="utf-8")
            changed += 1
    print(f"Очищено файлов от комментариев: {changed}")


if __name__ == "__main__":
    main()
