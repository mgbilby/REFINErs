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
  statusEl.textContent = '';
  const okSpan = document.createElement('span');
  okSpan.className = 'ok';
  okSpan.textContent = 'refiners-core is running in this browser tab.';
  statusEl.appendChild(okSpan);

  const el = (tag, text) => {
    const node = document.createElement(tag);
    node.textContent = text;
    return node;
  };

  const h = document.createElement('div');

  const pAdd = document.createElement('p');
  pAdd.append(
    el('code', `add(2, 40) = ${addResult}`),
    document.createTextNode(' (wasm-bindgen export call)')
  );
  h.appendChild(pAdd);

  const pGrid = document.createElement('p');
  const colsText = summary.columns.map((c) => `"${c}"`).join(', ');
  pGrid.append(
    document.createTextNode('Grid: '),
    el('strong', String(summary.row_count)),
    document.createTextNode(' rows × '),
    el('strong', String(summary.column_count)),
    document.createTextNode(` columns [${colsText}], mode `),
    el('code', String(summary.mode)),
    document.createTextNode(', key column '),
    el('code', String(summary.key_column)),
    document.createTextNode('.')
  );
  h.appendChild(pGrid);

  const pRecs = document.createElement('p');
  pRecs.append(
    el('code', 'grid.records()'),
    document.createTextNode(' computed '),
    el('strong', String(summary.record_count)),
    document.createTextNode(' records (blank key cells continue the record above):')
  );
  h.appendChild(pRecs);

  summaryEl.appendChild(h);

  const table = document.createElement('table');
  const headerRow = document.createElement('tr');
  for (const label of ['record', 'rows (from–to)', 'row_count', 'key cell']) {
    headerRow.appendChild(el('th', label));
  }
  table.appendChild(headerRow);

  for (const r of summary.records) {
    const tr = document.createElement('tr');
    tr.append(
      el('td', String(r.index)),
      el('td', `${r.from_row}–${r.to_row}`),
      el('td', String(r.row_count)),
      el('td', `"${r.key}"`)
    );
    table.appendChild(tr);
  }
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
    statusEl.textContent = '';
    const errSpan = document.createElement('span');
    errSpan.className = 'err';
    errSpan.textContent = 'Harness failed — see log below.';
    statusEl.appendChild(errSpan);
    log(`ERROR: ${e.message ?? e}`, 'err');
  }
}

main();
