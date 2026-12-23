//! Universal lexical code tokenizer, language canonicalizer, callout parser, and GPUI
//! syntax highlighting helpers ("Code Synaptics").
//!
//! Provides:
//! 1. SSOT language alias canonicalization (`canonical_code_language`, `has_tree_sitter_grammar`,
//!    and `register_language_aliases`) bridging 60+ aliases and case variants onto `gpui-component`'s
//!    compiled tree-sitter grammars.
//! 2. Fast, zero-dependency, UTF-8 char-boundary-safe lexical syntax tokenization (`tokenize_code_line`)
//!    mapped to `crate::theme::syntax_*()` semantic tokens for diff hunks and non-tree-sitter
//!    Markdown code blocks (`LexicalCodeBlockPlugin`).
//! 3. SSOT callout fence & GFM alert tag parsing (`CalloutVariant`, `parse_callout_fence_lang`,
//!    `parse_gfm_alert_tag`, `extract_gfm_alert_from_blockquote_source`) shared between headless
//!    preprocessing (`annotate_bare_code_fences`, `mentions.rs`) and GUI card rendering
//!    (`app::style_blocks::StyleBlockPlugin`).

use std::ops::Range;

/// Visual variant for elevated callout cards (` ```warning `, ` ```style-red `, `> [!NOTE]`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CalloutVariant {
    Note,
    Tip,
    Info,
    Warning,
    Danger,
    Success,
    Important,
    Pink,
    Gray,
    Accent,
}

impl CalloutVariant {
    /// Default header badge text when no custom title is provided on the fence or alert line.
    pub const fn default_label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Danger => "Danger",
            Self::Success => "Success",
            Self::Important => "Important",
            Self::Pink => "Highlight",
            Self::Gray => "Note",
            Self::Accent => "Callout",
        }
    }
}

/// Parse a fenced code block language tag into a [`CalloutVariant`] if it names a callout card.
///
/// Supports:
/// - Concise semantic tags (no collision with programming languages):
///   `note`, `info`, `tip`, `warning`, `warn`, `danger`, `error`, `caution`, `success`, `important`
/// - Prefixed `style-<variant>` and `callout-<variant>` tags for all semantic names plus color
///   aliases (`red`, `amber`/`yellow`/`orange`, `green`, `blue`, `purple`/`violet`, `cyan`/`teal`,
///   `pink`/`rose`/`magenta`, `gray`/`grey`/`neutral`/`muted`, `accent`/`primary`).
pub fn parse_callout_fence_lang(lang: &str) -> Option<CalloutVariant> {
    let lower = lang.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    match lower.as_str() {
        "note" => return Some(CalloutVariant::Note),
        "info" => return Some(CalloutVariant::Info),
        "tip" => return Some(CalloutVariant::Tip),
        "warning" | "warn" => return Some(CalloutVariant::Warning),
        "danger" | "error" | "caution" => return Some(CalloutVariant::Danger),
        "success" => return Some(CalloutVariant::Success),
        "important" => return Some(CalloutVariant::Important),
        _ => {}
    }

    let suffix = lower
        .strip_prefix("style-")
        .or_else(|| lower.strip_prefix("callout-"))?;
    match suffix {
        "note" => Some(CalloutVariant::Note),
        "info" | "blue" => Some(CalloutVariant::Info),
        "tip" | "cyan" | "teal" => Some(CalloutVariant::Tip),
        "warning" | "warn" | "amber" | "yellow" | "orange" => Some(CalloutVariant::Warning),
        "danger" | "error" | "caution" | "red" => Some(CalloutVariant::Danger),
        "success" | "green" => Some(CalloutVariant::Success),
        "important" | "purple" | "violet" => Some(CalloutVariant::Important),
        "pink" | "rose" | "magenta" => Some(CalloutVariant::Pink),
        "gray" | "grey" | "neutral" | "muted" => Some(CalloutVariant::Gray),
        "accent" | "primary" => Some(CalloutVariant::Accent),
        _ => None,
    }
}

/// Parse a GitHub-style alert marker tag (`NOTE`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION`,
/// `DANGER`, `INFO`, `SUCCESS`, case-insensitive) into a [`CalloutVariant`].
pub fn parse_gfm_alert_tag(tag: &str) -> Option<CalloutVariant> {
    match tag.trim().to_ascii_uppercase().as_str() {
        "NOTE" => Some(CalloutVariant::Note),
        "INFO" => Some(CalloutVariant::Info),
        "TIP" => Some(CalloutVariant::Tip),
        "IMPORTANT" => Some(CalloutVariant::Important),
        "WARNING" | "WARN" => Some(CalloutVariant::Warning),
        "CAUTION" | "DANGER" | "ERROR" => Some(CalloutVariant::Danger),
        "SUCCESS" => Some(CalloutVariant::Success),
        _ => None,
    }
}

/// Extract a GitHub-style alert callout from raw blockquote Markdown source.
///
/// Recognizes blockquotes whose first non-empty inner line begins with `[!TAG]` (optionally
/// followed by a custom title on the same line, e.g. `> [!WARNING] Breaking Change`), returning
/// `(variant, optional_custom_title, inner_body_markdown)`. Escaped `\[!TAG]` lines are ignored.
pub fn extract_gfm_alert_from_blockquote_source(
    source: &str,
) -> Option<(CalloutVariant, Option<String>, String)> {
    let mut inner_lines: Vec<&str> = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_start();
        let stripped = if let Some(after_gt) = trimmed.strip_prefix('>') {
            after_gt.strip_prefix(' ').unwrap_or(after_gt)
        } else {
            line
        };
        inner_lines.push(stripped);
    }

    let first_non_empty_ix = inner_lines.iter().position(|l| !l.trim().is_empty())?;
    let first_line = inner_lines[first_non_empty_ix].trim();
    let after_open = first_line.strip_prefix("[!")?;
    let close_ix = after_open.find(']')?;
    let tag = &after_open[..close_ix];
    let variant = parse_gfm_alert_tag(tag)?;

    let custom_title = after_open[close_ix + 1..].trim();
    let title = (!custom_title.is_empty()).then(|| custom_title.to_string());

    let mut body_lines = &inner_lines[first_non_empty_ix + 1..];
    while let Some(first) = body_lines.first() {
        if first.trim().is_empty() {
            body_lines = &body_lines[1..];
        } else {
            break;
        }
    }
    let body = body_lines.join("\n");
    Some((variant, title, body))
}

/// Canonical language names backed by `gpui-component`'s compiled `tree-sitter-languages`.
pub const TREE_SITTER_LANGUAGES: &[&str] = &[
    "astro",
    "bash",
    "c",
    "cmake",
    "cpp",
    "csharp",
    "css",
    "diff",
    "ejs",
    "elixir",
    "erb",
    "go",
    "graphql",
    "html",
    "java",
    "javascript",
    "jsdoc",
    "json",
    "kotlin",
    "lua",
    "make",
    "markdown",
    "markdown_inline",
    "php",
    "proto",
    "python",
    "ruby",
    "rust",
    "scala",
    "sql",
    "svelte",
    "swift",
    "toml",
    "tsx",
    "typescript",
    "yaml",
    "zig",
];

