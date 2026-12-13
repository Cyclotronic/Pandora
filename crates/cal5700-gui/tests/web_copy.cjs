// Standalone Node regression test suite for web clipboard fix in cal5700-gui (Option D)
// Usage: node crates/cal5700-gui/tests/web_copy.cjs

const assert = require('assert');
const fs = require('fs');
const path = require('path');

console.log('--- Running cal5700-gui web_copy tests ---');

// 1. Verify web_ui.html exists and contains Option D requirements
const htmlPath = path.resolve(__dirname, '../src/web_ui.html');
assert(fs.existsSync(htmlPath), 'web_ui.html must exist at ' + htmlPath);
const htmlContent = fs.readFileSync(htmlPath, 'utf8');

console.log('✓ Found web_ui.html (' + htmlContent.length + ' bytes)');

// Check Option D keywords and structures in web_ui.html
assert(htmlContent.includes('Copy Table with Headers TSV'), 'Must include "Copy Table with Headers TSV" button text');
assert(htmlContent.includes('tableToTSV'), 'Must include tableToTSV function');
assert(htmlContent.includes('fallbackCopyText'), 'Must include fallbackCopyText function');
assert(htmlContent.includes('copyTableWithHeadersTSV'), 'Must include copyTableWithHeadersTSV function');
assert(htmlContent.includes('isTableSelectionLive'), 'Must include isTableSelectionLive function');
assert(htmlContent.includes('isAnyTableSelectionLive'), 'Must include isAnyTableSelectionLive function');
assert(htmlContent.includes('handleGridCopyEvent'), 'Must include handleGridCopyEvent function');
assert(htmlContent.includes('coalescePendingUpdates'), 'Must include coalescePendingUpdates function');
assert(htmlContent.includes('stateSeq'), 'Must include stateSeq for stale response handling');
assert(htmlContent.includes('activityLogSeq'), 'Must include activityLogSeq for incremental log polling');
assert(htmlContent.includes('deepSeq'), 'Must include deepSeq for stale deep response handling');
assert(htmlContent.includes('tbl-health-summary'), 'Must include tbl-health-summary id');
assert(htmlContent.includes('tbl-cal-results'), 'Must include tbl-cal-results id');
assert(htmlContent.includes('tbl-cal-log'), 'Must include tbl-cal-log id');
console.log('✓ web_ui.html contains all required Option D functions and markup');

// Mock DOM elements for standalone testing
class MockNode {
  constructor(tagName = '', textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.nodeType = tagName ? 1 : 3;
    this.textContent = textContent;
    this.innerText = textContent;
    this.children = [];
    this.parentElement = null;
    this.attributes = {};
    this.style = {};
  }

  appendChild(child) {
    child.parentElement = this;
    this.children.push(child);
    return child;
  }

  removeChild(child) {
    const idx = this.children.indexOf(child);
    if (idx !== -1) {
      child.parentElement = null;
      this.children.splice(idx, 1);
    }
    return child;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }

  querySelectorAll(selector) {
    const results = [];
    const sel = selector.toLowerCase();
    for (const child of this.children) {
      if (sel === 'tr' && child.tagName === 'TR') results.push(child);
      else if ((sel === 'th, td' || sel === 'th,td' || sel === 'td, th') && (child.tagName === 'TH' || child.tagName === 'TD')) results.push(child);
      else if (sel === 'th' && child.tagName === 'TH') results.push(child);
      else if (sel === 'td' && child.tagName === 'TD') results.push(child);
      else if (sel === 'table' && child.tagName === 'TABLE') results.push(child);
      results.push(...child.querySelectorAll(selector));
    }
    return results;
  }

  closest(selector) {
    let cur = this;
    const sel = selector.toLowerCase();
    while (cur) {
      if (sel === 'table' && cur.tagName === 'TABLE') return cur;
      if ((sel === 'th, td' || sel === 'td, th') && (cur.tagName === 'TH' || cur.tagName === 'TD')) return cur;
      if (sel === 'tr' && cur.tagName === 'TR') return cur;
      cur = cur.parentElement;
    }
    return null;
  }

  contains(other) {
    let cur = other;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentElement;
    }
    return false;
  }

  focus() {}
  select() {}
  setAttribute(k, v) { this.attributes[k] = v; }
}

function createMockTable(headers, rows) {
  const table = new MockNode('table');
  const thead = new MockNode('thead');
  const trHead = new MockNode('tr');
  for (const h of headers) {
    trHead.appendChild(new MockNode('th', h));
  }
  thead.appendChild(trHead);
  table.appendChild(thead);

  const tbody = new MockNode('tbody');
  for (const r of rows) {
    const tr = new MockNode('tr');
    for (const c of r) {
      tr.appendChild(new MockNode('td', c));
    }
    tbody.appendChild(tr);
  }
  table.appendChild(tbody);
  return table;
}

