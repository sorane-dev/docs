---
name: legislative-drafting
description: Conduct Japanese legislative research and drafting in soraneDocs using e-Gov Law API search/fetch, Lawtext bidirectional editing, 5-set package generation (要綱/法律案/理由/新旧対照表/参照条文), aratame verification, and statutory lint.
---

# Japanese Legislative Research & Drafting (法制執務 / Lawtext)

Use soraneDocs' built-in statutory tools whenever the user works with Japanese laws, ordinances, or Lawtext/e-Gov XML:

1. **Research (Read-only first)**:
   - Use `search_egov_law` with an explicit reference date (`as_of: YYYY-MM-DD`) and public legal terms (never include private draft text in search queries).
   - Fetch exact revisions with `fetch_egov_law` (`set_as_baseline=false` for reference lookup) before citing specific article numbers. Always cite returned source URLs and revision IDs.
   - Separate direct amendments, potential ripple amendments, and references with explicit reasoning.
2. **Drafting & 5-Set Generation**:
   - Use `export_active_lawtext`, `generate_lawtext_5set`, `verify_lawtext_aratame`, and `lint_lawtext`.
   - Always verify any edited 改め文 with `verify_lawtext_aratame` and check dangling references / conjunction hierarchy (`及び`/`並びに`, `又は`/`若しくは`) with `lint_lawtext`.
   - Open generated drafts (`新旧対照表`, `改め文`, `参照条文`, `法律案要綱`, `理由`) via `open_markdown_document` in a new tab by default (`target='tab'`).
3. **Samples**:
   - Built-in samples `help/samples/mynumber-act-ch1.xml` and `help/samples/mynumber-act-ch1.lawtext` (and Web `/samples/mynumber-law.lawtext`) let users test Lawtext / e-Gov XML split editing immediately.
