#!/usr/bin/env python3
"""Automated headless browser benchmark for REFINErs UI (crates/refiners-app).

Supports three benchmark tiers (--profile common|dev|exhaustive):
  common      10 most common shared features (default)
  dev         REFINErs bottleneck targets across 10K & 100K
  exhaustive  All UI-reachable parallel features

Outputs machine-readable lines on STDOUT:
  UI_RESULT|<scale>|<metric>|<ms|UNSUPPORTED>
"""

import argparse
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from playwright.sync_api import sync_playwright

ALL_TRANSFORMS = [
    ("transform_trim_lower", "value.trim().toLowercase()"),
    ("transform_if_blank", 'if(isBlank(value), "x", value)'),
    ("transform_if_lazy", 'if(value == "___never___", value.substring(99), value)'),
    ("transform_cells_city", 'cells["city"]'),
    ("transform_noop", "value"),
]

COMMON_TRANSFORMS = [
    ("transform_trim_lower", "value.trim().toLowercase()"),
]

CLUSTER_METHODS = [
    ("compute_clusters", "fingerprint"),
    ("cluster_ngram", "n-gram fingerprint (n=2)"),
    ("cluster_cologne", "cologne phonetic"),
    ("cluster_daitch_mokotoff", "daitch-mokotoff phonetic"),
    ("cluster_beider_morse", "beider-morse phonetic"),
    ("cluster_metaphone3", "metaphone3 phonetic"),
    ("cluster_knn_levenshtein", "kNN - Levenshtein"),
]

ALL_EXPORTS = [
    ("CSV", "csv", "export_rows_csv"),
    ("TSV", "tsv", "export_rows_tsv"),
    ("HTML", "html", "export_rows_html"),
    ("Template", "txt", "export_rows_template"),
    ("XLSX", "xlsx", "export_rows_xlsx"),
    ("ODS", "ods", "export_rows_ods"),
    ("SQL", "sql", "export_rows_sql"),
    ("Project archive", "tar.gz", "export_project_archive"),
]

PROFILE_METRICS = {
    "common": (
        "wasm_mount",
        "create_project",
        "preview_expression",
        "transform_trim_lower",
        "undo_transform",
        "redo_transform",
        "text_facet",
        "sort_asc",
        "compute_clusters",
        "export_rows_csv",
    ),
    "dev": (
        "wasm_mount",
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
    ),
    "exhaustive": (
        "wasm_mount",
        "create_project",
        "import_tsv",
        "import_json",
        "import_xml",
        "import_xlsx",
        "import_ods",
        "import_project_archive",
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
        "export_rows_xlsx",
        "export_rows_ods",
        "export_rows_sql",
        "export_project_archive",
    ),
}


def find_browser_executable():
    for candidate in ("google-chrome", "chromium", "chromium-browser"):
        path = shutil.which(candidate)
        if path:
            return path
    return None


def wait_for_server(url: str, timeout_s: float = 60.0) -> None:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2) as resp:
                if resp.status == 200:
                    return
        except Exception:
            time.sleep(0.5)
    raise RuntimeError(f"Timed out waiting for devserver at {url}")


def set_workspace_open(page, want_open: bool):
    details = page.locator('details:has(> summary:has-text("Workspace"))').first
    is_open = details.evaluate("el => el.open")
    if is_open != want_open:
        details.locator('> summary').click()


def set_layout(page, layout: str):
    set_workspace_open(page, True)
    try:
        page.locator('select[aria-label="Presentation layout"]').select_option(layout)
    finally:
        set_workspace_open(page, False)


def switch_to_modular(page):
    set_layout(page, "modular")