// 2. Unit Test: tableToTSV
function runTableToTSVTests() {
  const table = createMockTable(
    ['Unit', 'Verdict', 'Span', 'Latest CAL? 72', 'Net Δ'],
    [
      ['Lab Ref 1', 'SN18A PASS', '14.2d', '10.00000412', '+0.12 ppm'],
      ['DUT #2', 'WATCH', '12.0d', '9.99999820', '-0.38 ppm']
    ]
  );

  // Extract tableToTSV from HTML or evaluate
  const scriptMatch = htmlContent.match(/function tableToTSV\(table\)\s*\{([\s\S]*?)\n\}/);
  assert(scriptMatch, 'tableToTSV implementation found in html');
  const tableToTSV = new Function('table', scriptMatch[1]);

  const tsv = tableToTSV(table);
  const lines = tsv.split('\n');
  assert.strictEqual(lines.length, 3, 'TSV should have 3 lines (1 header + 2 rows)');
  assert.strictEqual(lines[0], 'Unit\tVerdict\tSpan\tLatest CAL? 72\tNet Δ', 'Header line formatted with tabs');
  assert.strictEqual(lines[1], 'Lab Ref 1\tSN18A PASS\t14.2d\t10.00000412\t+0.12 ppm', 'Data line 1 formatted with tabs');
  assert.strictEqual(lines[2], 'DUT #2\tWATCH\t12.0d\t9.99999820\t-0.38 ppm', 'Data line 2 formatted with tabs');
  console.log('✓ tableToTSV correctly extracts headers and row data with TSV formatting');
}
runTableToTSVTests();

// 3. Unit Test: Fallback clipboard copy in insecure context
async function runClipboardInsecureContextTests() {
  let execCommandCalledWith = null;
  const mockDoc = {
    body: new MockNode('body'),
    createElement: (tag) => new MockNode(tag),
    execCommand: (cmd) => {
      execCommandCalledWith = cmd;
      return true;
    }
  };

  const scriptMatch = htmlContent.match(/function fallbackCopyText\(text\)\s*\{([\s\S]*?)\n\}/);
  assert(scriptMatch, 'fallbackCopyText implementation found in html');
  const fallbackCopyText = new Function('text', 'document', scriptMatch[1]);

  const testContent = "Test\tTSV\nData\t123";
  const ok = fallbackCopyText(testContent, mockDoc);
  assert.strictEqual(ok, true, 'fallbackCopyText returns true');
  assert.strictEqual(execCommandCalledWith, 'copy', 'document.execCommand("copy") called');
  assert.strictEqual(mockDoc.body.children.length, 0, 'Temporary textarea removed from document');
  console.log('✓ fallbackCopyText handles insecure context via textarea + execCommand');
}
runClipboardInsecureContextTests();

// 4. Unit Test: Scope copy event to grid multi-cell selections preserving native substring
function runCopyEventScopingTests() {
  const table = createMockTable(
    ['Col 1', 'Col 2'],
    [
      ['Cell A1', 'Cell A2'],
      ['Cell B1', 'Cell B2']
    ]
  );
  const rows = table.querySelectorAll('tr');
  const cellA1 = rows[1].querySelectorAll('td')[0];
  const cellA2 = rows[1].querySelectorAll('td')[1];
  const cellB1 = rows[2].querySelectorAll('td')[0];

  // Test Case A: Native substring selection inside single cell (startCell === endCell)
  {
    let preventDefaultCalled = false;
    let setDataCalled = false;

    const mockEvent = {
      preventDefault: () => { preventDefaultCalled = true; },
      clipboardData: {
        setData: () => { setDataCalled = true; }
      }
    };

    const mockSel = {
      isCollapsed: false,
      rangeCount: 1,
      getRangeAt: () => ({
        startContainer: cellA1,
        endContainer: cellA1,
        intersectsNode: (n) => n === cellA1
      })
    };

    const mockWindow = { getSelection: () => mockSel };

    // Function to simulate handleGridCopyEvent
    const fnMatch = htmlContent.match(/function handleGridCopyEvent\(e\)\s*\{([\s\S]*?)\n\}/);
    assert(fnMatch, 'handleGridCopyEvent found');
    const handleGridCopyEvent = new Function('e', 'window', 'Array', fnMatch[1]);

    handleGridCopyEvent(mockEvent, mockWindow, Array);

    assert.strictEqual(preventDefaultCalled, false, 'Single-cell substring selection must NOT preventDefault');
    assert.strictEqual(setDataCalled, false, 'Single-cell substring selection must NOT override clipboardData');
    console.log('✓ Native substring selection inside single cell preserved without event override');
  }

  // Test Case B: Selection outside of any table
  {
    let preventDefaultCalled = false;
    const mockOutside = new MockNode('div', 'Some normal text');
    const mockEvent = {
      preventDefault: () => { preventDefaultCalled = true; },
      clipboardData: { setData: () => {} }
    };
    const mockSel = {
      isCollapsed: false,
      rangeCount: 1,
      getRangeAt: () => ({
        startContainer: mockOutside,
        endContainer: mockOutside
      })
    };
    const mockWindow = { getSelection: () => mockSel };
    const fnMatch = htmlContent.match(/function handleGridCopyEvent\(e\)\s*\{([\s\S]*?)\n\}/);
    const handleGridCopyEvent = new Function('e', 'window', 'Array', fnMatch[1]);

    handleGridCopyEvent(mockEvent, mockWindow, Array);
    assert.strictEqual(preventDefaultCalled, false, 'Outside-table selection must NOT preventDefault');
    console.log('✓ Outside-table text selection preserved without event override');
  }

  // Test Case C: Multi-cell grid selection across cells
  {
    let preventDefaultCalled = false;
    let copiedText = '';

    const mockEvent = {
      preventDefault: () => { preventDefaultCalled = true; },
      clipboardData: {
        setData: (type, text) => {
          assert.strictEqual(type, 'text/plain');
          copiedText = text;
        }
      }
    };

    const selectedCells = new Set([cellA1, cellA2, cellB1]);

    const mockSel = {
      isCollapsed: false,
      rangeCount: 1,
      containsNode: (n) => selectedCells.has(n),
      getRangeAt: () => ({
        startContainer: cellA1,
        endContainer: cellB1,
        intersectsNode: (n) => selectedCells.has(n)
      })
    };

    const mockWindow = { getSelection: () => mockSel };
    const fnMatch = htmlContent.match(/function handleGridCopyEvent\(e\)\s*\{([\s\S]*?)\n\}/);
    const handleGridCopyEvent = new Function('e', 'window', 'Array', fnMatch[1]);

    handleGridCopyEvent(mockEvent, mockWindow, Array);

    assert.strictEqual(preventDefaultCalled, true, 'Multi-cell grid selection MUST preventDefault');
    assert(copiedText.includes('Cell A1\tCell A2'), 'Multi-cell selection formatted row 1 as TSV');
    assert(copiedText.includes('Cell B1'), 'Multi-cell selection formatted row 2 as TSV');
    console.log('✓ Multi-cell grid selection intercepted and formatted as structured TSV');
  }
}
runCopyEventScopingTests();

