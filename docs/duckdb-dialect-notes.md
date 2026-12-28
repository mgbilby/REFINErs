# DuckDB dialect notes (engine v1.4.3)

Reference for writing SQL in the app's SQL panel (and anywhere else
DuckDB SQL is used). Every DuckDB behavior below was verified against
the vendored engine version (v1.4.3, Andium) with read-only CLI
probes; the PostgreSQL column is from PostgreSQL documentation. The
SQL panel runs one read-only statement (SELECT, WITH, EXPLAIN,
DESCRIBE) against the grid's analytics copy — table `refine_sql`
(columns `c0`…`cN` as text plus `cN__num` numeric shadows) or the
`refine_sql_named` view (real column names, each with a `__num`
shadow).

## Dangerous differences (silent or surprising)

| Topic | PostgreSQL | DuckDB v1.4.3 (verified) | Guidance |
|---|---|---|---|
| `~` regex operator | `'hello' ~ '^h'` → true | Returns **false** — parsed as something else, **no error** | Never use `~`; use `regexp_matches('hello', '^h')` |
| `to_char` | `to_char(ts, 'YYYY-MM-DD')` | **Does not exist** (Catalog Error) | Use `strftime(ts, '%Y-%m-%d')` — value FIRST, format second, `%-codes` not `YYYY` codes; `strptime` for parsing |
| Regex patterns | POSIX: backreferences `(a)\1` and lookaround work | **RE2**: pattern backreference → error "invalid escape sequence"; lookahead `(?=)` → error "invalid perl operator" | Rewrite patterns without backrefs/lookaround |
| Regex replacement refs | `\1` in replacement | ✅ Works (asymmetry: replacement refs OK, pattern refs not) | Replacement `\1`…`\9` are safe |

## DuckDB-only conveniences (won't port to PostgreSQL)

| Feature | DuckDB v1.4.3 (verified) | PostgreSQL |
|---|---|---|
| `QUALIFY` clause | Works (`... QUALIFY row_number() OVER (...) = 1`) | Not supported — use a subquery |
| `TRY_CAST(x AS t)` | Works, returns NULL on failure | Not supported — bad casts error |
| `COLUMNS(*)` expansion | Works | Not supported |
| List literal `[1,2,3]`, `len()`, `list_append`, `list_contains` | Works | Use `ARRAY[...]`, `array_length`, `array_append` (DuckDB accepts the PG forms too) |

## Compatible (verified identical behavior)

- `ILIKE`, `LIKE` with `%`/`_`, `ESCAPE`
- `DATE '...'`, `TIMESTAMP '...'` literals; `::type` and `CAST(x AS type)`
- `now()` (returns TIMESTAMPTZ), `current_date`, `date + integer` (days),
  `INTERVAL '1 day'` (DuckDB also accepts `INTERVAL 1 DAY`),
  `EXTRACT(EPOCH FROM ts)`, `date_trunc`
- Array forms: `ARRAY[...]`, `array_length(a, 1)`, `array_append`,
  `&&` overlap, `unnest`
- Window functions: `ROW_NUMBER()`, `LAG()`, `SUM() OVER (...)`
- `FILTER (WHERE ...)` aggregate clause
- String functions: `split_part`, `substring` (both `FROM ... FOR ...`
  and `(str, x, y)` forms), `position(sub in str)` (1-based), `instr`
- `generate_series`, `NULLIF`, `COALESCE`, boolean literals,
  `'a' || NULL` → NULL, double-quoted identifiers