def time_dom_action(
    page,
    action_fn,
    ready_js: str,
    event_name: str = "click",
    timeout_ms: int = 60000,
) -> float:
    """Measure browser-side latency from DOM event dispatch until `ready_js`
    is truthy and the next `requestAnimationFrame` paint callback runs.

    Timing starts in a capture-phase DOM listener when the real click/change
    event fires, excluding Playwright's pre-action locator resolution, 2-rAF
    stability checks, and CDP round-trips (for apples-to-apples comparison
    with bench_or.sh's curl API timings) while keeping full DOM assertions
    and paint settlement.
    """
    page.evaluate(
        """({ eventName, readySrc, timeoutMs }) => {
            if (window.__benchTimerCancel) {
                window.__benchTimerCancel();
            }
            const ready = eval('(' + readySrc + ')');
            let done = false;
            let resolveFn;
            let rejectFn;
            const promise = new Promise((resolve, reject) => {
                resolveFn = resolve;
                rejectFn = reject;
            });
            let mo = null;
            let rafId = null;
            let timerId = null;
            let startedAt = 0;

            const cleanup = () => {
                document.removeEventListener(eventName, onEvent, true);
                if (mo) { mo.disconnect(); mo = null; }
                if (rafId !== null) { cancelAnimationFrame(rafId); rafId = null; }
                if (timerId !== null) { clearTimeout(timerId); timerId = null; }
            };

            window.__benchTimerCancel = () => {
                if (!done) {
                    done = true;
                    cleanup();
                    rejectFn(new Error('bench timer cancelled'));
                }
            };

            const finish = () => {
                if (done) return;
                done = true;
                cleanup();
                requestAnimationFrame(() => {
                    resolveFn(performance.now() - startedAt);
                });
            };

            const check = () => {
                if (done) return;
                try {
                    if (ready()) {
                        finish();
                        return;
                    }
                } catch (_err) {
                    // Retry on next mutation/frame if DOM is mid-update.
                }
                rafId = requestAnimationFrame(check);
            };

            const onEvent = () => {
                document.removeEventListener(eventName, onEvent, true);
                startedAt = performance.now();
                timerId = setTimeout(() => {
                    if (!done) {
                        done = true;
                        cleanup();
                        rejectFn(new Error('Timed out waiting for DOM condition: ' + readySrc));
                    }
                }, timeoutMs);
                mo = new MutationObserver(() => {
                    if (done) return;
                    try {
                        if (ready()) finish();
                    } catch (_err) {}
                });
                mo.observe(document.body, {
                    childList: true,
                    subtree: true,
                    characterData: true,
                    attributes: true,
                });
                rafId = requestAnimationFrame(check);
            };

            document.addEventListener(eventName, onEvent, true);
            window.__benchTimerPromise = promise;
        }""",
        {"eventName": event_name, "readySrc": ready_js, "timeoutMs": timeout_ms},
    )
    action_fn()
    return float(page.evaluate("() => window.__benchTimerPromise"))


def import_file_timed(page, file_path: str, expected_rows_text: str) -> float:
    page.get_by_role("tab", name="Import", exact=True).click()
    file_input = page.locator('input[type="file"][accept*=".csv"]').first

    t1 = time.perf_counter()
    file_input.set_input_files(file_path)
    page.wait_for_function(
        "() => document.body.innerText.includes('detected format:')",
        timeout=60000,
    )
    file_read_ms = (time.perf_counter() - t1) * 1000.0

    import_render_ms = time_dom_action(
        page,
        lambda: page.get_by_role("button", name="Import (replaces grid)", exact=True).click(),
        f"() => document.body.innerText.includes('{expected_rows_text}')",
        timeout_ms=120000,
    )
    return file_read_ms + import_render_ms


def safe_run(metrics: dict, label: str, key: str, verbose: bool, fn):
    try:
        val = fn()
        if val is not None:
            metrics[key] = val
            if verbose:
                print(f"  [{label}] {key}: {val:.1f} ms", file=sys.stderr, flush=True)
    except Exception as exc:
        if verbose:
            print(f"  [{label}] {key}: UNSUPPORTED/FAILED ({exc})", file=sys.stderr, flush=True)


def parse_only_metrics(raw):
    if not raw:
        return None
    specs = set()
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


def metric_allowed(metric, scale, only_filter):
    if only_filter is None:
        return True
    sc = scale.lower()
    return (None, metric) in only_filter or (sc, metric) in only_filter