/// Missing aliases & uppercase variants registered onto `LanguageRegistry::singleton()`.
pub const TREE_SITTER_ALIASES: &[(&str, &str)] = &[
    // Shell
    ("sh", "bash"),
    ("zsh", "bash"),
    ("shell", "bash"),
    ("shellscript", "bash"),
    ("shell-script", "bash"),
    ("console", "bash"),
    ("fish", "bash"),
    ("ksh", "bash"),
    ("ash", "bash"),
    ("dash", "bash"),
    ("posix", "bash"),
    ("terminal", "bash"),
    ("term", "bash"),
    // Rust
    ("rs", "rust"),
    ("rustlang", "rust"),
    // TypeScript / JavaScript / JSX
    ("ts", "typescript"),
    ("mts", "typescript"),
    ("cts", "typescript"),
    ("jsx", "tsx"),
    ("js", "javascript"),
    ("mjs", "javascript"),
    ("cjs", "javascript"),
    ("es6", "javascript"),
    ("node", "javascript"),
    ("nodejs", "javascript"),
    // Python
    ("py", "python"),
    ("py3", "python"),
    ("python3", "python"),
    ("pyi", "python"),
    ("pyw", "python"),
    // C / C++ / C#
    ("h", "c"),
    ("ansi-c", "c"),
    ("c++", "cpp"),
    ("cc", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("hxx", "cpp"),
    ("h++", "cpp"),
    ("ino", "cpp"),
    ("cuda", "cpp"),
    ("cu", "cpp"),
    ("cs", "csharp"),
    ("c#", "csharp"),
    ("csx", "csharp"),
    ("dotnet", "csharp"),
    // Go / Ruby / Java / Kotlin / Swift / Scala / Elixir / Lua / Zig
    ("golang", "go"),
    ("rb", "ruby"),
    ("rake", "ruby"),
    ("gemspec", "ruby"),
    ("podspec", "ruby"),
    ("jsp", "java"),
    ("kt", "kotlin"),
    ("kts", "kotlin"),
    ("ktm", "kotlin"),
    ("swiftlang", "swift"),
    ("sc", "scala"),
    ("sbt", "scala"),
    ("ex", "elixir"),
    ("exs", "elixir"),
    ("heex", "elixir"),
    ("luau", "lua"),
    ("zon", "zig"),
    // Web / Markup / Styles
    ("htm", "html"),
    ("xhtml", "html"),
    ("xml", "html"),
    ("svg", "html"),
    ("xaml", "html"),
    ("csproj", "html"),
    ("fsproj", "html"),
    ("vbproj", "html"),
    ("plist", "html"),
    ("rss", "html"),
    ("atom", "html"),
    ("xsl", "html"),
    ("xslt", "html"),
    ("scss", "css"),
    ("sass", "css"),
    ("less", "css"),
    ("postcss", "css"),
    ("rhtml", "erb"),
    // Data / Query / Config / Docs
    ("jsonc", "json"),
    ("json5", "json"),
    ("jsonl", "json"),
    ("ndjson", "json"),
    ("geojson", "json"),
    ("webmanifest", "json"),
    ("yml", "yaml"),
    ("cargo", "toml"),
    ("gql", "graphql"),
    ("psql", "sql"),
    ("pgsql", "sql"),
    ("postgres", "sql"),
    ("postgresql", "sql"),
    ("mysql", "sql"),
    ("sqlite", "sql"),
    ("sqlite3", "sql"),
    ("tsql", "sql"),
    ("plsql", "sql"),
    ("ddl", "sql"),
    ("dml", "sql"),
    ("md", "markdown"),
    ("mdx", "markdown"),
    ("mkd", "markdown"),
    ("rmd", "markdown"),
    ("patch", "diff"),
    ("udiff", "diff"),
    ("makefile", "make"),
    ("mk", "make"),
    ("gnumake", "make"),
    ("bsdmake", "make"),
    ("cmakelists", "cmake"),
    ("protobuf", "proto"),
    ("proto2", "proto"),
    ("proto3", "proto"),
    // Common uppercase tags (in case any path bypasses fence normalization)
    ("RS", "rust"),
    ("RUST", "rust"),
    ("TS", "typescript"),
    ("TSX", "tsx"),
    ("JS", "javascript"),
    ("JSX", "tsx"),
    ("PY", "python"),
    ("PYTHON", "python"),
    ("SH", "bash"),
    ("BASH", "bash"),
    ("ZSH", "bash"),
    ("SQL", "sql"),
    ("JSON", "json"),
    ("YAML", "yaml"),
    ("YML", "yaml"),
    ("TOML", "toml"),
    ("MD", "markdown"),
    ("HTML", "html"),
    ("XML", "html"),
    ("CSS", "css"),
    ("GO", "go"),
    ("CPP", "cpp"),
    ("C++", "cpp"),
    ("CS", "csharp"),
    ("JAVA", "java"),
    ("DIFF", "diff"),
];

/// Single source of truth normalizing a Markdown code-fence language tag (case-insensitive)
/// to its canonical language identifier.
///
/// Maps 60+ tree-sitter aliases onto `gpui-component`'s canonical grammar names and normalizes
/// major non-tree-sitter languages (`dockerfile`, `powershell`, `hcl`, `nix`, `ini`, `batch`,
/// `dart`, `haskell`, `perl`, `latex`, `groovy`, `solidity`, `nginx`, `r`, `ocaml`, `clojure`,
/// `fsharp`, `erlang`, `objc`, `http`, etc.) for [`LexicalCodeBlockPlugin`].
pub fn canonical_code_language(tag: &str) -> String {
    let trimmed = tag.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        return "text".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        // Plain text
        "text" | "plain" | "plaintext" | "txt" | "raw" | "output" | "log" => "text".to_string(),
        // Tree-sitter backed canonicals + aliases
        "bash" | "sh" | "zsh" | "shell" | "shellscript" | "shell-script" | "console" | "fish"
        | "ksh" | "ash" | "dash" | "posix" | "terminal" | "term" => "bash".to_string(),
        "rust" | "rs" | "rustlang" => "rust".to_string(),
        "typescript" | "ts" | "mts" | "cts" => "typescript".to_string(),
        "tsx" | "jsx" => "tsx".to_string(),
        "javascript" | "js" | "mjs" | "cjs" | "es6" | "node" | "nodejs" => "javascript".to_string(),
        "python" | "py" | "py3" | "python3" | "pyi" | "pyw" => "python".to_string(),
        "c" | "h" | "ansi-c" => "c".to_string(),
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "h++" | "ino" | "cuda" | "cu" => {
            "cpp".to_string()
        }
        "csharp" | "cs" | "c#" | "csx" | "dotnet" => "csharp".to_string(),
        "go" | "golang" => "go".to_string(),
        "ruby" | "rb" | "rake" | "gemspec" | "podspec" => "ruby".to_string(),
        "java" | "jsp" => "java".to_string(),
        "kotlin" | "kt" | "kts" | "ktm" => "kotlin".to_string(),
        "swift" | "swiftlang" => "swift".to_string(),
        "scala" | "sc" | "sbt" => "scala".to_string(),
        "elixir" | "ex" | "exs" | "heex" => "elixir".to_string(),
        "php" | "php3" | "php4" | "php5" | "phtml" => "php".to_string(),
        "lua" | "luau" => "lua".to_string(),
        "zig" | "zon" => "zig".to_string(),
        "html" | "htm" | "xhtml" | "xml" | "svg" | "xaml" | "csproj" | "fsproj" | "vbproj"
        | "plist" | "rss" | "atom" | "xsl" | "xslt" => "html".to_string(),
        "css" | "scss" | "sass" | "less" | "postcss" => "css".to_string(),
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "webmanifest" => {
            "json".to_string()
        }
        "yaml" | "yml" => "yaml".to_string(),
        "toml" | "cargo" => "toml".to_string(),
        "sql" | "psql" | "pgsql" | "postgres" | "postgresql" | "mysql" | "sqlite" | "sqlite3"
        | "tsql" | "plsql" | "ddl" | "dml" => "sql".to_string(),
        "graphql" | "gql" => "graphql".to_string(),
        "markdown" | "md" | "mdx" | "mkd" | "rmd" => "markdown".to_string(),
        "markdown_inline" | "markdown-inline" => "markdown_inline".to_string(),
        "diff" | "patch" | "udiff" => "diff".to_string(),
        "make" | "makefile" | "mk" | "gnumake" | "bsdmake" => "make".to_string(),
        "cmake" | "cmakelists" => "cmake".to_string(),
        "proto" | "protobuf" | "proto2" | "proto3" => "proto".to_string(),
        "erb" | "rhtml" => "erb".to_string(),
        // Non-tree-sitter major languages (rendered via LexicalCodeBlockPlugin)
        "dockerfile" | "docker" | "containerfile" => "dockerfile".to_string(),
        "powershell" | "ps1" | "psm1" | "psd1" | "pwsh" | "posh" => "powershell".to_string(),
        "hcl" | "terraform" | "tf" | "tfvars" => "hcl".to_string(),
        "nix" | "nixos" => "nix".to_string(),
        "ini" | "env" | "dotenv" | "conf" | "cfg" | "config" | "properties" | "editorconfig"
        | "gitconfig" | "systemd" | "service" => "ini".to_string(),
        "batch" | "bat" | "cmd" | "dos" | "dosbatch" => "batch".to_string(),
        "dart" | "flutter" => "dart".to_string(),
        "haskell" | "hs" | "lhs" => "haskell".to_string(),
        "perl" | "pl" | "pm" | "raku" => "perl".to_string(),
        "latex" | "tex" | "bib" | "bibtex" => "latex".to_string(),
        "groovy" | "gradle" | "jenkinsfile" => "groovy".to_string(),
        "solidity" | "sol" => "solidity".to_string(),
        "nginx" | "nginxconf" => "nginx".to_string(),
        "r" | "rlang" | "rmarkdown" => "r".to_string(),
        "ocaml" | "ml" | "mli" | "reason" | "rescript" => "ocaml".to_string(),
        "clojure" | "clj" | "cljs" | "cljc" | "edn" => "clojure".to_string(),
        "fsharp" | "fs" | "f#" | "fsi" | "fsx" => "fsharp".to_string(),
        "erlang" | "erl" | "hrl" => "erlang".to_string(),
        "objc" | "objective-c" | "objectivec" | "obj-c" | "mm" | "m" => "objc".to_string(),
        "http" | "rest" | "curl" => "http".to_string(),
        "asm" | "assembly" | "nasm" | "x86asm" | "armasm" | "s" => "asm".to_string(),
        "vhdl" | "verilog" | "sv" | "systemverilog" => "vhdl".to_string(),
        "julia" | "jl" => "julia".to_string(),
        "nim" | "nimrod" => "nim".to_string(),
        "crystal" | "cr" => "crystal".to_string(),
        "v" | "vlang" => "v".to_string(),
        "gleam" => "gleam".to_string(),
        "typst" | "typ" => "typst".to_string(),
        "wgsl" | "glsl" | "hlsl" | "shader" | "vert" | "frag" => "wgsl".to_string(),
        "csv" | "tsv" => "csv".to_string(),
        "regex" | "regexp" => "regex".to_string(),
        _ => lower,
    }
}

