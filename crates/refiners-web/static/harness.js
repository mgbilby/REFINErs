// REFINErs wasm harness — ES module wiring the wasm-bindgen-generated
// bindings (./pkg/refiners_web.js) to the page. No hand-written wasm
// instantiation, no linear-memory views, no manual OPFS API calls:
// wasm-bindgen manages the JS<->Rust boundary and the `opfs` crate
// (Rust side) manages OPFS access.

import init, {
  add,
  demo_summary,
  grid_to_json,
  json_roundtrip_check,
  json_summary,
  opfs_available,
  save_project_opfs,
  load_project_opfs,
} from './pkg/refiners_web.js';

const statusEl = document.getElementById('status');
const summaryEl = document.getElementById('summary');
const logEl = document.getElementById('log');
const opfsStatusEl = document.getElementById('opfs-status');
const loadSummaryEl = document.getElementById('load-summary');
const saveBtn = document.getElementById('save-btn');
const loadBtn = document.getElementById('load-btn');

function log(line, cls) {
  const div = document.createElement('div');
  if (cls) div.className = cls;
  div.textContent = line;
  logEl.appendChild(div);
}

function setOpfsStatus(msg, cls) {
  opfsStatusEl.innerHTML = '';
  const span = document.createElement('span');
  if (cls) span.className = cls;
  span.textContent = msg;
  opfsStatusEl.appendChild(span);
}

function renderDemoSummary(summary, addResult) {
  statusEl.innerHTML = '<span class="ok">refiners-core is running in this browser tab.</span>';

  const h = document.createElement('div');
  h.innerHTML = `
    <p><code>add(2, 40) = ${addResult}</code> (wasm-bindgen export call)</p>
    <p>Grid: <strong>${summary.row_count}</strong> rows ×
       <strong>${summary.column_count}</strong> columns
       [${summary.columns.map(c => `"${c}"`).join(', ')}],
       mode <code>${summary.mode}</code>,
       key column <code>${summary.key_column}</code>.</p>
    <p><code>grid.records()</code> computed <strong>${summary.record_count}</strong> records
       (blank key cells continue the record above):</p>`;
  summaryEl.appendChild(h);

  const table = document.createElement('table');
  table.innerHTML = `
    <tr><th>record</th><th>rows (from–to)</th><th>row_count</th><th>key cell</th></tr>
    ${summary.records.map(r => `
      <tr><td>${r.index}</td><td>${r.from_row}–${r.to_row}</td>
          <td>${r.row_count}</td><td>"${r.key}"</td></tr>`).join('')}`;
  summaryEl.appendChild(table);

  log('demo_summary() JSON returned from wasm:');
  log(JSON.stringify(summary, null, 2));
}

async function saveToOpfs() {
  setOpfsStatus('saving…');
  try {
    const json = grid_to_json();
    const written = await save_project_opfs(json);
    setOpfsStatus(`saved ${written} bytes to OPFS file 'project.json'`, 'ok');
    log(`OPFS save: wrote ${written} bytes to 'project.json'`);
  } catch (e) {
    setOpfsStatus(`save failed: ${e.message ?? e}`, 'err');
    log(`OPFS save ERROR: ${e.message ?? e}`, 'err');
  }
}

async function loadFromOpfs() {
  setOpfsStatus('loading…');
  loadSummaryEl.innerHTML = '';
  try {
    const json = await load_project_opfs();
    const check = json_roundtrip_check(json);
    const summary = JSON.parse(json_summary(json));

    if (check === 1) {
      setOpfsStatus(
        `round-trip OK — loaded ${json.length} bytes from OPFS; ` +
        `GridDto -> Grid -> JSON is byte-identical`, 'ok');
    } else if (check === 0) {
      setOpfsStatus(
        `MISMATCH — loaded ${json.length} bytes from OPFS but re-serialization differs`, 'err');
    } else {
      setOpfsStatus('round-trip FAILED — JSON parse or grid validation error (see summary below)', 'err');
    }

    const heading = document.createElement('p');
    heading.textContent = 'Summary computed inside wasm from the loaded grid:';
    loadSummaryEl.appendChild(heading);

    const pre = document.createElement('pre');
    pre.textContent = JSON.stringify(summary, null, 2);
    loadSummaryEl.appendChild(pre);

    log(`OPFS load: json_roundtrip_check returned ${check}`);
    log('json_summary() returned:');
    log(JSON.stringify(summary, null, 2));
  } catch (e) {
    setOpfsStatus(`load failed: ${e.message ?? e}`, 'err');
    log(`OPFS load ERROR: ${e.message ?? e}`, 'err');
  }
}

async function main() {
  try {
    await init();
    log('wasm module initialized via wasm-bindgen init()', 'ok');

    // 1) Trivial export call.
    const addResult = add(2, 40);

    // 2) Demo grid + records summary, computed inside wasm.
    const summary = JSON.parse(demo_summary());
    renderDemoSummary(summary, addResult);

    // 3) Wire up the OPFS buttons.
    if (opfs_available()) {
      saveBtn.disabled = false;
      loadBtn.disabled = false;
      saveBtn.addEventListener('click', saveToOpfs);
      loadBtn.addEventListener('click', loadFromOpfs);
      setOpfsStatus("OPFS available — click 'Save to OPFS', then 'Load from OPFS' to run the round-trip.");
    } else {
      setOpfsStatus(
        'OPFS (navigator.storage.getDirectory) is not available in this browser or context ' +
        '(needs a secure context: https or localhost) — persistence buttons disabled.', 'err');
    }
  } catch (e) {
    statusEl.innerHTML = '<span class="err">Harness failed — see log below.</span>';
    log(`ERROR: ${e.message ?? e}`, 'err');
  }
}

main();