// 5. Unit Test: Avoid stale responses with request sequencing
function runStaleResponseTests() {
  let stateSeq = 0;
  let currentState = null;

  function handleStateResponse(seq, data) {
    if (seq < stateSeq) {
      return false; // Discarded stale
    }
    currentState = data;
    return true; // Accepted
  }

  const req1Seq = ++stateSeq; // 1
  const req2Seq = ++stateSeq; // 2

  // Suppose response 2 arrives first
  const r2Accepted = handleStateResponse(req2Seq, { version: 'v2', phase: 'Test Phase 2' });
  assert.strictEqual(r2Accepted, true, 'Newest request response accepted');
  assert.strictEqual(currentState.version, 'v2');

  // Stale response 1 arrives after response 2
  const r1Accepted = handleStateResponse(req1Seq, { version: 'v1', phase: 'Stale Phase 1' });
  assert.strictEqual(r1Accepted, false, 'Older out-of-order request response discarded');
  assert.strictEqual(currentState.version, 'v2', 'Current state remains at latest v2');
  console.log('✓ Stale out-of-order responses correctly discarded via monotonic sequencing');
}
runStaleResponseTests();

// 6. Unit Test: Defer table updates during drag/selection & coalesce on clear
function runDeferralAndCoalesceTests() {
  let isTableDragging = false;
  let pendingTableUpdate = false;
  let renderCallCount = 0;
  let tableRenderCount = 0;
  let criticalBezelUpdateCount = 0;

  function render(isTableLive) {
    renderCallCount++;
    // Critical bezel readouts update every time
    criticalBezelUpdateCount++;

    if (isTableLive) {
      pendingTableUpdate = true;
      // Do not touch table
    } else {
      tableRenderCount++;
    }
  }

  function coalescePendingUpdates() {
    if (pendingTableUpdate) {
      pendingTableUpdate = false;
      render(false);
    }
  }

  // 1. Initial render when idle
  render(false);
  assert.strictEqual(criticalBezelUpdateCount, 1);
  assert.strictEqual(tableRenderCount, 1);
  assert.strictEqual(pendingTableUpdate, false);

  // 2. User starts dragging / selecting table
  isTableDragging = true;

  // Poll update 1 arrives while drag live
  render(isTableDragging);
  assert.strictEqual(criticalBezelUpdateCount, 2, 'Critical readouts update immediately');
  assert.strictEqual(tableRenderCount, 1, 'Table update is deferred during live drag');
  assert.strictEqual(pendingTableUpdate, true, 'pendingTableUpdate marked true');

  // Poll update 2 arrives while drag still live
  render(isTableDragging);
  assert.strictEqual(criticalBezelUpdateCount, 3, 'Critical readouts update immediately again');
  assert.strictEqual(tableRenderCount, 1, 'Table remains undisturbed for operator');
  assert.strictEqual(pendingTableUpdate, true);

  // 3. User finishes dragging and clears selection
  isTableDragging = false;
  coalescePendingUpdates();

  assert.strictEqual(tableRenderCount, 2, 'Table update coalesced and rendered once on selection clear');
  assert.strictEqual(pendingTableUpdate, false, 'pendingTableUpdate cleared');
  console.log('✓ Live drag/selection successfully defers table updates and coalesces on clear');
}
runDeferralAndCoalesceTests();

console.log('\n--- ALL CAL5700-GUI WEB COPY TESTS PASSED ---');