/// Returns `true` if `lang` (or its canonical form) has a compiled tree-sitter grammar
/// in `gpui-component`'s `LanguageRegistry`.
pub fn has_tree_sitter_grammar(lang: &str) -> bool {
    let canonical = canonical_code_language(lang);
    TREE_SITTER_LANGUAGES.contains(&canonical.as_str())
}

/// Registers all missing language aliases and uppercase variants onto
/// `gpui_component::highlighter::LanguageRegistry::singleton()` once per process.
#[cfg(feature = "gui")]
pub fn register_language_aliases() {
    static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    REGISTERED.get_or_init(|| {
        let registry = gpui_component::highlighter::LanguageRegistry::singleton();
        for &(alias, canonical) in TREE_SITTER_ALIASES {
            if let Some(cfg) = registry.language(canonical) {
                registry.register(alias, &cfg);
            }
        }
    });
}

/// Semantic syntax token categories mapped to Chamber's 14 syntax theme tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxTokenKind {
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Operator,
    Attribute,
    Variable,
    VariableSpecial,
    Constant,
    Punctuation,
}

const KEYWORDS: &[&str] = &[
    // Rust
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "static", "struct", "trait", "type", "unsafe", "use", "where",
    "while", "yield",
    // Python / JS / TS / Go / Shell / C / SQL
    "class", "def", "del", "elif", "except", "export", "extends", "finally", "from", "func",
    "function", "global", "go", "import", "interface", "is", "lambda", "namespace", "new",
    "nonlocal", "not", "or", "package", "pass", "raise", "readonly", "select", "switch", "case",
    "default", "defer", "do", "done", "fi", "then", "throw", "try", "typeof", "var", "void",
    "with", "and",
    // PowerShell / HCL / Terraform / Nix / Batch
    "param", "foreach", "elseif", "catch", "begin", "process", "end", "filter", "resource",
    "data", "variable", "output", "locals", "module", "provider", "terraform", "backend",
    "inherit", "rec", "builtins", "echo", "set", "setlocal", "endlocal", "goto", "call",
    // Dart / Groovy / Kotlin / Solidity / ObjC
    "final", "late", "required", "implements", "mixin", "abstract", "override", "factory",
    "pragma", "contract", "library", "mapping", "memory", "storage", "calldata", "payable",
    "view", "pure", "event", "emit", "modifier", "returns", "constructor", "external",
    "internal", "public", "private", "protected", "virtual", "throws",
    // Haskell / OCaml / F# / Erlang / Clojure / Perl / R / Nginx
    "newtype", "deriving", "instance", "of", "open", "fun", "val", "receive", "after", "spawn",
    "defn", "defmacro", "ns", "require", "my", "our", "sub", "strict", "warnings", "server",
    "location", "upstream", "http", "events", "proxy_pass", "listen", "root", "index",
];