def run_once(
    playwright,
    url: str,
    profile: str,
    label: str,
    csv_path: str,
    expected_rows_text: str,
    executable_path,
    verbose: bool,
    only_filter=None,
):
    want = {
        k for k in PROFILE_METRICS[profile]
        if metric_allowed(k, label, only_filter)
    }
    if not want:
        return {}
    launch_kwargs = {"headless": True}
    if executable_path:
        launch_kwargs["executable_path"] = executable_path
    browser = playwright.chromium.launch(**launch_kwargs)
    metrics = {}
    tmp_dir = tempfile.mkdtemp(prefix="refiners_bench_")
    archive_path = None
    try:
        page = browser.new_page(accept_downloads=True)
        t0 = time.perf_counter()
        page.goto(url, wait_until="domcontentloaded")
        page.wait_for_function(
            "() => document.querySelectorAll('button').length > 5",
            timeout=30000,
        )
        mount_ms = (time.perf_counter() - t0) * 1000.0
        if "wasm_mount" in want:
            metrics["wasm_mount"] = mount_ms
            if verbose:
                print(f"  [{label}] wasm_mount: {mount_ms:.1f} ms", file=sys.stderr, flush=True)

        if want == {"wasm_mount"}:
            return metrics

        switch_to_modular(page)

        # CSV Import
        page.locator('button:has-text("+ Import data")').click()
        create_ms = import_file_timed(page, csv_path, expected_rows_text)
        if "create_project" in want:
            metrics["create_project"] = create_ms
            if verbose:
                print(f"  [{label}] create_project: {create_ms:.1f} ms", file=sys.stderr, flush=True)

        # Transform & Preview & Undo & Redo
        page.get_by_role("tab", name="Transform", exact=True).click()
        page.locator('select[aria-label="Transform column"]').select_option("1")
        expr_input = page.locator("#transform-expr")
        apply_btn = page.get_by_role("button", name="Apply", exact=True).last
        preview_btn = page.get_by_role("button", name="Preview", exact=True).last
        undo_btn = page.get_by_role("button", name="Undo", exact=True).first
        redo_btn = page.get_by_role("button", name="Redo", exact=True).first

        if "preview_expression" in want:
            def do_preview():
                expr_input.fill("value.trim().toLowercase()")
                return time_dom_action(
                    page,
                    lambda: preview_btn.click(),
                    "() => document.body.innerText.includes('preview (non-mutating)')",
                    timeout_ms=30000,
                )

            safe_run(metrics, label, "preview_expression", verbose, do_preview)

        active_transforms = COMMON_TRANSFORMS if profile == "common" else ALL_TRANSFORMS
        need_undo_redo_setup = (
            ("undo_transform" in want or "redo_transform" in want)
            and not any(k in want for k, _ in active_transforms)
        )
        undo_times = []
        redo_times = []
        for key, g_expr in active_transforms:
            is_setup = need_undo_redo_setup and key == "transform_trim_lower"
            if key not in want and not is_setup:
                continue
            expr_input.fill(g_expr)
            elapsed = time_dom_action(
                page,
                lambda: apply_btn.click(),
                "() => document.body.innerText.includes('applied transform to') || document.body.innerText.includes('transform failed:')",
                timeout_ms=120000,
            )
            failed = page.evaluate("() => document.body.innerText.includes('transform failed:')")
            if failed:
                err_txt = page.evaluate(
                    "() => document.body.innerText.split('\\n').find(l => l.includes('transform failed:')) || 'transform failed'"
                )
                raise RuntimeError(f"{key} ({g_expr}) failed: {err_txt}")
            if key in want:
                metrics[key] = elapsed
                if verbose:
                    print(f"  [{label}] {key}: {elapsed:.1f} ms", file=sys.stderr, flush=True)

            if undo_btn.is_enabled():
                undo_times.append(
                    time_dom_action(
                        page,
                        lambda: undo_btn.click(),
                        "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                        timeout_ms=60000,
                    )
                )

                if "redo_transform" in want and not redo_times and redo_btn.is_enabled():
                    redo_times.append(
                        time_dom_action(
                            page,
                            lambda: redo_btn.click(),
                            "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Redo'); return b && b.disabled; }",
                            timeout_ms=60000,
                        )
                    )
                    if undo_btn.is_enabled():
                        undo_btn.click()
                        page.wait_for_function(
                            "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                            timeout=60000,
                        )

        if "undo_transform" in want and undo_times:
            metrics["undo_transform"] = statistics.median(undo_times)
            if verbose:
                print(f"  [{label}] undo_transform: {metrics['undo_transform']:.1f} ms", file=sys.stderr, flush=True)
        if "redo_transform" in want and redo_times:
            metrics["redo_transform"] = statistics.median(redo_times)
            if verbose:
                print(f"  [{label}] redo_transform: {metrics['redo_transform']:.1f} ms", file=sys.stderr, flush=True)

        # History Extract / Apply (exhaustive)
        if "history_extract" in want or "history_apply" in want:
            def close_history_modal():
                close_btn = page.get_by_role("button", name="Close", exact=True)
                if close_btn.count() > 0 and close_btn.first.is_visible():
                    close_btn.first.click()

            def undo_to_baseline():
                while undo_btn.is_enabled():
                    undo_btn.click()
                    page.wait_for_timeout(50)

            def do_history_extract_apply():
                try:
                    # Record 2 operations into history first
                    for g_expr in ("value.trim().toLowercase()", 'if(isBlank(value), "x", value)'):
                        expr_input.fill(g_expr)
                        apply_btn.click()
                        page.wait_for_function(
                            "() => document.body.innerText.includes('applied transform to')",
                            timeout=120000,
                        )
                    set_workspace_open(page, True)
                    try:
                        ext_ms = time_dom_action(
                            page,
                            lambda: page.get_by_role("button", name="Extract", exact=True).click(),
                            "() => document.body.innerText.includes('extracted ')",
                            timeout_ms=30000,
                        )
                        if "history_extract" in want:
                            metrics["history_extract"] = ext_ms
                            if verbose:
                                print(f"  [{label}] history_extract: {ext_ms:.1f} ms", file=sys.stderr, flush=True)
                        close_history_modal()
                    finally:
                        set_workspace_open(page, False)

                    # Undo back to baseline before Apply
                    undo_to_baseline()

                    if "history_apply" in want:
                        set_workspace_open(page, True)
                        try:
                            page.get_by_role("button", name="Apply", exact=True).first.click()
                            apply_ops_btn = page.get_by_role("button", name="Apply operations", exact=True)
                            apply_ops_btn.wait_for(state="visible", timeout=10000)
                            app_ms = time_dom_action(
                                page,
                                lambda: apply_ops_btn.click(),
                                "() => document.body.innerText.includes('applied 2 history operation')",
                                timeout_ms=120000,
                            )
                            metrics["history_apply"] = app_ms
                            if verbose:
                                print(f"  [{label}] history_apply: {app_ms:.1f} ms", file=sys.stderr, flush=True)
                            close_history_modal()
                        finally:
                            set_workspace_open(page, False)
                finally:
                    close_history_modal()
                    set_workspace_open(page, False)
                    undo_to_baseline()

            try:
                do_history_extract_apply()
            except Exception as exc:
                if verbose:
                    print(f"  [{label}] history_extract/apply: UNSUPPORTED/FAILED ({exc})", file=sys.stderr, flush=True)

        if "history_revert_to" in want:
            def do_history_revert():
                for step, g_expr in enumerate(
                    ("value.trim().toLowercase()", 'if(isBlank(value), "x", value)'),
                    start=1,
                ):
                    expr_input.fill(g_expr)
                    apply_btn.click()
                    page.wait_for_function(
                        f"() => Array.from(document.querySelectorAll('[role=\"tab\"]')).some(el => /^Undo {step}\\//.test((el.textContent || '').trim()))",
                        timeout=120000,
                    )
                undo_tab = page.get_by_role("tab", name="Undo ", exact=False).first
                undo_tab.click()
                base_btn = page.get_by_role("button", name="0. Create project", exact=True)
                base_btn.wait_for(state="visible", timeout=10000)
                ms = time_dom_action(
                    page,
                    lambda: base_btn.click(),
                    "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                    timeout_ms=60000,
                )
                page.get_by_role("tab", name="Transform", exact=True).click()
                return ms

            safe_run(metrics, label, "history_revert_to", verbose, do_history_revert)
            while undo_btn.is_enabled():
                undo_btn.click()
                page.wait_for_timeout(50)

        # Column Operations (add_column, rename_column, move_column, remove_column)
        col_op_sel = page.locator('select[aria-label="Column operations target column"]')
        if "add_column" in want:
            def do_add_col():
                col_op_sel.select_option("1")
                row = page.locator('div:has(> button:text-is("Add column"))')
                row.locator("input").nth(0).fill("name_upper")
                row.locator("input").nth(1).fill("value.toUppercase()")
                ms = time_dom_action(
                    page,
                    lambda: page.get_by_role("button", name="Add column", exact=True).click(),
                    "() => document.body.innerText.includes(\"added column 'name_upper'\")",
                    timeout_ms=120000,
                )
                if undo_btn.is_enabled():
                    undo_btn.click()
                    page.wait_for_function(
                        "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                        timeout=60000,
                    )
                return ms

            safe_run(metrics, label, "add_column", verbose, do_add_col)

        if "move_column" in want:
            def do_move_col():
                col_op_sel.select_option("3")
                ms = time_dom_action(
                    page,
                    lambda: page.get_by_role("button", name="Move left", exact=True).click(),
                    "() => document.body.innerText.includes('moved column to index')",
                    timeout_ms=60000,
                )
                if undo_btn.is_enabled():
                    undo_btn.click()
                    page.wait_for_function(
                        "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                        timeout=60000,
                    )
                return ms

            safe_run(metrics, label, "move_column", verbose, do_move_col)

        if "rename_column" in want:
            def do_rename_col():
                page.get_by_role("button", name="Load current names", exact=True).click()
                ta = page.locator('div:has(> button:text-is("Apply bulk rename")) textarea')
                names = ta.input_value().splitlines()
                names[-1] = "notes_renamed"
                ta.fill("\n".join(names))
                ms = time_dom_action(
                    page,
                    lambda: page.get_by_role("button", name="Apply bulk rename", exact=True).click(),
                    "() => document.body.innerText.includes('renamed 1 column')",
                    timeout_ms=60000,
                )
                if undo_btn.is_enabled():
                    undo_btn.click()
                    page.wait_for_function(
                        "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                        timeout=60000,
                    )
                return ms

            safe_run(metrics, label, "rename_column", verbose, do_rename_col)

        if "remove_column" in want:
            def do_remove_col():
                col_op_sel.select_option("7")
                ms = time_dom_action(
                    page,
                    lambda: page.get_by_role("button", name="Remove column", exact=True).click(),
                    "() => document.body.innerText.includes('removed column 7')",
                    timeout_ms=60000,
                )
                if undo_btn.is_enabled():
                    undo_btn.click()
                    page.wait_for_function(
                        "() => { const b = Array.from(document.querySelectorAll('button')).find(x => x.textContent.trim() === 'Undo'); return b && b.disabled; }",
                        timeout=60000,
                    )
                return ms

            safe_run(metrics, label, "remove_column", verbose, do_remove_col)

        # Facets: Text Facet (`city`) & Numeric Facet (`age`)
        if any(k in want for k in ("text_facet", "numeric_facet", "blank_facet", "duplicates_facet")):
            page.get_by_role("tab", name="Facets", exact=True).click()
            facet_sel = page.locator('select[aria-label="Facet column"]')
            if facet_sel.count() == 0:
                facet_sel = page.locator('select:has(option[value="3"])').first

            if "text_facet" in want:
                def do_text_facet():
                    return time_dom_action(
                        page,
                        lambda: facet_sel.select_option("3"),
                        "() => document.body.innerText.includes('Facet — column \"city\"')",
                        event_name="change",
                        timeout_ms=60000,
                    )

                safe_run(metrics, label, "text_facet", verbose, do_text_facet)

            if "numeric_facet" in want:
                def do_numeric_facet():
                    return time_dom_action(
                        page,
                        lambda: facet_sel.select_option("4"),
                        "() => document.body.innerText.includes('Numeric facet (')",
                        event_name="change",
                        timeout_ms=60000,
                    )

                safe_run(metrics, label, "numeric_facet", verbose, do_numeric_facet)

            if "blank_facet" in want:
                def do_blank_facet():
                    summary = page.locator('details > summary:text-is("Blank facet")').first
                    summary.wait_for(state="visible", timeout=10000)
                    ms = time_dom_action(
                        page,
                        lambda: summary.click(),
                        "() => { const d = Array.from(document.querySelectorAll('details')).find(el => el.querySelector('summary')?.textContent?.trim() === 'Blank facet'); return d && d.innerText.length > 20; }",
                        timeout_ms=60000,
                    )
                    summary.click()
                    return ms

                safe_run(metrics, label, "blank_facet", verbose, do_blank_facet)

            if "duplicates_facet" in want:
                def do_dups_facet():
                    facet_sel.select_option("3")
                    summary = page.locator('details > summary:text-is("Duplicates facet")').first
                    summary.wait_for(state="visible", timeout=10000)
                    ms = time_dom_action(
                        page,
                        lambda: summary.click(),
                        "() => { const d = Array.from(document.querySelectorAll('details')).find(el => el.querySelector('summary')?.textContent?.trim() === 'Duplicates facet'); return d && d.innerText.length > 25; }",
                        timeout_ms=60000,
                    )
                    summary.click()
                    return ms

                safe_run(metrics, label, "duplicates_facet", verbose, do_dups_facet)

        # Search / Text filter (exhaustive)
        if "text_filter" in want:
            def do_text_filter():
                page.get_by_role("tab", name="Search", exact=True).click()
                page.locator("#search-column").select_option("1")
                page.locator("#search-query").fill("smith")
                return time_dom_action(
                    page,
                    lambda: page.get_by_role("button", name="Search", exact=True).click(),
                    "() => /\\d+ hits?/.test(document.body.innerText)",
                    timeout_ms=60000,
                )

            safe_run(metrics, label, "text_filter", verbose, do_text_filter)

        # Data grid operations: Sort ascending, Mode toggle, Star row, Flag row
        if any(k in want for k in ("sort_asc", "multi_key_sort", "mode_toggle", "star_row", "flag_row")):
            page.get_by_role("tab", name="Data", exact=True).click()

            if "sort_asc" in want:
                def do_sort():
                    set_layout(page, "openrefine")
                    try:
                        col_menu = page.locator('details > summary[title="Column actions"]').nth(1)
                        col_menu.wait_for(state="visible", timeout=5000)
                        col_menu.click()
                        sort_btn = col_menu.locator('..').get_by_role("button", name="Sort ascending (a–z)", exact=True)
                        ms = time_dom_action(
                            page,
                            lambda: sort_btn.click(),
                            "() => Array.from(document.querySelectorAll('button')).some(b => b.textContent.trim() === 'Clear sort' && b.offsetParent !== null)",
                            timeout_ms=60000,
                        )
                        clear_btn = page.get_by_role("button", name="Clear sort", exact=True).first
                        clear_btn.click()
                        return ms
                    finally:
                        set_layout(page, "modular")

                safe_run(metrics, label, "sort_asc", verbose, do_sort)

            if "multi_key_sort" in want:
                def do_multi_sort():
                    set_layout(page, "openrefine")
                    try:
                        col_menu = page.locator('details > summary[title="Column actions"]').nth(1)
                        col_menu.wait_for(state="visible", timeout=5000)
                        col_menu.click()
                        sort_btn = col_menu.locator('..').get_by_role("button", name="Sort ascending (a–z)", exact=True)
                        sort_btn.click()
                        sec_sel = page.locator('select[aria-label="Add secondary sort column"]')
                        sec_sel.wait_for(state="visible", timeout=60000)
                        sec_sel.select_option("3")
                        add_asc = page.get_by_role("button", name="+ asc", exact=True)
                        ms = time_dom_action(
                            page,
                            lambda: add_asc.click(),
                            "() => { const bar = Array.from(document.querySelectorAll('div')).find(d => Array.from(d.children).some(c => c.tagName === 'SPAN' && c.textContent?.trim() === 'Sort stack:')); return bar && (bar.textContent.match(/[↑↓]/g) || []).length >= 2; }",
                            timeout_ms=60000,
                        )
                        clear_btn = page.get_by_role("button", name="Clear sort", exact=True).first
                        clear_btn.click()
                        return ms
                    finally:
                        set_layout(page, "modular")

                safe_run(metrics, label, "multi_key_sort", verbose, do_multi_sort)

            if "mode_toggle" in want:
                def do_mode_toggle():
                    rec_btn = page.get_by_role("button", name="records", exact=True)
                    ms = time_dom_action(
                        page,
                        lambda: rec_btn.click(),
                        "() => document.body.innerText.includes('mode switched to Records')",
                        timeout_ms=60000,
                    )
                    page.get_by_role("button", name="rows", exact=True).click()
                    page.wait_for_function(
                        "() => document.body.innerText.includes('mode switched to Rows')",
                        timeout=60000,
                    )
                    return ms

                safe_run(metrics, label, "mode_toggle", verbose, do_mode_toggle)

            if "star_row" in want:
                def do_star():
                    star_btn = page.locator('button[aria-label="Star row"]').first
                    return time_dom_action(
                        page,
                        lambda: star_btn.click(),
                        "() => { const b = document.querySelector('button[aria-label=\"Unstar row\"]'); return !!b && b.offsetParent !== null; }",
                        timeout_ms=30000,
                    )

                safe_run(metrics, label, "star_row", verbose, do_star)

            if "flag_row" in want:
                def do_flag():
                    flag_btn = page.locator('button[aria-label="Flag row"]').first
                    return time_dom_action(
                        page,
                        lambda: flag_btn.click(),
                        "() => { const b = document.querySelector('button[aria-label=\"Unflag row\"]'); return !!b && b.offsetParent !== null; }",
                        timeout_ms=30000,
                    )

                safe_run(metrics, label, "flag_row", verbose, do_flag)

        # Clustering on `name` (column 1)
        cluster_keys = [k for k, _ in CLUSTER_METHODS if k in want]
        if cluster_keys:
            page.get_by_role("tab", name="Cluster", exact=True).click()
            page.locator('select[aria-label="Clustering column"]').select_option("1")
            method_sel = page.locator('div:has(> label:text-is("Method:")) select')
            for m_key, m_label in CLUSTER_METHODS:
                if m_key not in want:
                    continue

                def do_cluster(method_label=m_label):
                    if method_sel.count() > 0:
                        method_sel.select_option(method_label)
                    return time_dom_action(
                        page,
                        lambda: page.get_by_role("button", name="Cluster", exact=True).click(),
                        "() => document.body.innerText.includes('cluster(s) found') || document.body.innerText.includes('no multi-value clusters found')",
                        timeout_ms=120000,
                    )

                safe_run(metrics, label, m_key, verbose, do_cluster)

        # Exports
        need_import_archive = profile == "exhaustive" and label == "10K" and "import_project_archive" in want
        export_targets = [
            e for e in ALL_EXPORTS
            if e[2] in want or (need_import_archive and e[2] == "export_project_archive")
        ]
        if export_targets:
            page.get_by_role("tab", name="Export", exact=True).click()
            fmt_select = page.locator('select[aria-label="Export format"]')
            fmt_select.wait_for(state="visible", timeout=10000)
            for fmt, ext, m_key in export_targets:
                is_setup = m_key not in want

                def do_export(f_name=fmt, f_ext=ext, key_name=m_key):
                    nonlocal archive_path
                    opt_val = fmt_select.evaluate(
                        """(sel, fmt) => {
                            const f = fmt.toLowerCase();
                            const opt = Array.from(sel.options).find(o => {
                                const t = (o.textContent || o.value).toLowerCase().trim();
                                return t === f || t.includes(f);
                            });
                            return opt ? opt.value : null;
                        }""",
                        f_name,
                    )
                    if opt_val is None:
                        raise RuntimeError(f"Export option missing: {f_name}")
                    fmt_select.select_option(opt_val)
                    dl_btn = page.get_by_role("button", name=f"Download .{f_ext}", exact=True)
                    dl_btn.wait_for(state="visible", timeout=10000)
                    te = time.perf_counter()
                    with page.expect_download(timeout=120000) as dl_info:
                        dl_btn.click()
                    dl_path = dl_info.value.path()
                    ms = (time.perf_counter() - te) * 1000.0
                    if key_name == "export_project_archive" and dl_path:
                        dest = os.path.join(tmp_dir, "bench_archive.tar.gz")
                        shutil.copyfile(dl_path, dest)
                        archive_path = dest
                    return ms

                if is_setup:
                    try:
                        do_export()
                    except Exception as exc:
                        if verbose:
                            print(f"  [{label}] {m_key} (setup): FAILED ({exc})", file=sys.stderr, flush=True)
                else:
                    safe_run(metrics, label, m_key, verbose, do_export)

        # Exhaustive 10K multi-format imports (TSV, JSON, XML, XLSX, ODS, Project archive)
        if profile == "exhaustive" and label == "10K":
            data_dir = os.path.dirname(os.path.abspath(csv_path))
            fmt_imports = [
                ("import_tsv", os.path.join(data_dir, "customers_10k.tsv")),
                ("import_json", os.path.join(data_dir, "customers_10k.json")),
                ("import_xml", os.path.join(data_dir, "customers_10k.xml")),
                ("import_xlsx", os.path.join(data_dir, "customers_10k.xlsx")),
                ("import_ods", os.path.join(data_dir, "customers_10k.ods")),
            ]
            if archive_path and os.path.isfile(archive_path):
                fmt_imports.append(("import_project_archive", archive_path))
            for m_key, f_path in fmt_imports:
                if m_key in want and os.path.isfile(f_path):
                    safe_run(
                        metrics,
                        label,
                        m_key,
                        verbose,
                        lambda p=f_path: import_file_timed(page, p, expected_rows_text),
                    )

        return metrics
    finally:
        browser.close()
        shutil.rmtree(tmp_dir, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(description="Benchmark REFINErs UI in headless Chromium")
    parser.add_argument("--url", default="http://127.0.0.1:8080/", help="devserver or github.io URL")
    parser.add_argument("--reps", type=int, default=1, help="Repetitions per dataset (reports median)")
    parser.add_argument("--include-1m", action="store_true", help="Also benchmark customers_1m.csv")
    parser.add_argument("--scales", "--sizes", dest="scales", default=None, help="Comma-separated dataset scales (e.g. 10k,100k,1m)")
    parser.add_argument("--only-metrics", dest="only_metrics", default=None, help="Comma-separated metric or scale:metric specs to run")
    parser.add_argument("--profile", choices=("common", "dev", "exhaustive"), default="common", help="Benchmark profile")
    parser.add_argument("--common", dest="profile", action="store_const", const="common", help="Run common 10-feature profile")
    parser.add_argument("--dev", dest="profile", action="store_const", const="dev", help="Run dev bottleneck profile")
    parser.add_argument("--exhaustive", dest="profile", action="store_const", const="exhaustive", help="Run exhaustive parity profile")
    parser.add_argument("--quiet", action="store_true", help="Suppress live per-metric stderr progress")
    args = parser.parse_args()

    only_filter = parse_only_metrics(args.only_metrics)
    wait_for_server(args.url)
    executable_path = find_browser_executable()

    all_cases = {
        "10k": ("10K", "scripts/data/customers_10k.csv", "10000 rows"),
        "100k": ("100K", "scripts/data/customers_100k.csv", "100000 rows"),
        "1m": ("1M", "scripts/data/customers_1m.csv", "1000000 rows"),
    }
    if args.scales is not None:
        cases = []
        for s in (x.strip().lower() for x in args.scales.split(",") if x.strip()):
            if s not in all_cases:
                parser.error(f"unknown scale in --scales: {s} (expected 10k, 100k, or 1m)")
            cases.append(all_cases[s])
    else:
        cases = [all_cases["10k"], all_cases["100k"]]
        if args.include_1m and args.profile != "dev":
            cases.append(all_cases["1m"])

    for _, path, _ in cases:
        if not os.path.isfile(path):
            raise FileNotFoundError(f"Dataset not found: {path} (run `bash scripts/generate_datasets.sh`)")

    if args.profile == "exhaustive":
        need_xlsx = not os.path.isfile("scripts/data/customers_10k.xlsx")
        need_ods = not os.path.isfile("scripts/data/customers_10k.ods")
        if need_xlsx or need_ods:
            gen = os.path.join(os.path.dirname(os.path.abspath(__file__)), "generate_exhaustive_fixtures.py")
            subprocess.run([sys.executable, gen, "--csv", "scripts/data/customers_10k.csv"], check=True)

    metric_keys = PROFILE_METRICS[args.profile]

    with sync_playwright() as p:
        for label, path, expect in cases:
            selected_keys = [k for k in metric_keys if metric_allowed(k, label, only_filter)]
            if not selected_keys:
                continue
            runs = []
            for rep in range(1, args.reps + 1):
                if not args.quiet:
                    print(f"[{args.url} | {args.profile}] {label} rep {rep}/{args.reps}...", file=sys.stderr, flush=True)
                runs.append(run_once(p, args.url, args.profile, label, path, expect, executable_path, not args.quiet, only_filter=only_filter))
            for k in selected_keys:
                vals = [r[k] for r in runs if k in r]
                if len(vals) == len(runs) and vals:
                    med = statistics.median(vals)
                    print(f"UI_RESULT|{label.lower()}|{k}|{med:.1f} ms", flush=True)
                elif vals:
                    med = statistics.median(vals)
                    print(f"UI_RESULT|{label.lower()}|{k}|{med:.1f} ms", flush=True)
                elif label == "10K" or not k.startswith("import_") or k == "create_project":
                    print(f"UI_RESULT|{label.lower()}|{k}|UNSUPPORTED", flush=True)


if __name__ == "__main__":
    main()
