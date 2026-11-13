use std::sync::OnceLock;

use egui::Color32;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme(dark: bool) -> &'static Theme {
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    let themes = THEMES.get_or_init(ThemeSet::load_defaults);
    &themes.themes[if dark {
        "base16-ocean.dark"
    } else {
        "InspiredGitHub"
    }]
}

/// Languages pre-highlighted by [`warm_up`], most common first.
const WARM_LANGUAGES: &[&str] = &[
    "rust", "bash", "python", "js", "json", "yaml", "go", "c", "cpp", "cs", "java", "html", "css",
    "sql",
];

/// syntect compiles each grammar's regexes on first use, which costs tens of milliseconds per
/// language. Doing that on a background thread keeps the first code block from stalling a frame.
pub fn warm_up() {
    std::thread::Builder::new()
        .name("highlight-warm-up".into())
        .spawn(|| {
            for lang in WARM_LANGUAGES {
                highlight("x = 1\n", lang, false);
            }
            theme(true);
        })
        .expect("spawn highlight warm-up");
}

fn find_syntax(lang: &str) -> Option<&'static SyntaxReference> {
    // syntect's bundled grammars predate TypeScript and use file extensions as tokens.
    let token = match lang {
        "csharp" | "c#" => "cs",
        "ts" | "typescript" | "tsx" | "jsx" | "javascript" | "mjs" => "js",
        "shell" | "zsh" | "console" => "bash",
        "yml" => "yaml",
        "jsonc" | "json5" => "json",
        "dockerfile" => "sh",
        "rs" => "rust",
        "py" => "python",
        "rb" => "ruby",
        "golang" => "go",
        "kt" | "kotlin" => "java",
        "html" | "xml" | "svg" => "html",
        other => other,
    };
    let set = syntaxes();
    set.find_syntax_by_token(token)
        .or_else(|| set.find_syntax_by_extension(token))
}

/// Splits `code` into colored runs. Returns `None` for unknown languages so the caller can
/// render plain monospace text.
pub fn highlight(code: &str, lang: &str, dark: bool) -> Option<Vec<(String, Color32)>> {
    if lang.is_empty() {
        return None;
    }
    let syntax = find_syntax(lang)?;
    let mut highlighter = HighlightLines::new(syntax, theme(dark));
    let mut runs: Vec<(String, Color32)> = Vec::new();
    for line in LinesWithEndings::from(code) {
        let ranges = highlighter.highlight_line(line, syntaxes()).ok()?;
        for (style, text) in ranges {
            let fg = style.foreground;
            let color = Color32::from_rgb(fg.r, fg.g, fg.b);
            match runs.last_mut() {
                Some((prev, prev_color)) if *prev_color == color => prev.push_str(text),
                _ => runs.push((text.to_owned(), color)),
            }
        }
    }
    Some(runs)
}