const DOCKERFILE_INSTRUCTIONS: &[&str] = &[
    "FROM", "RUN", "CMD", "COPY", "ADD", "ENV", "ARG", "WORKDIR", "EXPOSE", "ENTRYPOINT",
    "VOLUME", "USER", "LABEL", "HEALTHCHECK", "SHELL", "STOPSIGNAL", "ONBUILD", "AS",
];

const HTTP_VERBS: &[&str] = &[
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT", "TRACE",
];

const SPECIAL_VARS: &[&str] = &["self", "Self", "super", "this"];

const CONSTANTS: &[&str] = &[
    "true", "false", "True", "False", "None", "Some", "Ok", "Err", "null", "undefined", "nil",
    "NaN", "Infinity", "TRUE", "FALSE", "NULL", "NA",
];

fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

fn is_special_var(word: &str) -> bool {
    SPECIAL_VARS.contains(&word)
}

fn is_builtin_constant(word: &str) -> bool {
    CONSTANTS.contains(&word)
}

fn is_screaming_constant(word: &str) -> bool {
    word.len() >= 2
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Resolves a filename or bare language tag into a normalized language key for `tokenize_code_line`.
fn resolve_hint_lang(file_hint: Option<&str>) -> String {
    let Some(hint) = file_hint.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let path = std::path::Path::new(hint);
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        return canonical_code_language(ext);
    }
    let leaf = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(hint);
    canonical_code_language(leaf)
}

/// Tokenizes a single line of source code into non-overlapping `(Range<usize>, SyntaxTokenKind)`
/// spans guaranteed to lie on valid UTF-8 character boundaries.
///
/// `file_hint` accepts either a file path (`"src/main.rs"`, `"Dockerfile"`, `"deploy.ps1"`)
/// or a canonical/aliased language tag (`"dockerfile"`, `"powershell"`, `"hcl"`, `"nix"`, etc.).
pub fn tokenize_code_line(
    line: &str,
    file_hint: Option<&str>,
) -> Vec<(Range<usize>, SyntaxTokenKind)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return out;
    }

    let lang = resolve_hint_lang(file_hint);
    let is_hash_comment_lang = matches!(
        lang.as_str(),
        "python"
            | "bash"
            | "toml"
            | "yaml"
            | "ruby"
            | "perl"
            | "dockerfile"
            | "powershell"
            | "hcl"
            | "nix"
            | "ini"
            | "nginx"
            | "r"
            | "julia"
            | "nim"
            | "crystal"
            | "make"
            | "cmake"
    );
    let is_dash_comment_lang = matches!(lang.as_str(), "sql" | "lua" | "haskell" | "vhdl");
    let is_semi_comment_lang = matches!(lang.as_str(), "ini" | "clojure" | "asm");
    let is_percent_comment_lang = matches!(lang.as_str(), "latex" | "erlang");
    let is_batch_lang = lang == "batch";
    let is_dockerfile_lang = lang == "dockerfile";
    let is_http_lang = lang == "http";
    let is_ini_lang = lang == "ini";
    let is_latex_lang = lang == "latex";

    // Batch `REM ` or `::` whole-line comments
    if is_batch_lang {
        let trimmed = line.trim_start();
        let lead = len - trimmed.len();
        if trimmed.starts_with("::")
            || trimmed
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case("rem"))
                && trimmed
                    .as_bytes()
                    .get(3)
                    .map_or(true, |b| b.is_ascii_whitespace())
        {
            out.push((lead..len, SyntaxTokenKind::Comment));
            return out;
        }
    }

    // INI / TOML `[section]` headers
    if is_ini_lang {
        let trimmed = line.trim_start();
        let lead = len - trimmed.len();
        if trimmed.starts_with('[') {
            if let Some(close) = trimmed.find(']') {
                out.push((lead..lead + close + 1, SyntaxTokenKind::Attribute));
                return out;
            }
        }
    }

    let mut i = 0;
    while i < len {
        // Ensure `i` is always at a UTF-8 char boundary.
        if !line.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let b = bytes[i];

        // Skip whitespace.
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comments: `//`
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            out.push((i..len, SyntaxTokenKind::Comment));
            break;
        }

        // Dash line comments: `--` (SQL, Lua, Haskell, VHDL)
        if is_dash_comment_lang && i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            out.push((i..len, SyntaxTokenKind::Comment));
            break;
        }

        // Semicolon line comments: `;` (INI, Clojure, Assembly)
        if is_semi_comment_lang && b == b';' {
            out.push((i..len, SyntaxTokenKind::Comment));
            break;
        }

        // Percent line comments: `%` (LaTeX, Erlang)
        if is_percent_comment_lang && b == b'%' {
            out.push((i..len, SyntaxTokenKind::Comment));
            break;
        }

        // Block comments: `/* ... */`
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < len { i + 2 } else { len };
            out.push((start..i, SyntaxTokenKind::Comment));
            continue;
        }

        // LaTeX `\command` macros
        if is_latex_lang && b == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push((start..i, SyntaxTokenKind::Keyword));
            continue;
        }

        // Shell / PowerShell / Perl / PHP `$var` or `${var}`
        if b == b'$' && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_' || bytes[i + 1] == b'{') {
            let start = i;
            i += 1;
            if bytes[i] == b'{' {
                while i < len && bytes[i] != b'}' {
                    i += line[i..].chars().next().map_or(1, char::len_utf8);
                }
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b':') {
                    i += 1;
                }
            }
            out.push((start..i, SyntaxTokenKind::VariableSpecial));
            continue;
        }

        // Rust attributes `#[...]` / `#![...]` or hash comments `# ...`
        if b == b'#' {
            if i + 1 < len && (bytes[i + 1] == b'[' || (bytes[i + 1] == b'!' && i + 2 < len && bytes[i + 2] == b'[')) {
                let start = i;
                let mut depth = 0usize;
                while i < len {
                    if bytes[i] == b'[' {
                        depth += 1;
                    } else if bytes[i] == b']' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += line[i..].chars().next().map_or(1, char::len_utf8);
                }
                out.push((start..i, SyntaxTokenKind::Attribute));
                continue;
            } else if is_hash_comment_lang || i == 0 || bytes[i - 1].is_ascii_whitespace() {
                if is_hash_comment_lang || (i + 1 < len && bytes[i + 1] == b' ') {
                    out.push((i..len, SyntaxTokenKind::Comment));
                    break;
                }
            }
        }

        // Decorators / Mentions / ObjC directives `@ident`
        if b == b'@' && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.')) {
                i += 1;
            }
            out.push((start..i, SyntaxTokenKind::Attribute));
            continue;
        }

        // String literals: `"..."`, `'...'` (excluding Rust lifetimes like `'a`), or `` `...` ``
        if b == b'"' || b == b'`' || b == b'\'' {
            if b == b'\'' {
                let rest = &line[i + 1..];
                let ident_len: usize = rest
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    .count();
                if ident_len > 0 && (i + 1 + ident_len >= len || bytes[i + 1 + ident_len] != b'\'') {
                    let end = i + 1 + ident_len;
                    out.push((i..end, SyntaxTokenKind::Attribute));
                    i = end;
                    continue;
                }
            }
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    let step = line[i..].chars().take(2).map(char::len_utf8).sum::<usize>().max(1);
                    i = (i + step).min(len);
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
            out.push((start..i, SyntaxTokenKind::String));
            continue;
        }

        // Numbers: decimal, hex `0x...`, binary `0b...`, octal `0o...`, floats
        if b.is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
            {
                i += 1;
            }
            out.push((start..i, SyntaxTokenKind::Number));
            continue;
        }

        // Identifiers, keywords, types, functions, macros
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];

            // Macro invocation `ident!`
            if i < len && bytes[i] == b'!' && (i + 1 >= len || bytes[i + 1] != b'=') {
                i += 1;
                out.push((start..i, SyntaxTokenKind::Function));
                continue;
            }

            // Look ahead past spaces for `(` to detect function calls/definitions
            let mut look = i;
            while look < len && bytes[look] == b' ' {
                look += 1;
            }
            let followed_by_paren = look < len && bytes[look] == b'(';

            let kind = if is_dockerfile_lang
                && DOCKERFILE_INSTRUCTIONS
                    .iter()
                    .any(|kw| kw.eq_ignore_ascii_case(word))
            {
                SyntaxTokenKind::Keyword
            } else if is_http_lang && HTTP_VERBS.contains(&word) {
                SyntaxTokenKind::Keyword
            } else if is_keyword(word)
                || (lang == "powershell" && KEYWORDS.iter().any(|kw| kw.eq_ignore_ascii_case(word)))
            {
                SyntaxTokenKind::Keyword
            } else if is_special_var(word) {
                SyntaxTokenKind::VariableSpecial
            } else if is_builtin_constant(word) || is_screaming_constant(word) {
                SyntaxTokenKind::Constant
            } else if followed_by_paren {
                SyntaxTokenKind::Function
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                SyntaxTokenKind::Type
            } else {
                SyntaxTokenKind::Variable
            };

            out.push((start..i, kind));
            continue;
        }

        // Multi-char or single-char operators
        if matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^' | b'%' | b'~' | b'?'
        ) {
            let start = i;
            while i < len
                && matches!(
                    bytes[i],
                    b'+' | b'-' | b'*' | b'/' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^' | b'%' | b'~' | b'?'
                )
            {
                i += 1;
            }
            out.push((start..i, SyntaxTokenKind::Operator));
            continue;
        }

        // Punctuation / delimiters
        if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' | b'.') {
            let start = i;
            if b == b':' && i + 1 < len && bytes[i + 1] == b':' {
                i += 2;
                out.push((start..i, SyntaxTokenKind::Operator));
            } else {
                i += 1;
                out.push((start..i, SyntaxTokenKind::Punctuation));
            }
            continue;
        }

        // Advance by one full UTF-8 character for anything else (emojis, box drawing, etc.)
        let step = line[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }

    out
}

