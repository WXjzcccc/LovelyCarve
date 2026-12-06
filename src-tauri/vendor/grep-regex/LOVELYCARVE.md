# LovelyCarve integration

Vendored `grep-regex` 0.1.15 from the crates.io package (ripgrep repository
<https://github.com/BurntSushi/ripgrep>, `crates/regex`, commit
`669cb4c755db20b26c3af3d923c042ae224c7496`, package SHA-256
`a0697a1fa79c8bcd1c86afa18d7361963e80bc47f0b6e75c24d420ad3aadcc07`).
Unlicense OR MIT; see UNLICENSE and LICENSE-MIT. It depends on the unmodified
crates.io `grep-matcher` 0.1.10 from the same commit.

The global search compiles every regex and every byte pattern with wildcards
through this crate (`src/core/search/keyword/keyword_regex.rs`). The source
outside the patches below is the published package as it is; it is not in the
`just fmt` list, so it keeps upstream's formatting.

Local changes (2026-12-06), each marked `LovelyCarve:` in the code:

1. **Build from an HIR.** `RegexMatcherBuilder::build_hir` builds a matcher
   from an HIR the caller produced (byte patterns with wildcards and quoted
   strings) with the same limits, checks and line-terminator handling as a
   pattern written as text. `build_many` and `build_hir` share their tail.
2. **Build errors keep their structure.** `Error::location` gives the pattern
   index and the byte range in that pattern a syntax error points at,
   `Error::syntax` the `regex-syntax` parse or translation error, and
   `Error::size_limit` the limit an oversized regex exceeded. A single pattern
   is parsed as written instead of inside `(?:…)`, so its error positions are
   its own and a pattern cannot close the group it would be wrapped in
   (`a)|(b` no longer builds); several patterns are joined as upstream does
   and positions are mapped back through their layout.
3. **Inner literals without line search.** `inner_literals(hir)` returns the
   literals of the crate's inner-literal extractor, one of which every match
   contains, whether or not a line terminator is set. Upstream extracts them
   only for its line-oriented fast path. The global search encodes them for
   GBK and UTF-16 and skips decoding windows that contain none of them.
4. **Pattern properties.** `RegexMatcher::hir` returns the configured HIR the
   regex was compiled from: its properties give the shortest and longest
   match, the look-around assertions and whether every match is valid UTF-8.

Tests: `just test-vendor grep-regex` runs the upstream tests and
`src/lovelycarve_tests.rs` (error locations, the single-pattern parse,
size-limit errors, building from an HIR, HIR properties, inner literals).
`just clippy-vendor grep-regex` reports the warnings of the published package
and no others.
