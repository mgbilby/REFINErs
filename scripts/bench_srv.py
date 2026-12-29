#!/usr/bin/env python3
"""bench_srv.py — pure-stdlib HTTP benchmark driver for `refiners-srv`.

Spawns a local `refiners-srv` binary on a free loopback port with a fresh 0700
temporary `--data-dir`, acquires its session bearer token safely (never printing
the token), times `app_start` (spawn -> GET /api/health 200 OK), and runs the
matching `bench_or.sh` metrics across the requested scales and profile.

Output (STDOUT): one canonical line per measurement:
    SRV_RESULT|<scale>|<metric>|<ms>
    SRV_RESULT|<scale>|<metric>|UNSUPPORTED
    SRV_RESULT|<scale>|<metric>|FAILED

Diagnostics go to STDERR. Requires only the Python 3 standard library.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Optional

# Mirror crates/refiners-srv/src/routes.rs MAX_REQUEST_BYTES (16 MiB).
MAX_REQUEST_BYTES = 16 * 1024 * 1024
# Mirror refiners_core::importer::MAX_IMPORT_BYTES (256 MiB) for /import/csv.
MAX_CSV_IMPORT_BYTES = 256 * 1024 * 1024

# Column indices for scripts/data/customers_*.csv:
# id(0), name(1), email(2), city(3), age(4), score(5), joined(6), notes(7)
COL_NAME = 1
COL_CITY = 3
COL_AGE = 4
COL_NOTES = 7

# Exact metric subsets matching scripts/bench_or.sh profiles.
PROFILE_METRICS = {
    "common": {
        "create_project",
        "preview_expression",
        "transform_trim_lower",
        "undo_transform",
        "redo_transform",
        "text_facet",
        "sort_asc",
        "compute_clusters",
        "export_rows_csv",
    },
    "dev": {
        "create_project",
        "history_extract",
        "history_apply",
        "text_filter",
        "mode_toggle",
        "move_column",
        "rename_column",
        "flag_row",
        "undo_transform",
        "cluster_cologne",
        "transform_if_blank",
        "export_rows_csv",
    },
}

# 10K multi-format import routes (paired with scripts/data/customers_10k.<ext>).
IMPORT_10K_FORMATS: tuple[tuple[str, str, str], ...] = (
    ("import_tsv", "tsv", "text/tab-separated-values"),
    ("import_json", "json", "application/json"),
    ("import_xml", "xml", "application/xml"),
    (
        "import_xlsx",
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (
        "import_ods",
        "ods",
        "application/vnd.oasis.opendocument.spreadsheet",
    ),
)

# 10K import metric names (kept for csv_size > MAX_CSV_IMPORT_BYTES fallback).
UNSUPPORTED_10K_IMPORTS = tuple(m for m, _, _ in IMPORT_10K_FORMATS) + (
    "import_project_archive",
)

LISTEN_RE = re.compile(r"listening on (http://127\.0\.0\.1:\d+)")
TOKEN_RE = re.compile(r"session token:\s*([0-9a-fA-F]{16,})")

TEMPLATE_EXPORT = (
    '{% for row in rows %}'
    '{"id":"{{ row["id"] }}","name":"{{ row["name"] }}"}'
    '{% if not loop.last %},{% endif %}'
    '{% endfor %}'
)


def log(msg: str) -> None:
    print(msg, file=sys.stderr, flush=True)


def emit(scale: str, metric: str, value: float | str) -> None:
    if isinstance(value, str):
        print(f"SRV_RESULT|{scale}|{metric}|{value}", flush=True)
    else:
        print(f"SRV_RESULT|{scale}|{metric}|{value:.1f}", flush=True)


def parse_only_metrics(raw: Optional[str]) -> Optional[set[tuple[Optional[str], str]]]:
    """Parses comma-separated `metric` or `scale:metric` specs."""
    if not raw:
        return None
    specs: set[tuple[Optional[str], str]] = set()
    for part in raw.split(","):
        token = part.strip()
        if not token:
            continue
        if ":" in token:
            sc, metric = token.split(":", 1)
            specs.add((sc.strip().lower() or None, metric.strip()))
        else:
            specs.add((None, token))
    return specs or None


def want_metric(
    profile: str,
    metric: str,
    scale: Optional[str] = None,
    only_filter: Optional[set[tuple[Optional[str], str]]] = None,
) -> bool:
    if only_filter is not None:
        sc = scale.lower() if scale else None
        return (None, metric) in only_filter or (sc is not None and (sc, metric) in only_filter)
    if profile == "exhaustive":
        return True
    return metric in PROFILE_METRICS[profile]


def resolve_binary(repo_root: Path, explicit: Optional[str]) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.is_absolute():
            path = (repo_root / path).resolve()
        if not path.is_file() or not os.access(path, os.X_OK):
            raise FileNotFoundError(f"refiners-srv binary not executable: {path}")
        return path
    for candidate in (
        repo_root / "target" / "release" / "refiners-srv",
        repo_root / "target" / "debug" / "refiners-srv",
    ):
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise FileNotFoundError(
        "could not find refiners-srv binary in target/release or target/debug; "
        "build with `cargo build -p refiners-srv` or pass --bin <path>"
    )


def sanitize_error(msg: str, token: Optional[str]) -> str:
    if token:
        return msg.replace(token, "<redacted>")
    return msg


class HttpStatusError(RuntimeError):
    """HTTP error preserving the status code for graceful fallback handling."""

    def __init__(self, status: int, message: str) -> None:
        super().__init__(message)
        self.status = status


class RouteUnsupportedError(RuntimeError):
    """Raised when an optional benchmark route returns HTTP 404 or 405."""


class SrvClient:
    """Minimal loopback HTTP/MCP client using Python stdlib only."""

    def __init__(self, base_url: str, token: str, timeout: float = 120.0) -> None:
        self.base_url = base_url.rstrip("/")
        self._token = token
        self.timeout = timeout
        # Never route loopback benchmark traffic through environment proxies.
        self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        self._rpc_id = 0

    def request(
        self,
        method: str,
        path: str,
        *,
        body: Optional[bytes] = None,
        content_type: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> tuple[int, bytes]:
        url = f"{self.base_url}{path}"
        headers = {
            "Authorization": f"Bearer {self._token}",
            "Accept": "*/*",
        }
        if content_type:
            headers["Content-Type"] = content_type
        req = urllib.request.Request(url, data=body, headers=headers, method=method)
        try:
            with self._opener.open(req, timeout=timeout or self.timeout) as resp:
                return resp.status, resp.read()
        except urllib.error.HTTPError as err:
            detail = err.read().decode("utf-8", errors="replace")[:300]
            detail = sanitize_error(detail, self._token)
            raise HttpStatusError(
                err.code, f"HTTP {err.code} on {method} {path}: {detail}"
            ) from None
        except Exception as err:
            raise RuntimeError(
                f"request failed on {method} {path}: {sanitize_error(str(err), self._token)}"
            ) from None

    def get_json(self, path: str, *, timeout: Optional[float] = None) -> Any:
        _, raw = self.request("GET", path, timeout=timeout)
        return json.loads(raw.decode("utf-8"))

    def post_json(self, path: str, payload: Any, *, timeout: Optional[float] = None) -> tuple[int, bytes]:
        data = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        return self.request(
            "POST",
            path,
            body=data,
            content_type="application/json",
            timeout=timeout,
        )

    def mcp_call(self, tool: str, arguments: dict[str, Any], *, timeout: Optional[float] = None) -> dict[str, Any]:
        self._rpc_id += 1
        payload = {
            "jsonrpc": "2.0",
            "id": self._rpc_id,
            "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        }
        _, raw = self.post_json("/mcp", payload, timeout=timeout)
        doc = json.loads(raw.decode("utf-8"))
        if "error" in doc:
            err = doc["error"]
            raise RuntimeError(
                f"MCP error in {tool}: {sanitize_error(str(err), self._token)}"
            )
        result = doc.get("result", {})
        if result.get("isError"):
            raise RuntimeError(
                f"MCP tool {tool} returned error: {sanitize_error(str(result), self._token)}"
            )
        return result.get("structuredContent", result)

    def import_csv(self, project: str, csv_bytes: bytes) -> float:
        q = urllib.parse.quote(project, safe="")
        t0 = time.perf_counter()
        self.request(
            "POST",
            f"/api/projects/{q}/import/csv",
            body=csv_bytes,
            content_type="text/csv",
        )
        return (time.perf_counter() - t0) * 1000.0

    def import_format(
        self,
        project: str,
        fmt_path: str,
        payload: bytes,
        content_type: str,
        *,
        timeout: Optional[float] = None,
    ) -> float:
        q = urllib.parse.quote(project, safe="")
        t0 = time.perf_counter()
        try:
            status, _ = self.request(
                "POST",
                f"/api/projects/{q}/import/{fmt_path}",
                body=payload,
                content_type=content_type,
                timeout=timeout,
            )
        except HttpStatusError as err:
            if err.status in (404, 405):
                raise RouteUnsupportedError(str(err)) from None
            raise
        if status != 201:
            raise RuntimeError(
                f"expected HTTP 201 on POST /api/projects/{q}/import/{fmt_path}, got {status}"
            )
        return (time.perf_counter() - t0) * 1000.0

    def delete_project(self, project: str) -> None:
        q = urllib.parse.quote(project, safe="")
        try:
            self.request("DELETE", f"/api/projects/{q}/grid", timeout=30.0)
        except Exception as err:
            log(f"WARNING: failed to delete project {project}: {err}")


class ServerProcess:
    """Manages spawning, token capture, readiness timing, and cleanup."""

    def __init__(self, binary: Path, token_env: Optional[str] = None, startup_timeout: float = 30.0) -> None:
        self.binary = binary
        self.token_env = token_env
        self.startup_timeout = startup_timeout
        self.temp_dir: Optional[str] = None
        self.proc: Optional[subprocess.Popen[str]] = None
        self.base_url: Optional[str] = None
        self.token: Optional[str] = None
        self.app_start_ms: Optional[float] = None
        self._lock = threading.Lock()
        self._ready = threading.Event()
        self._recent_logs: list[str] = []

    def _reader(self, stream: Any) -> None:
        try:
            for line in iter(stream.readline, ""):
                stripped = line.rstrip("\r\n")
                with self._lock:
                    m_url = LISTEN_RE.search(stripped)
                    if m_url and not self.base_url:
                        self.base_url = m_url.group(1)
                    m_tok = TOKEN_RE.search(stripped)
                    if m_tok and not self.token:
                        self.token = m_tok.group(1)
                    # Redact token before ever storing diagnostic lines.
                    safe = sanitize_error(stripped, self.token)
                    if "session token:" in safe.lower():
                        safe = "refiners-srv: session token: <redacted>"
                    self._recent_logs.append(safe)
                    if len(self._recent_logs) > 40:
                        self._recent_logs.pop(0)
                    if self.base_url and self.token:
                        self._ready.set()
        finally:
            try:
                stream.close()
            except Exception:
                pass

    def start(self) -> SrvClient:
        self.temp_dir = tempfile.mkdtemp(prefix="refiners-bench-srv-")
        os.chmod(self.temp_dir, 0o700)

        if self.token_env and os.environ.get(self.token_env):
            self.token = os.environ[self.token_env].strip()

        cmd = [str(self.binary), "--port", "0", "--data-dir", self.temp_dir]
        env = os.environ.copy()
        repo_root = Path(__file__).resolve().parent.parent
        lib_dirs: list[str] = []
        lib_names = ("libduckdb.so", "libduckdb.dylib")
        # Check binary directory first, then repo target/duckdb-download and build outputs.
        candidates = [self.binary.parent]
        candidates.extend(sorted((repo_root / "target" / "duckdb-download").glob("*/*")))
        candidates.extend(sorted((repo_root / "target" / self.binary.parent.name / "build" / "libduckdb-sys").glob("*/out")))
        for d in candidates:
            if d.is_dir() and any((d / name).is_file() for name in lib_names):
                s = str(d)
                if s not in lib_dirs:
                    lib_dirs.append(s)
        if lib_dirs:
            for var in ("LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"):
                existing = env.get(var, "")
                parts = list(lib_dirs)
                if existing:
                    parts.append(existing)
                env[var] = os.pathsep.join(parts)

        t0 = time.perf_counter()
        self.proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
            env=env,
        )
        assert self.proc.stdout is not None and self.proc.stderr is not None
        threading.Thread(target=self._reader, args=(self.proc.stdout,), daemon=True).start()
        threading.Thread(target=self._reader, args=(self.proc.stderr,), daemon=True).start()

        deadline = t0 + self.startup_timeout
        while time.perf_counter() < deadline:
            if self.proc.poll() is not None:
                with self._lock:
                    tail = "\n".join(self._recent_logs[-15:])
                raise RuntimeError(f"refiners-srv exited early (code {self.proc.returncode}):\n{tail}")
            with self._lock:
                url = self.base_url
                tok = self.token
            if url and tok:
                client = SrvClient(url, tok, timeout=self.startup_timeout)
                try:
                    status, _ = client.request("GET", "/api/health", timeout=2.0)
                    if status == 200:
                        self.app_start_ms = (time.perf_counter() - t0) * 1000.0
                        return client
                except Exception:
                    pass
            time.sleep(0.01)

        with self._lock:
            tail = "\n".join(self._recent_logs[-15:])
        raise RuntimeError(f"timed out waiting for refiners-srv /api/health:\n{tail}")

    def stop(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                try:
                    self.proc.wait(timeout=5.0)
                except subprocess.TimeoutExpired:
                    pass
        if self.temp_dir:
            shutil.rmtree(self.temp_dir, ignore_errors=True)
            self.temp_dir = None


def timed_median(scale: str, metric: str, reps: int, fn) -> bool:
    samples: list[float] = []
    for _ in range(reps):
        try:
            samples.append(fn())
        except RouteUnsupportedError as err:
            log(f"NOTE: {metric} ({scale}) unsupported by server ({err}); emitting UNSUPPORTED")
            emit(scale, metric, "UNSUPPORTED")
            return True
        except Exception as err:
            log(f"WARNING: {metric} ({scale}) failed: {err}")
            emit(scale, metric, "FAILED")
            return False
    med = statistics.median(samples)
    emit(scale, metric, med)
    log(f"   {metric} ({scale}): {med:.1f} ms")
    return True


def run_scale(
    client: SrvClient,
    scale: str,
    csv_path: Path,
    profile: str,
    reps: int,
    proj_counter: list[int],
    timeout: float,
    only_filter: Optional[set[tuple[Optional[str], str]]] = None,
) -> bool:
    def want(metric: str) -> bool:
        return want_metric(profile, metric, scale, only_filter)

    if only_filter is not None and not any(
        (sc is None or sc == scale.lower()) and m != "app_start"
        for sc, m in only_filter
    ):
        return True

    pid_first_metrics = (
        "create_project",
        "preview_expression",
        "undo_transform",
        "redo_transform",
        "history_extract",
        "text_facet",
        "numeric_facet",
        "blank_facet",
        "duplicates_facet",
        "text_filter",
        "sort_asc",
        "multi_key_sort",
        "mode_toggle",
        "star_row",
        "flag_row",
        "compute_clusters",
        "cluster_ngram",
        "cluster_cologne",
        "cluster_daitch_mokotoff",
        "cluster_beider_morse",
        "cluster_metaphone3",
        "cluster_knn_levenshtein",
        "export_rows_csv",
        "export_rows_tsv",
        "export_rows_html",
        "export_rows_xlsx",
        "export_rows_ods",
        "export_rows_sql",
        "export_rows_template",
        "export_project_archive",
        "import_project_archive",
    )

    def next_proj(tag: str) -> str:
        proj_counter[0] += 1
        return f"bench-{scale}-{tag}-{proj_counter[0]}"

    csv_size = csv_path.stat().st_size
    log(f"=== dataset: {scale} ({csv_path}, {csv_size:,} bytes) [profile={profile}] ===")

    if csv_size > MAX_CSV_IMPORT_BYTES:
        log(
            f"NOTE: {csv_path.name} ({csv_size:,} bytes) exceeds refiners-srv "
            f"MAX_CSV_IMPORT_BYTES ({MAX_CSV_IMPORT_BYTES:,} bytes); emitting UNSUPPORTED for {scale}"
        )
        all_scale_metrics = [
            "create_project",
            "preview_expression",
            "transform_trim_lower",
            "transform_if_blank",
            "transform_if_lazy",
            "transform_cells_city",
            "transform_noop",
            "undo_transform",
            "redo_transform",
            "history_revert_to",
            "history_extract",
            "history_apply",
            "text_facet",
            "numeric_facet",
            "blank_facet",
            "duplicates_facet",
            "text_filter",
            "sort_asc",
            "multi_key_sort",
            "mode_toggle",
            "add_column",
            "rename_column",
            "move_column",
            "remove_column",
            "star_row",
            "flag_row",
            "compute_clusters",
            "cluster_ngram",
            "cluster_cologne",
            "cluster_daitch_mokotoff",
            "cluster_beider_morse",
            "cluster_metaphone3",
            "cluster_knn_levenshtein",
            "export_rows_csv",
            "export_rows_tsv",
            "export_rows_html",
            "export_rows_template",
            "export_rows_sql",
            "export_project_archive",
        ]
        if scale == "10k":
            all_scale_metrics.extend(UNSUPPORTED_10K_IMPORTS)
        if scale != "1m":
            all_scale_metrics.extend(["export_rows_xlsx", "export_rows_ods"])
        for m in all_scale_metrics:
            if want(m):
                emit(scale, m, "UNSUPPORTED")
        return True

    ok = True
    csv_bytes = csv_path.read_bytes()

    # 1. CSV Import; keep first project for read/facet/cluster/export benchmarks.
    create_samples: list[float] = []
    pid_first: Optional[str] = None
    q_first = ""
    need_create = want("create_project")
    need_base = need_create or any(want(m) for m in pid_first_metrics)
    if need_base:
        create_reps = reps if need_create else 1
        for _ in range(create_reps):
            pname = next_proj("base")
            try:
                ms = client.import_csv(pname, csv_bytes)
            except Exception as err:
                log(f"ERROR: create_project ({scale}) failed: {err}")
                if need_create:
                    emit(scale, "create_project", "FAILED")
                if pid_first:
                    client.delete_project(pid_first)
                return False
            create_samples.append(ms)
            if pid_first is None:
                pid_first = pname
            else:
                client.delete_project(pname)

        assert pid_first is not None
        q_first = urllib.parse.quote(pid_first, safe="")
        if need_create:
            med_create = statistics.median(create_samples)
            emit(scale, "create_project", med_create)
            log(f"   create_project ({scale}): {med_create:.1f} ms (project: {pid_first})")

    try:
        # 1b. Exhaustive 10k multi-format imports (import_project_archive runs after export_project_archive).
        if profile == "exhaustive" and scale == "10k":
            data_dir = csv_path.parent
            for metric, ext, content_type in IMPORT_10K_FORMATS:
                if not want(metric):
                    continue
                fixture_path = data_dir / f"customers_10k.{ext}"
                if not fixture_path.is_file():
                    log(f"NOTE: {fixture_path} not found; emitting UNSUPPORTED for {metric}")
                    emit(scale, metric, "UNSUPPORTED")
                    continue
                fixture_size = fixture_path.stat().st_size
                if fixture_size > MAX_CSV_IMPORT_BYTES:
                    log(
                        f"NOTE: {fixture_path.name} ({fixture_size:,} bytes) exceeds "
                        f"MAX_CSV_IMPORT_BYTES ({MAX_CSV_IMPORT_BYTES:,} bytes); emitting UNSUPPORTED"
                    )
                    emit(scale, metric, "UNSUPPORTED")
                    continue
                fixture_bytes = fixture_path.read_bytes()

                def run_import(
                    fmt_ext: str = ext,
                    payload: bytes = fixture_bytes,
                    ctype: str = content_type,
                ) -> float:
                    pname = next_proj(f"imp-{fmt_ext}")
                    created = False
                    try:
                        ms = client.import_format(
                            pname,
                            fmt_ext,
                            payload,
                            ctype,
                            timeout=timeout,
                        )
                        created = True
                        return ms
                    finally:
                        if created:
                            client.delete_project(pname)

                if not timed_median(scale, metric, reps, run_import):
                    ok = False

        # 2. Transforms via MCP `transform_column` (fresh project per rep).
        def bench_transform(metric: str, expr: str) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                pname = next_proj("xf")
                client.import_csv(pname, csv_bytes)
                try:
                    t0 = time.perf_counter()
                    client.mcp_call(
                        "transform_column",
                        {
                            "name": pname,
                            "column": COL_NAME,
                            "expression": expr,
                            "on_error": "keep_original",
                        },
                        timeout=timeout,
                    )
                    return (time.perf_counter() - t0) * 1000.0
                finally:
                    client.delete_project(pname)

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_transform("transform_trim_lower", "value.trim().toLowercase()")
        bench_transform("transform_if_blank", 'if(isBlank(value), "x", value)')
        bench_transform(
            "transform_if_lazy",
            'if(value == "___never___", value.substring(99), value)',
        )
        bench_transform("transform_cells_city", 'cells["city"].value')
        bench_transform("transform_noop", "value")

        # 2b. Column ops (fresh project per rep).
        def bench_single_op(metric: str, op_payload: dict[str, Any]) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                pname = next_proj("op")
                qp = urllib.parse.quote(pname, safe="")
                client.import_csv(pname, csv_bytes)
                try:
                    t0 = time.perf_counter()
                    try:
                        client.post_json(
                            f"/api/projects/{qp}/ops",
                            op_payload,
                            timeout=timeout,
                        )
                    except HttpStatusError as err:
                        if err.status in (404, 405):
                            raise RouteUnsupportedError(str(err)) from None
                        raise
                    return (time.perf_counter() - t0) * 1000.0
                finally:
                    client.delete_project(pname)

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_single_op(
            "add_column",
            {
                "op": "add_column",
                "name": "name_upper",
                "column": COL_NAME,
                "expression": "value.toUppercase()",
                "insert_at": 2,
            },
        )
        bench_single_op(
            "remove_column",
            {"op": "remove_column", "column": COL_NOTES},
        )

        def bench_history_op(metric: str, op_payload: dict[str, Any]) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                pname = next_proj("op")
                qp = urllib.parse.quote(pname, safe="")
                client.import_csv(pname, csv_bytes)
                try:
                    t0 = time.perf_counter()
                    client.post_json(
                        f"/api/projects/{qp}/operations",
                        {"past": [op_payload], "future": []},
                        timeout=timeout,
                    )
                    return (time.perf_counter() - t0) * 1000.0
                finally:
                    client.delete_project(pname)

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_history_op(
            "rename_column",
            {"op": "rename_column", "index": COL_NOTES, "old": "notes", "new": "notes_renamed"},
        )
        bench_history_op(
            "move_column",
            {"op": "move_column", "from": COL_CITY, "to": 1, "old_key_column_index": 0},
        )

        # 2c. history_apply: extract real 2-transform history JSON, replay onto fresh project.
        if want("history_apply"):
            prep_name = next_proj("hprep")
            prep_q = urllib.parse.quote(prep_name, safe="")
            try:
                client.import_csv(prep_name, csv_bytes)
                client.mcp_call(
                    "transform_column",
                    {
                        "name": prep_name,
                        "column": COL_NAME,
                        "expression": "value.trim().toLowercase()",
                        "on_error": "keep_original",
                    },
                    timeout=timeout,
                )
                client.mcp_call(
                    "transform_column",
                    {
                        "name": prep_name,
                        "column": COL_NAME,
                        "expression": 'if(isBlank(value), "x", value)',
                        "on_error": "keep_original",
                    },
                    timeout=timeout,
                )
                extracted = client.get_json(f"/api/projects/{prep_q}/history", timeout=timeout)
                extracted_bytes = json.dumps(extracted, separators=(",", ":")).encode("utf-8")
            except Exception as err:
                log(f"WARNING: history_apply prep ({scale}) failed: {err}")
                emit(scale, "history_apply", "FAILED")
                extracted_bytes = None
                ok = False
            finally:
                client.delete_project(prep_name)

            if extracted_bytes is not None:
                if len(extracted_bytes) > MAX_REQUEST_BYTES:
                    log(
                        f"NOTE: history_apply ({scale}) payload ({len(extracted_bytes):,} bytes) "
                        f"exceeds MAX_REQUEST_BYTES ({MAX_REQUEST_BYTES:,} bytes); emitting UNSUPPORTED"
                    )
                    emit(scale, "history_apply", "UNSUPPORTED")
                else:
                    def run_history_apply() -> float:
                        pname = next_proj("happ")
                        qp = urllib.parse.quote(pname, safe="")
                        client.import_csv(pname, csv_bytes)
                        try:
                            t0 = time.perf_counter()
                            client.request(
                                "POST",
                                f"/api/projects/{qp}/operations",
                                body=extracted_bytes,
                                content_type="application/json",
                                timeout=timeout,
                            )
                            return (time.perf_counter() - t0) * 1000.0
                        finally:
                            client.delete_project(pname)

                    if not timed_median(scale, "history_apply", reps, run_history_apply):
                        ok = False

        # 3. Preview expression.
        if want("preview_expression"):
            def run_preview() -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/preview",
                    {
                        "column": COL_NAME,
                        "expression": "value.trim().toLowercase()",
                        "on_error": "keep_original",
                        "limit": 3,
                    },
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "preview_expression", reps, run_preview):
                ok = False

        # 3b. Undo / Redo transform on pid_first.
        if want("undo_transform") or want("redo_transform"):
            undo_samples: list[float] = []
            redo_samples: list[float] = []
            undo_failed = False
            redo_failed = False
            for _ in range(reps):
                try:
                    client.mcp_call(
                        "transform_column",
                        {
                            "name": pid_first,
                            "column": COL_NAME,
                            "expression": "value.trim().toLowercase()",
                            "on_error": "keep_original",
                        },
                        timeout=timeout,
                    )
                    t0 = time.perf_counter()
                    client.post_json(f"/api/projects/{q_first}/undo", {}, timeout=timeout)
                    undo_samples.append((time.perf_counter() - t0) * 1000.0)
                except Exception as err:
                    log(f"WARNING: undo_transform ({scale}) failed: {err}")
                    undo_failed = True
                    redo_failed = True
                    break

                if want("redo_transform"):
                    try:
                        t0 = time.perf_counter()
                        client.post_json(f"/api/projects/{q_first}/redo", {}, timeout=timeout)
                        redo_samples.append((time.perf_counter() - t0) * 1000.0)
                        client.post_json(f"/api/projects/{q_first}/undo", {}, timeout=timeout)
                    except Exception as err:
                        log(f"WARNING: redo_transform ({scale}) failed: {err}")
                        redo_failed = True

            if want("undo_transform"):
                if undo_failed or not undo_samples:
                    emit(scale, "undo_transform", "FAILED")
                    ok = False
                else:
                    med = statistics.median(undo_samples)
                    emit(scale, "undo_transform", med)
                    log(f"   undo_transform ({scale}): {med:.1f} ms")
            if want("redo_transform"):
                if redo_failed or not redo_samples:
                    emit(scale, "redo_transform", "FAILED")
                    ok = False
                else:
                    med = statistics.median(redo_samples)
                    emit(scale, "redo_transform", med)
                    log(f"   redo_transform ({scale}): {med:.1f} ms")

        # 3c. History Extract (GET /history).
        if want("history_extract"):
            def run_hist_extract() -> float:
                t0 = time.perf_counter()
                client.request("GET", f"/api/projects/{q_first}/history", timeout=timeout)
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "history_extract", reps, run_hist_extract):
                ok = False

        # 3d. Facets & Search.
        def bench_facet(metric: str, payload: dict[str, Any]) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                t0 = time.perf_counter()
                client.post_json(f"/api/projects/{q_first}/facets", payload, timeout=timeout)
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_facet("text_facet", {"type": "text", "column": COL_CITY})
        bench_facet("numeric_facet", {"type": "numeric", "column": COL_AGE})
        bench_facet("blank_facet", {"type": "blank", "column": COL_NOTES})
        bench_facet("duplicates_facet", {"type": "duplicates", "column": COL_CITY})

        if want("text_filter"):
            def run_search() -> float:
                t0 = time.perf_counter()
                client.mcp_call(
                    "search",
                    {"name": pid_first, "query": "smith", "limit": 100},
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "text_filter", reps, run_search):
                ok = False

        # 3e. History revert-to-entry (2 transforms prep outside timer, then revert to 0).
        if want("history_revert_to"):
            def run_revert() -> float:
                pname = next_proj("rev")
                qp = urllib.parse.quote(pname, safe="")
                client.import_csv(pname, csv_bytes)
                try:
                    client.mcp_call(
                        "transform_column",
                        {
                            "name": pname,
                            "column": COL_NAME,
                            "expression": "value.trim().toLowercase()",
                            "on_error": "keep_original",
                        },
                        timeout=timeout,
                    )
                    client.mcp_call(
                        "transform_column",
                        {
                            "name": pname,
                            "column": COL_NAME,
                            "expression": 'if(isBlank(value), "x", value)',
                            "on_error": "keep_original",
                        },
                        timeout=timeout,
                    )
                    t0 = time.perf_counter()
                    client.post_json(
                        f"/api/projects/{qp}/history/revert",
                        {"past_len": 0},
                        timeout=timeout,
                    )
                    return (time.perf_counter() - t0) * 1000.0
                finally:
                    client.delete_project(pname)

            if not timed_median(scale, "history_revert_to", reps, run_revert):
                ok = False

        # 3f. Sort ascending, multi-key sort & Rows/Records mode toggle.
        if want("sort_asc"):
            def run_sort_asc() -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/rows",
                    {"offset": 0, "limit": 50, "sort_column": COL_NAME, "sort_dir": "asc"},
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "sort_asc", reps, run_sort_asc):
                ok = False

        if want("multi_key_sort"):
            def run_multi_sort() -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/rows",
                    {
                        "offset": 0,
                        "limit": 50,
                        "sorting": [
                            {"column": COL_NAME, "direction": "asc"},
                            {"column": COL_CITY, "direction": "asc"},
                        ],
                    },
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "multi_key_sort", reps, run_multi_sort):
                ok = False

        if want("mode_toggle"):
            def run_mode_toggle() -> float:
                t0 = time.perf_counter()
                try:
                    client.post_json(
                        f"/api/projects/{q_first}/mode",
                        {"mode": "records"},
                        timeout=timeout,
                    )
                except HttpStatusError as err:
                    if err.status in (404, 405):
                        raise RouteUnsupportedError(str(err)) from None
                    raise
                ms = (time.perf_counter() - t0) * 1000.0
                # Restore rows mode outside timing so subsequent reps and metrics run in rows mode.
                client.post_json(
                    f"/api/projects/{q_first}/mode",
                    {"mode": "rows"},
                    timeout=timeout,
                )
                return ms

            if not timed_median(scale, "mode_toggle", reps, run_mode_toggle):
                ok = False

        # 3g. Row annotations (Star / Flag) on pid_first, undone between reps.
        def bench_row_annotation(metric: str, op_name: str) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/operations",
                    {
                        "past": [
                            {
                                "op": op_name,
                                "changes": [{"row": 0, "old": False, "new": True}],
                            }
                        ],
                        "future": [],
                    },
                    timeout=timeout,
                )
                ms = (time.perf_counter() - t0) * 1000.0
                client.post_json(f"/api/projects/{q_first}/undo", {}, timeout=timeout)
                return ms

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_row_annotation("star_row", "star_rows")
        bench_row_annotation("flag_row", "flag_rows")

        # 3h. Clustering methods on `name`.
        def bench_cluster(metric: str, payload: dict[str, Any]) -> None:
            nonlocal ok
            if not want(metric):
                return

            def run_once() -> float:
                t0 = time.perf_counter()
                client.post_json(f"/api/projects/{q_first}/cluster", payload, timeout=timeout)
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, metric, reps, run_once):
                ok = False

        bench_cluster("compute_clusters", {"method": "fingerprint", "column": COL_NAME})
        bench_cluster("cluster_ngram", {"method": "ngram_fingerprint", "column": COL_NAME, "n": 2})
        bench_cluster("cluster_cologne", {"method": "cologne", "column": COL_NAME})
        bench_cluster("cluster_daitch_mokotoff", {"method": "daitch_mokotoff", "column": COL_NAME})
        bench_cluster("cluster_beider_morse", {"method": "beider_morse", "column": COL_NAME})
        bench_cluster("cluster_metaphone3", {"method": "metaphone3", "column": COL_NAME})
        bench_cluster(
            "cluster_knn_levenshtein",
            {
                "method": "knn",
                "column": COL_NAME,
                "distance": "levenshtein",
                "max_distance": 0.25,
                "block_size": 6,
            },
        )

        # 4. Exports.
        for fmt in ("csv", "tsv", "html", "xlsx", "ods", "sql"):
            metric = f"export_rows_{fmt}"
            if not want(metric):
                continue
            if scale == "1m" and fmt in ("xlsx", "ods"):
                continue

            def run_export(fmt_name: str = fmt) -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/export",
                    {"format": fmt_name},
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, metric, reps, run_export):
                ok = False

        if want("export_rows_template"):
            def run_tpl() -> float:
                t0 = time.perf_counter()
                client.post_json(
                    f"/api/projects/{q_first}/export",
                    {"format": "template", "template": TEMPLATE_EXPORT},
                    timeout=timeout,
                )
                return (time.perf_counter() - t0) * 1000.0

            if not timed_median(scale, "export_rows_template", reps, run_tpl):
                ok = False

        archive_bytes: Optional[bytes] = None
        need_export_archive = want("export_project_archive")
        need_import_archive = scale == "10k" and want("import_project_archive")
        if need_export_archive:
            def run_archive() -> float:
                nonlocal archive_bytes
                t0 = time.perf_counter()
                _, raw = client.post_json(
                    f"/api/projects/{q_first}/export",
                    {"format": "archive"},
                    timeout=timeout,
                )
                ms = (time.perf_counter() - t0) * 1000.0
                archive_bytes = raw
                return ms

            if not timed_median(scale, "export_project_archive", reps, run_archive):
                ok = False
        elif need_import_archive:
            try:
                _, raw = client.post_json(
                    f"/api/projects/{q_first}/export",
                    {"format": "archive"},
                    timeout=timeout,
                )
                archive_bytes = raw
            except Exception as err:
                log(f"WARNING: archive setup for import_project_archive ({scale}) failed: {err}")

        if need_import_archive:
            if archive_bytes is None:
                log(
                    "WARNING: import_project_archive (10k) skipped because "
                    "export_project_archive did not produce bytes"
                )
                emit(scale, "import_project_archive", "FAILED")
                ok = False
            elif len(archive_bytes) > MAX_CSV_IMPORT_BYTES:
                log(
                    f"NOTE: import_project_archive (10k) payload ({len(archive_bytes):,} bytes) "
                    f"exceeds MAX_CSV_IMPORT_BYTES ({MAX_CSV_IMPORT_BYTES:,} bytes); emitting UNSUPPORTED"
                )
                emit(scale, "import_project_archive", "UNSUPPORTED")
            else:
                archive_payload = archive_bytes

                def run_import_archive() -> float:
                    pname = next_proj("imp-archive")
                    created = False
                    try:
                        ms = client.import_format(
                            pname,
                            "archive",
                            archive_payload,
                            "application/gzip",
                            timeout=timeout,
                        )
                        created = True
                        return ms
                    finally:
                        if created:
                            client.delete_project(pname)

                if not timed_median(scale, "import_project_archive", reps, run_import_archive):
                    ok = False
    finally:
        if pid_first is not None:
            client.delete_project(pid_first)

    return ok


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="HTTP benchmark driver for `refiners-srv` (pure Python 3 stdlib)."
    )
    parser.add_argument(
        "--bin",
        dest="binary",
        default=None,
        help="Path to refiners-srv binary (defaults to target/release or target/debug).",
    )
    parser.add_argument(
        "--data-dir",
        default=None,
        help="Directory containing customers_<scale>.csv (default: scripts/data).",
    )
    parser.add_argument(
        "--scales",
        "--sizes",
        dest="scales",
        default=None,
        help="Comma-separated dataset scales, e.g. 10k,100k,1m.",
    )
    parser.add_argument(
        "--only-metrics",
        dest="only_metrics",
        default=None,
        help="Comma-separated `metric` or `scale:metric` specs to run.",
    )
    parser.add_argument(
        "--reps",
        type=int,
        default=1,
        help="Repetitions per metric (median reported; default: 1).",
    )
    parser.add_argument(
        "--profile",
        choices=("common", "dev", "exhaustive"),
        default="common",
        help="Benchmark profile matching bench_or.sh (default: common).",
    )
    parser.add_argument("--common", action="store_const", const="common", dest="profile")
    parser.add_argument("--dev", action="store_const", const="dev", dest="profile")
    parser.add_argument("--exhaustive", action="store_const", const="exhaustive", dest="profile")
    parser.add_argument(
        "--token-env",
        default=None,
        help="Optional env var name containing a preconfigured bearer token.",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=120.0,
        help="Per-request HTTP timeout in seconds (default: 120).",
    )
    parser.add_argument(
        "--startup-timeout",
        type=float,
        default=30.0,
        help="Timeout waiting for /api/health after spawn (default: 30).",
    )
    args = parser.parse_args(argv)
    if args.reps < 1:
        parser.error("--reps must be a positive integer")
    if args.scales is None:
        args.scales = "10k,100k" if args.profile == "dev" else "10k,100k,1m"
    return args


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    only_filter = parse_only_metrics(args.only_metrics)
    repo_root = Path(__file__).resolve().parent.parent
    data_dir = (
        Path(args.data_dir)
        if args.data_dir
        else repo_root / "scripts" / "data"
    )
    if not data_dir.is_absolute():
        data_dir = (repo_root / data_dir).resolve()

    try:
        binary = resolve_binary(repo_root, args.binary)
    except FileNotFoundError as err:
        log(f"ERROR: {err}")
        return 1

    only_app_start = only_filter == {("app", "app_start")} or only_filter == {(None, "app_start")}
    scales = [s.strip() for s in args.scales.split(",") if s.strip()]
    if not scales and not only_app_start:
        log("ERROR: --scales produced an empty scale list")
        return 2

    server = ServerProcess(
        binary,
        token_env=args.token_env,
        startup_timeout=args.startup_timeout,
    )
    status = 0
    proj_counter = [0]
    try:
        client = server.start()
        assert server.app_start_ms is not None
        if only_filter is None or want_metric(args.profile, "app_start", "app", only_filter):
            emit("app", "app_start", server.app_start_ms)
        log(
            f"refiners-srv ready at {server.base_url} "
            f"(app_start: {server.app_start_ms:.1f} ms; token acquired, redacted); "
            f"profile={args.profile}, reps={args.reps}, scales={','.join(scales)}"
        )
        if only_app_start:
            return 0
        for scale in scales:
            csv_path = data_dir / f"customers_{scale}.csv"
            if not csv_path.is_file():
                log(f"WARNING: dataset {csv_path} not found; skipping {scale}")
                status = 1
                continue
            if not run_scale(
                client,
                scale,
                csv_path,
                args.profile,
                args.reps,
                proj_counter,
                args.timeout,
                only_filter=only_filter,
            ):
                status = 1
    except Exception as err:
        log(f"ERROR: {sanitize_error(str(err), server.token)}")
        status = 1
    finally:
        server.stop()

    return status


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