/// Infers a syntax-highlighting language tag for a bare code block from its content.
/// Defaults to `"text"` when no specific language markers match.
pub fn infer_code_language(code: &str) -> &'static str {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return "text";
    }
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        if trimmed.contains("\":") {
            return "json";
        }
    }
    for line in trimmed.lines().take(12) {
        let l = line.trim();
        if l.starts_with("diff --git ") || l.starts_with("@@ ") || l.starts_with("--- a/") || l.starts_with("+++ b/") {
            return "diff";
        }
        if l.starts_with("FROM ") && (trimmed.contains("RUN ") || trimmed.contains("WORKDIR ") || trimmed.contains("COPY ")) {
            return "dockerfile";
        }
        if l.starts_with("resource \"") || l.starts_with("provider \"") || l.starts_with("terraform {") {
            return "hcl";
        }
        if l.starts_with("pragma solidity ") || l.starts_with("contract ") && l.ends_with('{') {
            return "solidity";
        }
        if l.starts_with("\\documentclass") || l.starts_with("\\begin{") {
            return "latex";
        }
        if l.starts_with("GET /") || l.starts_with("POST /") || l.starts_with("PUT /") || l.starts_with("HTTP/1.") || l.starts_with("HTTP/2") {
            return "http";
        }
        if l.starts_with("param(") || l.contains("Write-Host ") || l.contains("Get-ChildItem") {
            return "powershell";
        }
        if l.starts_with("SELECT ") || l.starts_with("CREATE TABLE ") || l.starts_with("INSERT INTO ") {
            return "sql";
        }
        if l.starts_with("server {") || l.starts_with("location /") {
            return "nginx";
        }
        if l.starts_with("fn ")
            || l.starts_with("pub fn ")
            || l.starts_with("pub(crate) ")
            || l.starts_with("pub(super) ")
            || l.starts_with("let mut ")
            || l.starts_with("impl ")
            || l.starts_with("use crate::")
            || l.starts_with("use std::")
            || l.starts_with("#[derive")
            || l.starts_with("#[test]")
        {
            return "rust";
        }
        if l.starts_with("public class ")
            || l.starts_with("private class ")
            || (l.starts_with("package ") && l.ends_with(';'))
            || l.starts_with("import java.")
        {
            return "java";
        }
        if l.starts_with("def ") || l.starts_with("from ") && l.contains(" import ") || l.starts_with("elif ") {
            return "python";
        }
        if l.starts_with("const ") || l.starts_with("export ") || l.starts_with("interface ") || l.starts_with("function ") {
            return "typescript";
        }
        if l.starts_with("#!/bin/") || l.starts_with("$ ") || l.starts_with("cargo ") || l.starts_with("git ") {
            return "bash";
        }
        if l.starts_with("[package]") || l.starts_with("[dependencies]") {
            return "toml";
        }
    }
    "text"
}

/// Annotates bare Markdown fenced code blocks (```` ``` ```` with no language tag) with an
/// inferred language identifier and normalizes aliased/uppercase language tags (e.g. ```` ```RS ````
/// → ```` ```rust ````, ```` ```zsh ```` → ```` ```bash ````) via [`canonical_code_language`].
///
/// Callout fences (```` ```warning ````, ```` ```style-red ````, ```` ```callout-tip ````) are
/// preserved unmodified so `StyleBlockPlugin` receives the exact variant and optional title.
pub fn annotate_bare_code_fences(markdown: &str) -> String {
    if !markdown.contains("```") {
        return markdown.to_string();
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::with_capacity(markdown.len() + 32);
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        let tick_count = trimmed_start.bytes().take_while(|&b| b == b'`').count();

        if tick_count >= 3 {
            let after_ticks = trimmed_start[tick_count..].trim();
            let prefix_ws = &line[..line.len() - trimmed_start.len()];
            let fence_marker = &trimmed_start[..tick_count];

            // Find matching closing fence
            let mut close_ix = None;
            let mut j = i + 1;
            while j < lines.len() {
                let cand = lines[j].trim_start();
                let cand_ticks = cand.bytes().take_while(|&b| b == b'`').count();
                if cand_ticks >= tick_count && cand[cand_ticks..].trim().is_empty() {
                    close_ix = Some(j);
                    break;
                }
                j += 1;
            }

            if let Some(end_ix) = close_ix {
                if after_ticks.is_empty() {
                    let block_body = lines[i + 1..end_ix].join("\n");
                    let inferred = infer_code_language(&block_body);
                    out.push_str(prefix_ws);
                    out.push_str(fence_marker);
                    out.push_str(inferred);
                    out.push('\n');
                } else {
                    let (lang_tok, rest_meta) = match after_ticks.find(char::is_whitespace) {
                        Some(pos) => (&after_ticks[..pos], after_ticks[pos..].trim_start()),
                        None => (after_ticks, ""),
                    };
                    if parse_callout_fence_lang(lang_tok).is_some() {
                        // Preserve callout fence & optional custom title verbatim.
                        out.push_str(line);
                        out.push('\n');
                    } else if lang_tok.eq_ignore_ascii_case("mermaid") {
                        out.push_str(prefix_ws);
                        out.push_str(fence_marker);
                        out.push_str("mermaid");
                        if !rest_meta.is_empty() {
                            out.push(' ');
                            out.push_str(rest_meta);
                        }
                        out.push('\n');
                    } else {
                        let canonical = canonical_code_language(lang_tok);
                        out.push_str(prefix_ws);
                        out.push_str(fence_marker);
                        out.push_str(&canonical);
                        if !rest_meta.is_empty() {
                            out.push(' ');
                            out.push_str(rest_meta);
                        }
                        out.push('\n');
                    }
                }
                for body_line in &lines[i + 1..=end_ix] {
                    out.push_str(body_line);
                    out.push('\n');
                }
                i = end_ix + 1;
                continue;
            }
        }

        out.push_str(line);
        if i + 1 < lines.len() || markdown.ends_with('\n') {
            out.push('\n');
        }
        i += 1;
    }

    if !markdown.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(feature = "gui")]
pub fn token_color(kind: SyntaxTokenKind) -> gpui::Rgba {
    use crate::theme;
    match kind {
        SyntaxTokenKind::Keyword => theme::syntax_keyword(),
        SyntaxTokenKind::Function => theme::syntax_function(),
        SyntaxTokenKind::Type => theme::syntax_type(),
        SyntaxTokenKind::String => theme::syntax_string(),
        SyntaxTokenKind::Number => theme::syntax_number(),
        SyntaxTokenKind::Comment => theme::syntax_comment(),
        SyntaxTokenKind::Operator => theme::syntax_operator(),
        SyntaxTokenKind::Attribute => theme::syntax_attribute(),
        SyntaxTokenKind::Variable => theme::syntax_variable(),
        SyntaxTokenKind::VariableSpecial => theme::syntax_variable_special(),
        SyntaxTokenKind::Constant => theme::syntax_constant(),
        SyntaxTokenKind::Punctuation => theme::syntax_punctuation(),
    }
}

#[cfg(feature = "gui")]
pub fn highlight_code_line_element(line: &str, file_hint: Option<&str>) -> gpui::AnyElement {
    use gpui::{HighlightStyle, Hsla, IntoElement, SharedString, StyledText};

    if line.is_empty() {
        return StyledText::new(SharedString::from(" ")).into_any_element();
    }

    let spans = tokenize_code_line(line, file_hint);
    if spans.is_empty() {
        return StyledText::new(SharedString::from(line.to_string())).into_any_element();
    }

    let highlights: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .map(|(range, kind)| {
            let mut style = HighlightStyle::default();
            style.color = Some(Hsla::from(token_color(kind)));
            if kind == SyntaxTokenKind::Comment {
                style.font_style = Some(gpui::FontStyle::Italic);
            }
            (range, style)
        })
        .collect();

    StyledText::new(SharedString::from(line.to_string()))
        .with_highlights(highlights)
        .into_any_element()
}

/// Typed payload stored inside a [`LexicalCodeBlockPlugin`] node.
#[cfg(feature = "gui")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexicalCodeBlockData {
    pub lang: String,
    pub code: String,
}

/// Fallback `MarkdownPlugin` that renders fenced code blocks whose language is NOT backed by
/// a compiled tree-sitter grammar (e.g. `dockerfile`, `powershell`, `hcl`, `nix`, `ini`, `batch`,
/// `dart`, `haskell`, `perl`, `latex`, `groovy`, `solidity`, `nginx`, `r`, `ocaml`, `clojure`,
/// `fsharp`, `erlang`, `objc`, `http`) with Chamber's lexical syntax highlighter, language badge,
/// line count, and Copy button.
#[cfg(feature = "gui")]
#[derive(Clone, Default)]
pub struct LexicalCodeBlockPlugin;

#[cfg(feature = "gui")]
impl gpui_component::text::MarkdownPlugin for LexicalCodeBlockPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "lexical-code-block"
    }

    fn parse(
        &self,
        node: &gpui_component::text::markdown_ast::Node,
        cx: &gpui_component::text::MarkdownParseContext<'_>,
    ) -> Option<gpui_component::text::MarkdownNode> {
        let gpui_component::text::markdown_ast::Node::Code(code) = node else {
            return None;
        };
        let raw_lang = code.lang.as_deref()?.trim();
        if raw_lang.is_empty() {
            return None;
        }
        if raw_lang.eq_ignore_ascii_case("mermaid") || parse_callout_fence_lang(raw_lang).is_some() {
            return None;
        }
        let canonical = canonical_code_language(raw_lang);
        if canonical == "text" || has_tree_sitter_grammar(&canonical) {
            return None;
        }
        Some(
            gpui_component::text::MarkdownNode::new(
                "lexical-code-block",
                LexicalCodeBlockData {
                    lang: canonical,
                    code: code.value.clone(),
                },
            )
            .text(code.value.clone())
            .markdown(cx.node_source(node).unwrap_or_default()),
        )
    }

    fn render(
        &self,
        node: &gpui_component::text::MarkdownNode,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> impl gpui::IntoElement {
        use gpui::{
            div, px, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
            SharedString, StatefulInteractiveElement as _, Styled as _,
        };
        use gpui_component::scroll::ScrollableElement as _;
        use gpui_component::{h_flex, v_flex};
        use std::hash::{Hash as _, Hasher as _};

        let Some(data) = node.data::<LexicalCodeBlockData>() else {
            return div().into_any_element();
        };

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data.lang.hash(&mut hasher);
        data.code.hash(&mut hasher);
        let hash = hasher.finish();

        let line_count = data.code.lines().count();
        let copy_code = data.code.clone();

        let mut body_rows = v_flex()
            .w_full()
            .p_3()
            .gap(px(1.0))
            .bg(crate::theme::input_bg())
            .font_family(crate::fonts::MONO_FAMILY)
            .text_xs()
            .line_height(gpui::relative(1.5))
            .text_color(crate::theme::text())
            .overflow_x_scrollbar();

        for line in data.code.lines() {
            body_rows = body_rows.child(
                div()
                    .whitespace_nowrap()
                    .child(highlight_code_line_element(line, Some(&data.lang))),
            );
        }

        let mut left_meta = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(crate::theme::bg_elevated())
                    .text_color(crate::theme::text_secondary())
                    .font_family(crate::fonts::MONO_FAMILY)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(data.lang.clone()),
            );

        if line_count > 1 {
            left_meta = left_meta.child(
                div()
                    .text_xs()
                    .text_color(crate::theme::text_muted())
                    .font_family(crate::fonts::MONO_FAMILY)
                    .child(format!("{line_count} lines")),
            );
        }

        v_flex()
            .id(SharedString::from(format!("lex-code-{hash}")))
            .w_full()
            .my_2()
            .rounded_lg()
            .bg(crate::theme::input_bg())
            .border_1()
            .border_color(crate::theme::border())
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1()
                    .items_center()
                    .justify_between()
                    .bg(crate::theme::bg_surface())
                    .border_b_1()
                    .border_color(crate::theme::border())
                    .child(left_meta)
                    .child(
                        div()
                            .id(SharedString::from(format!("lex-copy-{hash}")))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .text_xs()
                            .text_color(crate::theme::text_muted())
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(crate::theme::bg_surface_raised())
                                    .text_color(crate::theme::text())
                            })
                            .child("Copy")
                            .on_click(move |_, _window, cx| {
                                crate::sys::copy_to_system_clipboard(&copy_code);
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copy_code.clone(),
                                ));
                            }),
                    ),
            )
            .child(body_rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenize_rust_line_and_char_boundaries() {
        let line = "pub async fn launch_swarm(id: &str) -> Result<Quark> { // 🚀 launch";
        let tokens = tokenize_code_line(line, Some("src/main.rs"));
        assert!(!tokens.is_empty());
        for (range, _) in &tokens {
            assert!(line.is_char_boundary(range.start));
            assert!(line.is_char_boundary(range.end));
        }
        assert_eq!(tokens[0], (0..3, SyntaxTokenKind::Keyword)); // pub
        assert_eq!(tokens[1], (4..9, SyntaxTokenKind::Keyword)); // async
        assert_eq!(tokens[2], (10..12, SyntaxTokenKind::Keyword)); // fn
        assert_eq!(tokens[3], (13..25, SyntaxTokenKind::Function)); // launch_swarm
        assert!(tokens.iter().any(|(_, k)| *k == SyntaxTokenKind::Type));
        assert!(tokens.iter().any(|(_, k)| *k == SyntaxTokenKind::Comment));
    }

    #[test]
    fn test_tokenize_strings_numbers_and_attributes() {
        let line = "#[derive(Debug)] const MAX_RETRIES: usize = 42; let s = \"hello \\\"world\\\"\";";
        let tokens = tokenize_code_line(line, Some("lib.rs"));
        for (range, _) in &tokens {
            assert!(line.is_char_boundary(range.start));
            assert!(line.is_char_boundary(range.end));
        }
        assert_eq!(tokens[0].1, SyntaxTokenKind::Attribute);
        assert!(tokens.iter().any(|(_, k)| *k == SyntaxTokenKind::Constant));
        assert!(tokens.iter().any(|(_, k)| *k == SyntaxTokenKind::Number));
        assert!(tokens.iter().any(|(_, k)| *k == SyntaxTokenKind::String));
    }

    #[test]
    fn test_canonical_code_language_and_tree_sitter_coverage() {
        let ts_cases = [
            ("RS", "rust"),
            ("rustlang", "rust"),
            ("zsh", "bash"),
            ("ShellScript", "bash"),
            ("fish", "bash"),
            ("jsx", "tsx"),
            ("mjs", "javascript"),
            ("mts", "typescript"),
            ("cc", "cpp"),
            ("hpp", "cpp"),
            ("c#", "csharp"),
            ("py3", "python"),
            ("golang", "go"),
            ("gql", "graphql"),
            ("xml", "html"),
            ("svg", "html"),
            ("less", "css"),
            ("patch", "diff"),
            ("jsonl", "json"),
            ("psql", "sql"),
            ("postgresql", "sql"),
            ("exs", "elixir"),
            ("mk", "make"),
            ("sc", "scala"),
        ];
        for (raw, expected) in ts_cases {
            assert_eq!(canonical_code_language(raw), expected, "alias {raw}");
            assert!(has_tree_sitter_grammar(raw), "{raw} -> {expected} must have tree-sitter grammar");
        }

        let lexical_cases = [
            ("Dockerfile", "dockerfile"),
            ("ps1", "powershell"),
            ("pwsh", "powershell"),
            ("terraform", "hcl"),
            ("tf", "hcl"),
            ("nix", "nix"),
            ("env", "ini"),
            ("bat", "batch"),
            ("cmd", "batch"),
            ("dart", "dart"),
            ("hs", "haskell"),
            ("pl", "perl"),
            ("tex", "latex"),
            ("gradle", "groovy"),
            ("sol", "solidity"),
            ("nginx", "nginx"),
            ("rlang", "r"),
            ("ml", "ocaml"),
            ("clj", "clojure"),
            ("f#", "fsharp"),
            ("erl", "erlang"),
            ("objective-c", "objc"),
            ("http", "http"),
        ];
        for (raw, expected) in lexical_cases {
            assert_eq!(canonical_code_language(raw), expected, "lexical alias {raw}");
            assert!(!has_tree_sitter_grammar(raw), "{raw} -> {expected} should route to lexical fallback");
        }
    }

    #[test]
    fn test_tokenize_non_tree_sitter_languages() {
        let docker = tokenize_code_line("FROM rust:1.85-alpine AS builder # base", Some("dockerfile"));
        assert_eq!(docker[0].1, SyntaxTokenKind::Keyword);
        assert!(docker.iter().any(|(_, k)| *k == SyntaxTokenKind::Comment));

        let ps = tokenize_code_line("param($Name = \"hadron\") # greeting", Some("powershell"));
        assert_eq!(ps[0].1, SyntaxTokenKind::Keyword);
        assert!(ps.iter().any(|(_, k)| *k == SyntaxTokenKind::VariableSpecial));
        assert!(ps.iter().any(|(_, k)| *k == SyntaxTokenKind::String));
        assert!(ps.iter().any(|(_, k)| *k == SyntaxTokenKind::Comment));

        let hs = tokenize_code_line("module Main where -- entry point", Some("haskell"));
        assert_eq!(hs[0].1, SyntaxTokenKind::Keyword);
        assert!(hs.iter().any(|(_, k)| *k == SyntaxTokenKind::Comment));

        let tex = tokenize_code_line("\\section{Intro} % comment", Some("latex"));
        assert_eq!(tex[0].1, SyntaxTokenKind::Keyword);
        assert!(tex.iter().any(|(_, k)| *k == SyntaxTokenKind::Comment));

        let ini = tokenize_code_line("[database]", Some("ini"));
        assert_eq!(ini[0].1, SyntaxTokenKind::Attribute);

        let bat = tokenize_code_line("REM build script", Some("batch"));
        assert_eq!(bat[0].1, SyntaxTokenKind::Comment);

        let http = tokenize_code_line("POST /api/v1/turns HTTP/1.1", Some("http"));
        assert_eq!(http[0].1, SyntaxTokenKind::Keyword);
    }

    #[test]
    fn test_annotate_bare_code_fences_infers_and_normalizes_language() {
        let md = "Here is code:\n```\npub fn hello() -> usize {\n    42\n}\n```\nPlain text:\n```\njust some plain notes\n```\nAnd tagged:\n```RS\nfn a() {}\n```\nAnd alias:\n```zsh\necho hi\n```\nAnd callout:\n```warning Breaking Change\nWatch out!\n```";
        let annotated = annotate_bare_code_fences(md);
        assert!(annotated.contains("```rust\npub fn hello()"));
        assert!(annotated.contains("```text\njust some plain notes"));
        assert!(annotated.contains("```rust\nfn a() {}"));
        assert!(annotated.contains("```bash\necho hi"));
        assert!(annotated.contains("```warning Breaking Change\nWatch out!"));
        assert_eq!(infer_code_language(""), "text");
        assert_eq!(infer_code_language("plain log output"), "text");
        assert_eq!(infer_code_language("public class Main {\n}"), "java");
        assert_eq!(infer_code_language("FROM alpine:3.20\nRUN apk add curl"), "dockerfile");
        assert_eq!(infer_code_language("resource \"aws_s3_bucket\" \"b\" {}"), "hcl");
        assert_eq!(infer_code_language("SELECT id FROM users;"), "sql");
    }

    #[test]
    fn test_parse_callout_fence_lang_and_gfm_alerts() {
        assert_eq!(parse_callout_fence_lang("warning"), Some(CalloutVariant::Warning));
        assert_eq!(parse_callout_fence_lang("WARN"), Some(CalloutVariant::Warning));
        assert_eq!(parse_callout_fence_lang("note"), Some(CalloutVariant::Note));
        assert_eq!(parse_callout_fence_lang("tip"), Some(CalloutVariant::Tip));
        assert_eq!(parse_callout_fence_lang("danger"), Some(CalloutVariant::Danger));
        assert_eq!(parse_callout_fence_lang("success"), Some(CalloutVariant::Success));
        assert_eq!(parse_callout_fence_lang("important"), Some(CalloutVariant::Important));
        assert_eq!(parse_callout_fence_lang("style-red"), Some(CalloutVariant::Danger));
        assert_eq!(parse_callout_fence_lang("style-warning"), Some(CalloutVariant::Warning));
        assert_eq!(parse_callout_fence_lang("style-amber"), Some(CalloutVariant::Warning));
        assert_eq!(parse_callout_fence_lang("style-green"), Some(CalloutVariant::Success));
        assert_eq!(parse_callout_fence_lang("style-blue"), Some(CalloutVariant::Info));
        assert_eq!(parse_callout_fence_lang("style-purple"), Some(CalloutVariant::Important));
        assert_eq!(parse_callout_fence_lang("style-cyan"), Some(CalloutVariant::Tip));
        assert_eq!(parse_callout_fence_lang("style-pink"), Some(CalloutVariant::Pink));
        assert_eq!(parse_callout_fence_lang("style-gray"), Some(CalloutVariant::Gray));
        assert_eq!(parse_callout_fence_lang("callout-accent"), Some(CalloutVariant::Accent));
        // Programming languages must never collide with callout tags
        for code_lang in ["rust", "rs", "python", "js", "ts", "go", "c", "cpp", "sql", "json", "mermaid", "dockerfile"] {
            assert_eq!(parse_callout_fence_lang(code_lang), None, "{code_lang} must not be a callout");
        }

        let (variant, title, body) = extract_gfm_alert_from_blockquote_source(
            "> [!WARNING] Breaking Change\n> Line 1\n>\n> - item **bold**",
        )
        .expect("should parse GFM alert");
        assert_eq!(variant, CalloutVariant::Warning);
        assert_eq!(title.as_deref(), Some("Breaking Change"));
        assert_eq!(body, "Line 1\n\n- item **bold**");

        let (v2, t2, b2) = extract_gfm_alert_from_blockquote_source("> [!NOTE]\n> Plain note")
            .expect("should parse bare GFM note");
        assert_eq!(v2, CalloutVariant::Note);
        assert_eq!(t2, None);
        assert_eq!(b2, "Plain note");

        // Regular blockquote and escaped marker are not alerts
        assert!(extract_gfm_alert_from_blockquote_source("> Just a normal quote").is_none());
        assert!(extract_gfm_alert_from_blockquote_source("> \\[!NOTE]\n> Escaped").is_none());
    }

    #[cfg(feature = "gui")]
    #[test]
    fn test_register_language_aliases_populates_registry() {
        register_language_aliases();
        let registry = gpui_component::highlighter::LanguageRegistry::singleton();
        for alias in ["zsh", "shell", "jsx", "cc", "hpp", "c#", "xml", "svg", "patch", "psql", "gql", "golang", "RS", "SQL"] {
            assert!(
                registry.language(alias).is_some(),
                "expected alias {alias:?} to resolve in LanguageRegistry"
            );
        }
    }
}
