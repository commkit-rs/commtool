'use strict';
const r = document.getElementById('ctdesk'),
  q = (id) => r.querySelector('#ct' + id),
  el = (id) => document.getElementById(id);
const icon = (name) => icons[name] || '';
const esc = (x) =>
  String(x ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
const act = (a, t, c = '', extra = '') =>
  '<button type="button" class="' + c + '" data-do="' + a + '" ' + extra + '>' + t + '</button>';
const field = (name, id, v, cls = '', extra = '') =>
  '<label class="' +
  cls +
  '">' +
  name +
  '<input id="' +
  id +
  '" autocomplete="off" spellcheck="false" value="' +
  esc(v) +
  '" ' +
  extra +
  '></label>';
const opt = (key, label, current) =>
  '<option value="' + esc(key) + '" ' + (key === current ? 'selected' : '') + '>' + esc(label) + '</option>';
const num = 'type="number" min="1" max="3600000" step="1"';
const catalogs = {};
let groupCatalog;
const pgnNames = () => groupCatalog ??= rpc('j1939_groups').then(groups => new Map(groups));
const standards = { UDS: 'ISO 14229-1', KWP2000: 'ISO 14230-3', 'OBD-II': 'SAE J1979', J1939: 'SAE J1939-73' };
const protocols = Object.keys(standards);
const isJ1939 = (n) => n?.type === 'J1939' || n?.type === 'J1939-TP';
const isDiagnostic = (n) => protocols.includes(n?.type);
let ws = { name: '', nodes: [], logs: [] },
  live = [],
  revision = -1,
  dirty = false;
let tab = 'send',
  modal = '',
  drag = '',
  rows = [],
  expanded = null,
  selection = '';
let drafts = Object.create(null),
  history = Object.create(null);
let rpcId = 0;
const requests = new Map();
function rpc(method, args = {}) {
  return new Promise((resolve, reject) => {
    const id = ++rpcId;
    requests.set(id, { resolve, reject });
    window.ipc.postMessage(JSON.stringify({ id, method, args }));
  });
}
window.reply = ({ id, error, value }) => {
  const entry = requests.get(id);
  requests.delete(id);
  if (entry) error ? entry.reject(new Error(error)) : entry.resolve(value);
};
const find = (sid, source = selected()) => catalogs[source.type]?.find((a) => a.sid === sid);
const clean = (s) => String(s).toUpperCase().replace(/\s/g, '');
function asHex(s, empty = false) {
  const h = clean(s);
  if ((!h && !empty) || h.length % 2 || /[^A-F0-9]/.test(h)) throw Error('Enter complete hex bytes.');
  return (h.match(/../g) || []).join(' ');
}
function address(s) {
  const h = clean(s).replace(/^0X/, '');
  if (!/^[0-9A-F]{1,8}$/.test(h) || parseInt(h, 16) > 0x1fffffff) throw Error('Invalid CAN ID.');
  return h;
}
const len = (h) => (h ? h.split(' ').length : 0),
  byte = (n) => n.toString(16).toUpperCase().padStart(2, '0');
const node = (id) => ws.nodes.find((n) => n.id === id);
const allTraffic = { id: '#all', name: 'All Sessions', sources: [] };
const clearButton = act('clear-buffer', icon('remove'), 'plain ico',
  'title="Clear master buffer across all sessions" aria-label="Clear master buffer"');
q('clear').innerHTML = clearButton;
const selected = () =>
  selection === allTraffic.id
    ? allTraffic
    : node(selection) || ws.logs.find((l) => l.id === selection) || { name: 'Workspace', sources: [] };
const root = (n) => (n?.parent ? root(node(n.parent)) : n);
const connection = (n) => live.find((b) => b.id === root(n)?.id);
function channel(n) {
  const ch = connection(n)?.channels.find((c) => c.id === (isDiagnostic(n) ? n.parent : n.id));
  if (!ch || !isDiagnostic(n)) return ch;
  return { ...ch, ...ch.diagnostics.find((d) => d.id === n.id) };
}
const active = (n) => connection(n)?.connected && !connection(n).recovering && !passive(n);
function passive(n) {
  return !n || n.sources ? null : n.passive ? n : n.parent ? passive(node(n.parent)) : null;
}
function requireActive(n) {
  const owner = passive(n);
  if (owner) throw Error(owner.name + ' is passive.');
}
function badge(n) {
  const owner = passive(n);
  if (!owner) return '';
  const hint = owner === n ? 'Passive' : 'Passive via ' + owner.name;
  return (
    '<span class="passive" role="img" aria-label="' +
    esc(hint) +
    '" title="' +
    esc(hint) +
    '">' +
    icon('passive') +
    '</span>'
  );
}
const isTransport = (n) => ['ISO-TP', 'J1939-TP', 'COBS'].includes(n?.type);
function childTypes(parent, moving) {
  if (parent?.type === 'J1939-TP') return ['J1939'];
  if (isTransport(parent)) return protocols.filter((type) => type !== 'J1939');
  if (parent?.type === 'CAN') return ['ISO-TP', 'J1939-TP'];
  if (parent?.type === 'UART')
    return ['COBS', 'Terminal'].filter((type) =>
      !ws.nodes.some((n) => n.parent === parent.id && n.type === type && n.id !== moving));
  return [];
}
const validParent = (n, p) =>
  childTypes(p, n.id).includes(n.type) && (!['ISO-TP', 'J1939-TP'].includes(n.type) || !n.fd || p.fd);
function status(msg, bad = false) {
  q('status').textContent = msg;
  q('status').title = msg;
  q('status').className = bad ? 'err' : '';
}
function showUpdate(update) {
  if (!update) return;
  const item = q('update');
  if (update.status === 'available') {
    const link = document.createElement('a');
    link.href = update.url;
    link.textContent = 'Update Available (' + update.version + ')';
    item.append(link);
  } else if (update.status === 'prerelease') {
    item.className = 'prerelease';
    item.textContent = 'Pre-release';
  } else if (update.status === 'current') {
    item.textContent = 'Up to date';
  } else return;
  item.hidden = false;
}
function stamp(us) {
  const z = (n) => String(Math.floor(n)).padStart(2, '0');
  return (
    z((us / 3600000000) % 24) +
    ':' +
    z((us / 60000000) % 60) +
    ':' +
    (ws.clock === 'micro'
      ? String(us % 60000000).padStart(8, '0')
      : z((us / 1000000) % 60) + '.' + String(us % 1000000).padStart(6, '0'))
  );
}
function attempt(fn) {
  Promise.resolve()
    .then(fn)
    .catch((e) => {
      if (el('dialogerr')) el('dialogerr').textContent = e.message;
      else status(e.message, true);
    });
}
function state(update, force = false) {
  if (update.revision < revision) return;
  const changed = update.workspace && (update.revision !== revision || force);
  const linksChanged =
    JSON.stringify(live.map((x) => [x.id, x.connected, x.recovering, x.error])) !==
    JSON.stringify(update.buses.map((x) => [x.id, x.connected, x.recovering, x.error]));
  live = update.buses;
  updateBuffer(update);
  if (changed) {
    ws = update.workspace;
    revision = update.revision;
    if (!selected().id) selection = ws.nodes[0]?.id || '';
    if (modal === 'filters' || modal === 'columns') close();
    render();
  } else if (linksChanged) {
    tree();
    heading();
  }
  updateTimer();
}
async function commit(change, target = selection) {
  const next = structuredClone(ws);
  change(next);
  for (const id of Object.keys(next.device_names || {})) {
    if (!next.nodes.some((n) => !n.parent && n.device === id)) delete next.device_names[id];
  }
  for (const id of Object.keys(next.columns || {})) {
    if (id !== allTraffic.id && !next.nodes.some((n) => n.id === id) && !next.logs.some((l) => l.id === id))
      delete next.columns[id];
  }
  const value = await rpc('workspace_apply', { revision, workspace: next });
  dirty = true;
  selection = target;
  expanded = null;
  close();
  state(value, true);
}
let fileBusy = false;
async function changeFile(action, extension) {
  if (fileBusy) return;
  const replace = ['load', 'load_log'].includes(action);
  if (
    replace &&
    (dirty || retained || live.some((b) => b.connected)) &&
    !confirm(
      'Replace the workspace and its captured rows? Interfaces will disconnect. Save a .ctlog first to keep the capture.',
    )
  )
    return;
  fileBusy = true;
  try {
    await timingQueue;
    status(action === 'export_capture' ? 'Exporting CAN…' : action === 'import_capture' ? 'Importing…' : replace ? 'Opening…' : 'Saving…');
    const v = await rpc(action, { revision, extension });
    if (!v) {
      status('Cancelled');
      return;
    }
    if (action === 'import_capture') {
      if (v.rows === 0) {
        status(v.file + ' · Header only, no CAN frames to import');
        return;
      }
      selection = v.imported;
      dirty = true;
      expanded = null;
      state(v, true);
      const skipped = v.skipped ? ' · ' + v.skipped.toLocaleString() + ' skipped' : '';
      const issue = v.first_issue ? ' · ' + v.first_issue : '';
      status(v.rows.toLocaleString() + ' frames imported' + skipped + issue + ' · ' + v.file, !!v.skipped);
      return;
    }
    if (action === 'save_log' || action === 'export_capture') {
      const skipped = v.skipped ? ' · ' + v.skipped.toLocaleString() + ' FD/RTR skipped' : '';
      status(v.file + ' · ' + v.rows.toLocaleString() + ' rows saved' + skipped, !!skipped);
      return;
    }
    if (replace) {
      drafts = Object.create(null);
      history = Object.create(null);
      termHistory.clear();
      viewFilter.clear();
      tab = 'send';
      selection = action === 'load_log' ? allTraffic.id : '';
    }
    dirty = false;
    state(v, true);
    status((action === 'save' ? 'Saved ' : 'Loaded ') + (v.file || ws.name + '.ctcfg'));
  } catch (error) {
    if (!['import_capture', 'load_log', 'load'].includes(action)) throw error;
    status('Load failed', true);
    dialog('load-error', action === 'load' ? 'Could not load configuration' : 'Could not load log',
      '<div>' + esc(error.message) + '</div>' +
      (action === 'load' ? '' : act('settings', 'Settings')));
  } finally {
    fileBusy = false;
  }
}

// The scrollbar represents all matching events. Only a viewport plus overscan
// is requested, and a burst of scroll events coalesces to one pending lookup.
const box = q('log'),
  jumpToLatest = q('latest'),
  rowHeight = parseInt(getComputedStyle(r).getPropertyValue('--rh'));
jumpToLatest.innerHTML = icon('arrow-down');
let retained = 0,
  total = 0,
  start = 0,
  lost = 0,
  following = true,
  generation = 0,
  pageSeq = 0;
let fetching = false,
  scheduled = false;
// Replacing the table between pointerdown and click loses the click. Keep
// the current page in place until the selected packet's frames arrive.
let pressedPointer = null,
  inspection = null;
const holdingPage = () => pressedPointer !== null || inspection !== null;
box.addEventListener('pointerdown', (e) => {
  if (e.isPrimary && e.button === 0 && e.target.closest('td.gutter')) pressedPointer = e.pointerId;
});
function releaseRow(e) {
  if (e.pointerId === pressedPointer) pressedPointer = null;
}
window.addEventListener('pointerup', releaseRow, true);
window.addEventListener('pointercancel', releaseRow, true);
window.addEventListener('blur', () => { pressedPointer = null; });
function bufferUsage(rows, bytes) {
  const size = bytes < 1024 ? bytes + ' B'
    : bytes < 1048576 ? (bytes / 1024).toFixed(1) + ' KiB'
    : (bytes / 1048576).toFixed(2) + ' MiB';
  return rows.toLocaleString() + (rows === 1 ? ' row' : ' rows') + ' · ' + size;
}
function setText(target, text) {
  if (target && target.textContent !== text) target.textContent = text;
}
function updateBuffer(update) {
  retained = update.retained;
  const usage = bufferUsage(retained, update.retained_bytes);
  setText(q('buffer'), 'Buffer ' + usage);
  setText(q('expired'), update.lost ? update.lost.toLocaleString() + ' expired' : '');
  setText(el('bufferusage'), usage);
}
function counts() {
  setText(q('count'), viewFilter.count());
  jumpToLatest.hidden = following || atBottom();
}
// Large buffers exceed the WebView's maximum layout height. Compress just
// the off-screen rows and keep the visible page at its natural row height.
const spacerHeight = (n) => Math.min(12000000, n * rowHeight);
function spacer(n, cols) {
  return n
    ? '<tr class="spacer" aria-hidden="true"><td colspan="' +
        cols +
        '" style="height:' +
        spacerHeight(n) +
        'px"></td></tr>'
    : '';
}
function firstVisible() {
  let y = box.scrollTop;
  const detail = expanded && box.querySelector('.detail');
  if (detail) y -= Math.min(detail.offsetHeight, Math.max(0, y - detail.offsetTop + 27));
  const above = spacerHeight(start);
  if (y < above) return Math.floor(y * start / above);
  const end = start + rows.length;
  const below = y - above - rows.length * rowHeight;
  if (below > 0 && end < total) return end + Math.floor(below * (total - end) / spacerHeight(total - end));
  return start + Math.floor((y - above) / rowHeight);
}
function requestPage() {
  if (!selection || scheduled || selected().type === 'Terminal') return;
  scheduled = true;
  if (!fetching) requestAnimationFrame(() => attempt(fetchPage));
}
async function fetchPage() {
  scheduled = false;
  if (holdingPage() || selected().type === 'Terminal') return;
  fetching = true;
  const g = generation,
    tail = following;
  const limit = Math.min(256, Math.max(96, Math.ceil(box.clientHeight / rowHeight) + 80));
  const from = tail ? null : Math.max(0, firstVisible() - 40);
  try {
    const anchor = viewFilter.jump();
    const page = await rpc(viewFilter.query() || anchor ? 'view_page' : 'trace_page',
      { ...viewFilter.args(), start: from, limit, anchor });
    if (g !== generation || tail !== following || holdingPage()) return;
    if (page.revision !== undefined && page.revision !== revision) { requestPage(); return; }
    if (!tail && !anchor && Math.abs(Math.max(0, firstVisible() - 40) - from) > 24) {
      requestPage();
      return;
    }
    viewFilter.consumed();
    viewFilter.update(page, page);
    const first = anchor ? Math.max(0, Math.min(page.total - 1, page.before) - 3) : firstVisible();
    const inPage = !anchor && first >= start && first < start + rows.length;
    const offset = inPage ? box.scrollTop - spacerHeight(start) - (first - start) * rowHeight : 0;
    rows = page.events;
    start = page.start;
    total = page.total;
    pageSeq = page.latest;
    lost = page.lost;
    const y = spacerHeight(start) + (first - start) * rowHeight;
    if (expanded && !rows.some((e) => e.seq === expanded.event.seq)) {
      expanded = null;
      log(false, y);
    } else log(tail, y + offset);
  } finally {
    fetching = false;
    if (scheduled) requestAnimationFrame(() => attempt(fetchPage));
  }
}
function latest() {
  inspection = null;
  following = true;
  expanded = null;
  jumpToLatest.hidden = true;
  requestPage();
}
function atBottom() {
  return box.scrollTop + box.clientHeight >= box.scrollHeight - 2;
}
function onScroll() {
  if (!rows.length) return;
  const bottom = atBottom();
  following = !expanded && bottom;
  jumpToLatest.hidden = bottom;
  const first = firstVisible();
  const end = start + rows.length;
  if (
    (first < start + 12 && start > 0) ||
    (first + Math.ceil(box.clientHeight / rowHeight) > end - 12 && end < total) ||
    (following && end < total)
  )
    requestPage();
}
box.addEventListener('scroll', onScroll);
new ResizeObserver(() => {
  if (following) box.scrollTop = box.scrollHeight;
  onScroll();
}).observe(box);

async function sync() {
  try {
    const g = generation,
      anchor = rows[0]?.seq;
    const update = await rpc(viewFilter.query() ? 'view_sync' : 'sync', { ...viewFilter.args(), anchor });
    if (update.revision < revision) return;
    state(update);
    q('clock').textContent = stamp(update.timestamp_us);
    if (selected().type === 'Terminal') {
      await refreshTerminal();
      return;
    }
    if (holdingPage() || !selection || g !== generation || update.latest < pageSeq || anchor !== rows[0]?.seq) return;
    const view = update.view;
    viewFilter.update(view, update);
    if (viewFilter.query()) counts();
    if (lost !== update.lost) {
      lost = update.lost;
      if (!following && anchor) {
        const shift = spacerHeight(start) - spacerHeight(view.before);
        start = view.before;
        total = view.total;
        log(false, Math.max(0, box.scrollTop - shift));
      }
      requestPage();
    } else if ((!rows.length && view.total) || (following && (view.last > pageSeq || total !== view.total))) requestPage();
    else if (!following && total !== view.total) {
      total = view.total;
      const bottom = box.querySelector('tbody > .spacer:last-child td');
      if (bottom) bottom.style.height = spacerHeight(total - start - rows.length) + 'px';
      else if (total > start + rows.length)
        box
          .querySelector('tbody')
          ?.insertAdjacentHTML(
            'beforeend',
            spacer(total - start - rows.length, box.querySelectorAll('th').length),
          );
      counts();
    }
  } catch (e) {
    status(e.message, true);
  } finally {
    setTimeout(sync, 65);
  }
}
const imported = (n) => !!root(n)?.device?.startsWith('log:');
const deviceRoots = (id) => ws.nodes.filter((n) => !n.parent && n.device === id);
const deviceName = (id) => ws.device_names?.[id] || id;
const interfaceName = (n) => n.interface || (n.device.startsWith('j2534:') ? '6/14' : '');
const interfaceAddress = (n) => [deviceName(n.device), interfaceName(n)].filter(Boolean).join(' · ');
function sourceName(n) {
  const board = ws.device_names?.[root(n)?.device];
  return board ? n.name + ' · ' + board : n?.name;
}
function layerGlyph(type) {
  if (type === 'Terminal') return 'terminal';
  return protocols.includes(type) ? 'diagnostics' : 'transport';
}
function layerMenu(parent) {
  const choices = childTypes(parent);
  const trigger = icon('add') + icon(isTransport(parent) ? 'diagnostics' : 'transport');
  if (!choices.length)
    return act('add-layer', trigger, 'plain layer-add',
      'disabled aria-label="Add layer" title="No layers available for this selection"');
  return (
    '<details class="menu"><summary class="layer-add" aria-label="Add layer" title="Add layer">' +
    trigger + icon('collapse') + '</summary><div>' +
    choices.map((type) => act('add-layer', icon(layerGlyph(type)) + type, 'plain',
      'data-type="' + type + '" title="' + (standards[type] || type) + '"')).join('') +
    '</div></details>'
  );
}
function tree() {
  function item(n, i = 0) {
    const kids = ws.nodes.filter((a) => a.parent === n.id);
    const glyph = n.sources ? 'logger' : n.parent ? layerGlyph(n.type) : 'interface';
    const dot =
      n.sources || n.parent
        ? ''
        : '<span class="dot ' +
          (connection(n)?.recovering ? 'recovering' : connection(n)?.connected ? 'online' : '') +
          '"></span>';
    return (
      act(
        'view',
        (i ? '<span class="twig"></span>' : '') +
          icon(glyph) +
          '<span class="nm" title="' +
          esc(n.name) +
          '">' +
          esc(n.name) +
          '</span>' +
          badge(n) +
          '<span class="kind">' +
          esc(n === allTraffic ? '' : n.type || n.sources.length) +
          '</span>' +
          dot,
        'node ' + (n.id === selection ? 'sel' : ''),
        'style="--indent:' + i + '" data-id="' + n.id + '" ' + (n.parent ? 'draggable="true"' : ''),
      ) + kids.map((c) => item(c, i + 1)).join('')
    );
  }
  const groups = new Map();
  for (const n of ws.nodes) {
    if (n.parent) continue;
    if (!groups.has(n.device)) groups.set(n.device, []);
    groups.get(n.device).push(n);
  }
  function deviceRow([id, roots]) {
    if (!ws.device_names?.[id] && roots.length === 1)
      return item(roots[0]);
    const connected = roots.filter((n) => connection(n)?.connected).length;
    return (
      act(
        'device',
        icon('device') +
          '<span class="nm">' +
          esc(deviceName(id)) +
          '</span><span class="kind">' +
          connected +
          '/' +
          roots.length +
          '</span>',
        'node device',
        'style="--indent:0" data-device="' + esc(id) + '" title="Manage ' + esc(id) + '"',
      ) + roots.map((n) => item(n, 1)).join('')
    );
  }
  q('tree').innerHTML =
    '<div class="layer-tools" role="group" aria-label="Add layers">' +
    act('add', icon('add') + icon('device'), 'plain layer-add',
      'aria-label="Add device or interface" title="Add device or interface"') +
    layerMenu(selected()) +
    '</div>' +
    [...groups].map(deviceRow).join('') +
    '<div class="section sidehead tools"><span>Log windows</span>' +
    act('logger', icon('add'), 'plain ico', 'aria-label="Add logger" title="Add logger"') +
    '</div>' +
    item(allTraffic) +
    ws.logs.map((l) => item(l)).join('');
  q('file').textContent = ws.name + '.ctcfg' + (dirty ? ' *' : '');
  r.querySelector('[data-do=logger]').disabled = !ws.nodes.length;
}
function heading() {
  const n = selected(),
    p = node(n.parent),
    link = connection(n);
  if (!n.id) {
    q('head').innerHTML = '<b>Workspace</b>';
    return;
  }
  const columns = act('columns', 'Columns');
  if (n === allTraffic) {
    q('head').innerHTML =
      '<b>All Sessions</b><span class="grow small">All interfaces and layers</span>' + columns + clearButton;
    return;
  }
  if (n.sources) {
    q('head').innerHTML =
      '<b>' +
      esc(n.name) +
      '</b><span class="grow small">' +
      n.sources.map((id) => esc(sourceName(node(id)))).join(' + ') +
      '</span>' +
      columns +
      act('editlog', 'Sources');
    return;
  }
  const info = !p && imported(n)
    ? 'Imported CAN capture'
    : !p
    ? interfaceAddress(n) +
      ' · ' +
      (n.type === 'UART' ? n.rate + ' 8N1' : (n.fd ? 'FD · ' : '') + n.rate / 1000 + ' kbit/s')
    : ['ISO-TP', 'J1939-TP'].includes(n.type)
      ? p.name + ' · ' + (n.fd ? 'CAN FD' : 'Classic CAN') + ' · ' + n.tx + ' ↔ ' + n.rx
      : isDiagnostic(n)
        ? node(p.parent).name +
          ' / ' +
          p.name +
          (['ISO-TP', 'J1939-TP'].includes(p.type) ? (p.fd ? ' · CAN FD' : ' · Classic CAN') : '') +
          ' / ' +
          n.type
        : p.name + ' / ' + n.type;
  const inherited = passive(p);
  const mode = imported(n)
    ? '<span class="small">Passive</span>'
    : n.device?.startsWith('j2534:')
    ? '<span class="small" title="Hardware listen-only unavailable on J2534">Active</span>'
    : '<select class="modepicker" id="mode" aria-label="Layer mode">' +
      opt('active', 'Active', n.passive ? '' : 'active') +
      opt('passive', 'Passive', n.passive ? 'passive' : '') +
      '</select>';
  q('head').innerHTML =
    '<b>' +
    esc(n.name) +
    '</b><span title="' +
    esc(info) +
    '" class="small grow">' +
    esc(info) +
    '</span>' +
    (inherited && !n.passive
      ? '<span class="passive" title="Passive via ' + esc(inherited.name) + '">' + icon('passive') + '</span>'
      : '') +
    mode +
    (n.type === 'CAN' && !imported(n) ? act('monitor', 'Monitor', '', 'title="Open CAN Monitor with all CAN IDs"') : '') +
    (n.type === 'Terminal' ? act('term-raw', 'Raw UART') + act('term-clear', 'Clear') : columns) +
    (root(n).type === 'CAN' && !imported(n) ? act('filters', 'Filters') : '') +
    act('config', 'Configure') +
    (!imported(n) && (!p || !link?.connected)
      ? act('connect', link?.connected ? 'Disconnect' : 'Connect', link?.connected ? '' : 'accent')
      : '') +
    act(
      'delete',
      icon('remove'),
      'plain ico',
      'aria-label="Remove layer" title="Remove ' + (p ? 'layer' : 'interface') + '"',
    );
}
const sources = () => selected().sources || [selection];
const viewNodes = n => n === allTraffic ? ws.nodes : n.sources ? n.sources.map(node).filter(Boolean) : [n];
function mixedID(n) {
  const nodes = viewNodes(n);
  return [
    nodes.some(x => x.type === 'CAN') && 'CAN ID',
    nodes.some(x => isDiagnostic(x) && !isJ1939(x)) && 'SID',
    nodes.some(isJ1939) && 'PGN',
  ].filter(Boolean).join(' / ') || 'ID';
}
const nrcNames = {
  0x10: 'GeneralReject',
  0x11: 'ServiceNotSupported',
  0x12: 'SubFunctionNotSupported',
  0x13: 'IncorrectMessageLengthOrInvalidFormat',
  0x14: 'ResponseTooLong',
  0x21: 'BusyRepeatRequest',
  0x22: 'ConditionsNotCorrect',
  0x24: 'RequestSequenceError',
  0x25: 'NoResponseFromSubnetComponent',
  0x26: 'FailurePreventsExecutionOfRequestedAction',
  0x31: 'RequestOutOfRange',
  0x33: 'SecurityAccessDenied',
  0x34: 'AuthenticationRequired',
  0x35: 'InvalidKey',
  0x36: 'ExceedNumberOfAttempts',
  0x37: 'RequiredTimeDelayNotExpired',
  0x38: 'SecureDataTransmissionRequired',
  0x39: 'SecureDataTransmissionNotAllowed',
  0x3a: 'SecureDataVerificationFailed',
  0x50: 'CertificateVerificationFailedInvalidTimePeriod',
  0x51: 'CertificateVerificationFailedInvalidSignature',
  0x52: 'CertificateVerificationFailedInvalidChainOfTrust',
  0x53: 'CertificateVerificationFailedInvalidType',
  0x54: 'CertificateVerificationFailedInvalidFormat',
  0x55: 'CertificateVerificationFailedInvalidContent',
  0x56: 'CertificateVerificationFailedInvalidScope',
  0x57: 'CertificateVerificationFailedInvalidCertificate',
  0x58: 'OwnershipVerificationFailed',
  0x59: 'ChallengeCalculationFailed',
  0x5a: 'SettingAccessRightsFailed',
  0x5b: 'SessionKeyCreationDerivationFailed',
  0x5c: 'ConfigurationDataUsageFailed',
  0x5d: 'DeauthenticationFailed',
  0x70: 'UploadDownloadNotAccepted',
  0x71: 'TransferDataSuspended',
  0x72: 'GeneralProgrammingFailure',
  0x73: 'WrongBlockSequenceCounter',
  0x78: 'RequestCorrectlyReceivedResponsePending',
  0x7e: 'SubFunctionNotSupportedInActiveSession',
  0x7f: 'ServiceNotSupportedInActiveSession',
  0x81: 'RPMTooHigh',
  0x82: 'RPMTooLow',
  0x83: 'EngineIsRunning',
  0x84: 'EngineIsNotRunning',
  0x85: 'EngineRunTimeTooLow',
  0x86: 'TemperatureTooHigh',
  0x87: 'TemperatureTooLow',
  0x88: 'VehicleSpeedTooHigh',
  0x89: 'VehicleSpeedTooLow',
  0x8a: 'ThrottlePedalTooHigh',
  0x8b: 'ThrottlePedalTooLow',
  0x8c: 'TransmissionRangeNotInNeutral',
  0x8d: 'TransmissionRangeNotInGear',
  0x8f: 'BrakeSwitchNotClosed',
  0x90: 'ShifterLeverNotInPark',
  0x91: 'TorqueConverterClutchLocked',
  0x92: 'VoltageTooHigh',
  0x93: 'VoltageTooLow',
  0x94: 'ResourceTemporarilyNotAvailable',
};
const kwpNrcNames = {
  0x10: 'GeneralReject',
  0x11: 'ServiceNotSupported',
  0x12: 'SubFunctionNotSupportedInvalidFormat',
  0x21: 'BusyRepeatRequest',
  0x22: 'ConditionsNotCorrectOrRequestSequenceError',
  0x23: 'RoutineNotComplete',
  0x31: 'RequestOutOfRange',
  0x33: 'SecurityAccessDenied',
  0x35: 'InvalidKey',
  0x36: 'ExceedNumberOfAttempts',
  0x37: 'RequiredTimeDelayNotExpired',
  0x40: 'DownloadNotAccepted',
  0x41: 'ImproperDownloadType',
  0x42: 'CannotDownloadToSpecifiedAddress',
  0x43: 'CannotDownloadNumberOfBytesRequested',
  0x50: 'UploadNotAccepted',
  0x51: 'ImproperUploadType',
  0x52: 'CannotUploadFromSpecifiedAddress',
  0x53: 'CannotUploadNumberOfBytesRequested',
  0x71: 'TransferSuspended',
  0x72: 'TransferAborted',
  0x74: 'IllegalAddressInBlockTransfer',
  0x75: 'IllegalByteCountInBlockTransfer',
  0x76: 'IllegalBlockTransferType',
  0x77: 'BlockTransferDataChecksumError',
  0x78: 'RequestCorrectlyReceivedResponsePending',
  0x79: 'IncorrectByteCountDuringBlockTransfer',
};
function negativeResponse(data, source) {
  if (!data.startsWith('7F ') || data.length < 8) return null;
  const kwp = source.type === 'KWP2000',
    sid = data.slice(3, 5),
    escape = kwp && sid === '80',
    code = escape ? data.slice(9, 11) : data.slice(6, 8),
    names = kwp ? kwpNrcNames : nrcNames;
  if (code.length !== 2) return null;
  return { sid, reason: code + ' · ' + (names[parseInt(code, 16)] || 'Unknown') };
}
function isDiagnosticRequest(x) {
  return (x.dir === 'TX' && x.note !== 'Served response') || x.note === 'Observed request';
}
function diagnosticName(x, source = selected()) {
  if (isJ1939(source)) return x.decoded?.name || x.decoded?.warning || '';
  const sid = x.data.slice(0, 2);
  if (sid === '7F') {
    const nrc = negativeResponse(x.data, source);
    return nrc ? 'NRC ' + nrc.reason : 'Malformed negative response';
  }
  if (source.type === 'OBD-II')
    return x.decoded?.parameters?.map((p) => p.name).join(' · ') || x.decoded?.name || 'Unknown';
  const request = isDiagnosticRequest(x) ? sid : byte(parseInt(sid, 16) - 64);
  return find(request, source)?.name || 'Unknown';
}
function diagnosticDetails(e, source) {
  if (!['TX', 'RX'].includes(e.dir)) return '';
  if (e.pgn) {
    const d = e.decoded;
    if (!d) return '';
    const line = (label, value) =>
      '<span class="small">' + esc(label) + '</span><span>' + esc(String(value)) + '</span>';
    let details = line('PGN ' + e.pgn, d.name);
    if (d.warning) return details + line('J1939', d.warning);
    const { lamps, dtcs, ...values } = d.values || {};
    for (const [name, lamp] of Object.entries(lamps || {}))
      details += line(name, lamp.status + (lamp.flash === 'None' ? '' : ' · ' + lamp.flash + ' flash'));
    if (dtcs?.length === 0) details += line('DTCs', 'None');
    for (const dtc of dtcs || [])
      details += line(dtc.legacy ? 'Legacy SPN bits ' + dtc.spn_bits : 'SPN ' + dtc.spn,
        'FMI ' + dtc.fmi + ' · Occurrences ' + (dtc.occurrences ?? 'unavailable'));
    for (const [key, value] of Object.entries(values))
      details += line(key.replaceAll('_', ' '), typeof value === 'object' ? JSON.stringify(value) : value);
    return details;
  }
  if (!isDiagnostic(source)) return '';
  const nrc = negativeResponse(e.data, source);
  if (source.type === 'OBD-II' && e.decoded && !nrc) {
    const d = e.decoded;
    const line = (label, value) =>
      '<span class="small">' + esc(label) + '</span><span>' + esc(value) + '</span>';
    if (d.warning) return line('OBD-II', d.warning);
    let details = line('Mode', d.mode + ' · ' + d.name + ' · ' + d.kind);
    if (d.display) details += line('DTCs', d.display);
    for (const p of d.parameters || []) {
      let label = p.pid + ' · ' + p.name;
      if (p.frame != null) label += ' · Frame ' + byte(p.frame);
      if (p.scaling_id) label += ' · Scale ' + p.scaling_id;
      let value = p.display || '';
      if (p.raw && p.raw !== value) value += value ? '  (' + p.raw + ')' : p.raw;
      details += line(label, value || 'Requested');
      if (p.ignition) details += line('Ignition', p.ignition);
      if (p.ready?.length) details += line('Ready', p.ready.join(', '));
      if (p.incomplete?.length) details += line('Incomplete', p.incomplete.join(', '));
    }
    return details;
  }
  if (!nrc) return '';
  const service = find(nrc.sid, source)?.name || 'Unknown';
  return (
    '<span class="small">Service</span><span>' +
    esc(nrc.sid + ' · ' + service) +
    '</span>' +
    '<span class="small">NRC</span><span class="err">' +
    esc(nrc.reason) +
    '</span>'
  );
}
function columnLabels(n) {
  return {
    time: 'Time',
    dir: 'Dir',
    ...(n.sources
      ? { layer: 'Layer', id: mixedID(n) }
      : n.type === 'CAN'
        ? { id: 'CAN ID' }
        : n.type === 'OBD-II'
          ? { id: 'Mode', pid: 'PID / ID', service: 'Parameter', value: 'Value' }
          : isJ1939(n)
            ? { id: 'PGN', service: 'PGN name' }
            : isDiagnostic(n)
              ? { id: 'SID', service: 'Service' }
              : {}),
    bytes: 'Bytes',
    hex: 'Data (hex)',
    ascii: 'Data (ASCII)',
  };
}
function visibleColumns(n, labels) {
  return ws.columns && Object.hasOwn(ws.columns, n.id) ? ws.columns[n.id] : Object.keys(labels);
}
function columnList(labels, visible) {
  const order = [...visible, ...Object.keys(labels).filter((key) => !visible.includes(key))];
  return order
    .map((key) => {
      const label = labels[key];
      const move = (dir) =>
        act(
          'move-' + dir,
          icon('expand'),
          'plain ico',
          'aria-label="Move ' + label + ' ' + dir + '" title="Move ' + dir + '"',
        );
      return (
        '<div class="column-line" data-column="' +
        key +
        '">' +
        check('show-' + key, label, visible.includes(key)) +
        move('up') +
        move('down') +
        '</div>'
      );
    })
    .join('');
}
function chooseColumns() {
  const n = selected(),
    labels = columnLabels(n);
  dialog(
    'columns',
    'Columns · ' + n.name,
    '<div id="column-list">' +
      columnList(labels, visibleColumns(n, labels)) +
      '</div>' +
      '<div class="flex">' +
      act('reset-columns', 'Restore defaults', 'plain') +
      '</div>',
    'Apply',
  );
}
async function applyColumns(n) {
  const visible = [...el('column-list').children]
    .filter((line) => line.querySelector('input').checked)
    .map((line) => line.dataset.column);
  if (!visible.length) throw Error('Choose at least one column.');
  const labels = columnLabels(n);
  if (visible.join() === visibleColumns(n, labels).join()) {
    close();
    return;
  }
  const columns = { ...ws.columns, [n.id]: visible };
  if (visible.join() === Object.keys(labels).join()) delete columns[n.id];
  const value = await rpc('workspace_apply', { revision, workspace: { ...ws, columns } });
  close();
  if (value.revision < revision) return;
  // Only the view changed. Keep the scroll position, expanded packet and composer.
  ws = value.workspace;
  revision = value.revision;
  dirty = true;
  state(value);
  tree();
  log(following);
}
// Event.data is canonical spaced hex. Keep a one-character cell per byte,
// including spaces, and wrap contiguous placeholder runs in one element.
function asciiData(hex) {
  let text = '';
  for (let i = 0; i < hex.length; i += 3) text += String.fromCharCode(parseInt(hex.slice(i, i + 2), 16));
  return esc(text).replace(
    /[^\x20-\x7e]+/g,
    (run) => '<span class="nonprint">' + '.'.repeat(run.length) + '</span>',
  );
}
function trafficCell(key, e, source, noticeColumn) {
  const notice = e.dir === 'ERR' || e.dir === 'INFO';
  switch (key) {
    case 'time':
      return '<td class="time">' + stamp(e.time) + '</td>';
    case 'dir':
      return '<td class="' + e.dir.toLowerCase() + '"><b>' + e.dir + '</b></td>';
    case 'layer': {
      const name = esc(sourceName(source) ?? e.id);
      return '<td class="label" title="' + name + '">' + name + '</td>';
    }
    case 'pid':
      return '<td>' + esc(e.decoded?.parameters?.map((p) => p.pid).join(' ') || '') + '</td>';
    case 'value': {
      const d = e.decoded;
      const values = d?.parameters?.map((p) => p.display).filter(Boolean).join(' · ');
      const text = esc(d?.display || values || d?.warning || '');
      return '<td class="label" title="' + text + '">' + text + '</td>';
    }
    case 'id':
      if (e.pgn) return '<td title="' + esc(e.decoded?.name) + '">' + esc(e.pgn) + '</td>';
      if (selected().type === 'OBD-II') return '<td>' + esc(e.decoded?.mode || '') + '</td>';
      return '<td>' + esc(e.can || (isDiagnostic(source) ? e.data.slice(0, 2) : '')) + '</td>';
    case 'service': {
      const service = notice ? '' : diagnosticName(e, source);
      const desc =
        esc(service) +
        (service && e.note && !['positive', 'negative', 'pending'].includes(e.note)
          ? ' · ' + esc(e.note)
          : '');
      return (
        '<td title="' +
        desc +
        '" class="label ' +
        (service.startsWith('NRC') ? 'err' : '') +
        '">' +
        desc +
        '</td>'
      );
    }
    case 'bytes':
      return '<td class="num">' + len(e.data) + '</td>';
    case 'hex':
    case 'ascii':
      if (notice)
        return (
          '<td class="' + e.dir.toLowerCase() + '">' + (key === noticeColumn ? esc(e.note) : '') + '</td>'
        );
      return key === 'hex'
        ? '<td class="data">' + esc(e.data) + '</td>'
        : '<td class="ascii">' + asciiData(e.data) + '</td>';
  }
}
function log(follow = false, scrollY = box.scrollTop) {
  const box = q('log'),
    x = box.scrollLeft,
    y = scrollY,
    n = selected();
  if (!n.id) {
    box.innerHTML =
      '<div class="empty"><h2>Start a workspace</h2><span class="small">Connect an interface or open a saved configuration.</span><div class="flex">' +
      act('add', 'Add interface', 'accent') +
      act('load', 'Open .ctcfg') +
      '</div></div>';
    q('count').textContent = 'No interfaces';
    jumpToLatest.hidden = true;
    return;
  }
  const events = rows;
  const labels = columnLabels(n);
  const columns = visibleColumns(n, labels);
  const count = columns.length + 1;
  const noticeColumn = columns.find((key) => key === 'hex' || key === 'ascii');
  let html =
    '<table aria-label="Traffic"><thead><tr><th class="gutter" aria-label="Expand"></th>' +
    columns
      .map(
        (key) =>
          '<th data-column="' +
          key +
          '">' +
          (key === 'time'
            ? act(
                'time',
                'Time ' + (ws.clock === 'micro' ? '(µs/min)' : '(µs)'),
                'plain mutebtn',
                'title="Switch timestamp format"',
              )
            : labels[key]) +
          '</th>',
      )
      .join('') +
    '</tr></thead><tbody>' +
    spacer(start, count);
  const arrows = [icon('expand'), icon('collapse')];
  for (const e of events) {
    const source = node(e.id),
      open = e.seq === expanded?.event.seq;
    html +=
      '<tr data-row="' +
      e.seq +
      '" tabindex="0" aria-expanded="' +
      open +
      '" class="' +
      (open ? 'expanded' : '') + (viewFilter.neighbor(e.seq) ? ' vf-neighbor' : '') +
      '"><td class="gutter"><span class="chev">' +
      arrows[+open] +
      '</span></td>';
    if (!noticeColumn && (e.dir === 'ERR' || e.dir === 'INFO')) {
      html +=
        '<td colspan="' + columns.length + '" class="' + e.dir.toLowerCase() + '">' + esc(e.note) + '</td>';
    } else {
      for (const key of columns) html += trafficCell(key, e, source, noticeColumn);
    }
    html += '</tr>';
    if (open)
      html +=
        '<tr class="detail"><td colspan="' +
        count +
        '"><div class="wrap"><b>Payload · ' +
        len(e.data) +
        ' bytes ' +
        (e.fd ? '· FD ' : '') +
        (e.brs ? 'BRS ' : '') +
        (e.rtr ? 'RTR' : '') +
        '</b><div class="payload">' +
        diagnosticDetails(e, source) +
        '<span class="small">Data (hex)</span><span>' +
        esc(e.data) +
        '</span><span class="small">Data (ASCII)</span><span class="ascii">' +
        asciiData(e.data) +
        '</span></div>' +
        (expanded.frames.length
          ? '<b>Frames · ' +
            expanded.frames.length +
            '</b>' +
            expanded.frames
              .map((f) =>
                f
                  ? '<div class="frame"><span>' +
                    stamp(f.time) +
                    '</span><b class="' +
                    f.dir.toLowerCase() +
                    '">' +
                    f.dir +
                    '</b><span>' +
                    esc(f.can) +
                    '</span><span>' +
                    esc(f.data) +
                    '</span></div>'
                  : '<span>Frame expired</span>',
              )
              .join('')
          : '') +
        '</div></td></tr>';
  }
  box.innerHTML =
    html +
    spacer(total - start - rows.length, count) +
    '</tbody></table>' +
    (events.length
      ? ''
      : '<div class="edit small">' + esc(connection(n)?.error || (viewFilter.query() ? 'No matches. Edit the display filter or choose Show all.' : 'No captured traffic.')) + '</div>');
  box.scrollTop = follow ? box.scrollHeight : y;
  box.scrollLeft = x;
  counts();
}
async function expand(row) {
  const seq = +row.dataset.row;
  if (expanded?.event.seq === seq) {
    inspection = null;
    expanded = null;
    log();
    onScroll();
    return;
  }
  const pending = (inspection = rpc('trace_inspect', { seq }));
  try {
    const detail = await pending;
    if (inspection !== pending || !row.isConnected) return;
    if (!detail) {
      status('This message has expired from the capture.', true);
      return;
    }
    expanded = detail;
  } finally {
    if (inspection === pending) inspection = null;
  }
  following = false;
  log();
  const box = q('log'),
    detail = box.querySelector('.detail');
  if (detail) {
    box.scrollLeft = 0;
    const rect = detail.getBoundingClientRect(),
      area = box.getBoundingClientRect();
    if (rect.bottom > area.bottom)
      box.scrollTop += Math.min(rect.bottom - area.bottom, rect.top - area.top - 56);
  }
}
function draft() {
  const n = selected();
  return (drafts[n.type + ':' + n.id] ??= {
    sid: n.type === 'J1939' ? 'FECA' : 'raw',
    manual: '',
    pgn: '',
    values: {},
    data: '',
    can: ws.nodes.find((t) => t.parent === n.id && t.type === 'ISO-TP')?.tx || '',
    index: -1,
  });
}
function defs(s) {
  return find(s)?.fields || [];
}
function fields() {
  const d = draft();
  if (selected().type === 'J1939' && d.sid === 'raw') return { service: d.manual, fields: [] };
  return { service: d.sid, fields: defs(d.sid).map(({ default: def }, i) => d.values[d.sid + '_' + i] ?? def) };
}
let previewKey = 0;
async function preview() {
  const target = el('preview'),
    key = ++previewKey;
  if (!target) return;
  try {
    const data =
      draft().sid === 'raw' && selected().type !== 'J1939'
        ? asHex(draft().manual, true)
        : (await rpc('encode', { ...fields(), protocol: selected().type })).data;
    if (key !== previewKey) return;
    target.textContent = data;
    target.className = 'mono tx';
  } catch (e) {
    if (key === previewKey) {
      target.textContent = e.message;
      target.className = 'err';
    }
  }
}
function editor() {
  const n = selected(),
    box = q('send');
  if (n.type === 'Terminal') return;
  if (n.sources) {
    box.innerHTML = '';
    return;
  }
  const d = draft(),
    diagnostic = isDiagnostic(n),
    supportsTester = diagnostic && !['OBD-II', 'J1939'].includes(n.type),
    can = n.type === 'CAN',
    label = diagnostic
      ? 'Send request'
      : can
        ? 'Send frame'
        : n.type === 'UART'
          ? 'Send bytes'
          : 'Send message';
  let s =
    '<div class="tabs">' +
    (supportsTester
      ? act('sendtab', 'Send', tab === 'send' ? 'selected' : '') +
        act('tester', 'Tester present', tab === 'tester' ? 'selected' : '')
      : '<b style="padding:7px 0">' + label + '</b>') +
    '<div class="right flex">' +
    (supportsTester ? '<div id="tpstate" class="flex"></div>' : '') +
    '<button class="plain shortcuts" title="Double-click a message to copy it into Send. Click the arrow to inspect the packet.&#10;' +
    'In frame and message fields, ↑ / ↓ recall history. Enter sends and clears.&#10;' +
    'Shift+Enter retains the message. Hold Shift+Enter to repeat.&#10;' +
    'Ctrl+S saves the configuration. Ctrl+O loads a configuration.">Shortcuts</button>' +
    '</div></div><div class="edit">';
  if (!diagnostic) {
    s +=
      '<div class="fields">' +
      (can ? field('CAN ID (hex)', 'canid', d.can, 'short', 'maxlength="10"') : '') +
      (n.type === 'J1939-TP' ? field('PGN (hex)', 'pgn', d.pgn, 'short', 'maxlength="8" list="pg-names"') : '') +
      field(can ? 'CAN data (hex)' : 'Data (hex)', 'rawdata', d.data, 'fill') +
      act('send', 'Send', 'accent') +
      '</div>';
  } else if (supportsTester && tab === 'tester') {
    s +=
      '<div class="fields">' +
      field('Message (hex)', 'keepmsg', n.message, 'fill') +
      field('Interval (ms)', 'interval', n.interval, 'short', num) +
      act('start', channel(n)?.remaining_ms != null ? 'Restart' : 'Start', 'accent') +
      '</div><div class="small">Sends the exact bytes entered. ' +
      (n.type === 'KWP2000'
        ? 'Use 3E or 3E 01 for a response or 3E 02 to suppress it.'
        : 'Use 3E 00 for a response or 3E 80 to suppress it.') +
      '</div>';
  } else {
    const count = defs(d.sid).length || 1;
    s +=
      '<div class="args ' +
      (count > 2 ? 'many' : '') +
      '"><label class="service">' + (n.type === 'OBD-II' ? 'Mode' : n.type === 'J1939' ? 'Request PGN' : 'Service') +
      '<select id="service">' +
      opt('raw', 'Manual entry', d.sid) +
      catalogs[n.type].map((a) => opt(a.sid, a.sid + '  ' + a.name, d.sid)).join('') +
      '</select></label>';
    s +=
      d.sid === 'raw'
        ? n.type === 'J1939'
          ? field('Requested PGN (hex)', 'manual', d.manual, 'fill', 'maxlength="8" list="pg-names"')
          : field('Request (hex)', 'manual', d.manual, 'fill')
        : '<div class="argfields" style="--count:' +
          count +
          '">' +
          defs(d.sid)
            .map(({ name, default: def }, i) =>
              field(name + ' (hex)', 'arg' + i, d.values[d.sid + '_' + i] ?? def, 'field'),
            )
            .join('') +
          '</div>';
    s +=
      '</div><div class="flex"><span class="small">PDU</span><span class="grow mono" id="preview" style="overflow-wrap:anywhere"></span>' +
      act('send', label, 'accent') +
      '</div><div class="tline small"><label class="fieldrow">no_response_timeout_ms <input class="shortnum" id="noresp" value="' +
      n.no_response_timeout_ms +
      '" ' +
      num +
      '></label><label class="fieldrow">timeout_ms <input class="shortnum" id="total" value="' +
      n.timeout_ms +
      '" ' +
      num +
      '></label></div>';
  }
  box.innerHTML = s + '</div>';
  if (isJ1939(n) && !el('pg-names')) {
    const list = document.createElement('datalist');
    list.id = 'pg-names';
    document.body.append(list);
    attempt(async () => {
      const groups = await pgnNames();
      for (const [pgn, name] of groups) list.append(new Option(name, pgn));
    });
  }
  if (n.type === 'OBD-II' && el('arg0')) {
    const input = el('arg0');
    attempt(async () => {
      const { parameters } = await rpc('services', { protocol: n.type, service: d.sid });
      if (!input.isConnected || !parameters.length) return;
      const list = document.createElement('datalist');
      list.id = 'obd-choices';
      for (const { id, name } of parameters) list.append(new Option(name, id));
      input.after(list);
      input.setAttribute('list', list.id);
    });
  }
  preview();
  updateTimer();
  if (passive(n))
    box.querySelectorAll('[data-do="send"],[data-do="start"]').forEach((b) => (b.disabled = true));
}
function updateTimer() {
  const n = selected(),
    ch = channel(n),
    target = el('tpstate'),
    link = connection(n);
  if (n.type === 'Terminal') updateTerminalInput(n);
  if (target) {
    if (ch?.remaining_ms == null) target.innerHTML = '';
    else {
      if (!el('remaining'))
        target.innerHTML =
          '<span class="badge">Tester present <b class="mono" id="remaining"></b></span>' +
          act('stop', 'Stop', 'plain err');
      el('remaining').textContent =
        ch.remaining_ms === 0 && ch.busy ? 'Waiting' : (ch.remaining_ms / 1000).toFixed(1) + ' s';
    }
  }
  const send = q('send').querySelector('[data-do=send]');
  if (send) send.disabled = !active(n) || ch?.can_send === false;
  const start = q('send').querySelector('[data-do=start]');
  if (start) start.disabled = !active(n) || !!ch?.serving;
  el('connection').classList.toggle('err', !!link?.error);
  el('connection').textContent = n.sources
    ? ''
    : imported(n) ? 'Imported · Passive'
    : ch?.serving ? 'Serving requests'
    : link?.recovering
      ? 'Recovering · ' + link.error
      : link?.error ||
        (!link?.connected
          ? 'Disconnected'
          : passive(n)
            ? 'Passive · TX disabled'
            : ch?.queued
              ? 'Queued behind Tester Present'
              : ch?.request
                ? 'Waiting for reply'
                : 'Connected');
}
function render() {
  tree();
  heading();
  generation++;
  pressedPointer = inspection = null;
  rows = [];
  start = total = pageSeq = 0;
  expanded = null;
  following = true;
  const terminal = selected().type === 'Terminal';
  viewFilter.render();
  box.hidden = terminal;
  q('terminal').hidden = !terminal;
  if (terminal) {
    jumpToLatest.hidden = true;
    openTerminal(selected());
    updateTimer();
    return;
  }
  log(true);
  editor();
  requestPage();
  updateTimer();
}
function select(id) {
  selection = id;
  expanded = null;
  tab = 'send';
  q('log').scrollLeft = 0;
  render();
  status(selected().sources ? 'Merged by timestamp' : 'Ready');
}
function int(id) {
  const value = Number(el(id).value);
  if (!Number.isSafeInteger(value) || value < 1 || value > 3600000)
    throw Error('Enter a positive whole number of milliseconds.');
  return value;
}
// Preserve focus when a timer field loses focus to a sibling or the Send button.
// Serialize edits with subsequent sends so a fast click can't reuse old settings.
let timingQueue = Promise.resolve();
function timing() {
  const n = selected();
  if (!isDiagnostic(n)) return timingQueue;
  const change = el('noresp')
    ? { no_response_timeout_ms: int('noresp'), timeout_ms: int('total') }
    : { message: asHex(el('keepmsg').value), interval: int('interval') };
  timingQueue = timingQueue
    .catch(() => {})
    .then(async () => {
      const current = node(n.id);
      if (!current || !Object.keys(change).some((k) => current[k] !== change[k])) return;
      const workspace = structuredClone(ws);
      Object.assign(
        workspace.nodes.find((a) => a.id === n.id),
        change,
      );
      const value = await rpc('workspace_apply', { revision, workspace });
      if (value.revision < revision) return;
      ws = value.workspace;
      revision = value.revision;
      dirty = true;
      state(value);
      tree();
    });
  return timingQueue;
}
let sending = false;
async function send(keep) {
  const n = selected(),
    d = draft();
  if (n.sources || sending) return;
  requireActive(n);
  if (!active(n)) throw Error('Connect the interface first.');
  sending = true;
  try {
    if (isDiagnostic(n)) await timing();
    if (selection !== n.id) throw Error('Target changed. Request cancelled.');
    const can = n.type === 'CAN',
      diagnostic = isDiagnostic(n);
    const args = diagnostic
      ? d.sid === 'raw' && n.type !== 'J1939'
        ? { data: asHex(d.manual) }
        : fields()
      : { data: asHex(d.data, can), can_id: can ? address(d.can) : '' };
    if (n.type === 'J1939-TP') args.pgn = d.pgn;
    const result = await rpc('send', { ...args, layer: n.id, revision });
    if (!diagnostic) {
      const list = (history[n.id] ??= []);
      if (list[0]?.data !== args.data || list[0]?.can !== args.can_id || list[0]?.pgn !== result.pgn)
        list.unshift({ can: args.can_id, pgn: result.pgn, data: args.data });
      list.length = Math.min(list.length, 100);
      d.index = -1;
      if (!keep && selection === n.id && clean(d.data) === clean(args.data)) {
        d.data = '';
        el('rawdata').value = '';
        if (can) {
          d.can = '';
          el('canid').value = '';
        }
      }
    }
    if (!following) latest();
    status(
      result.request ? 'Request ' + result.request + ' accepted' : 'Queued ' + len(result.data) + ' bytes',
    );
  } finally {
    sending = false;
  }
}
function recall(diff) {
  const d = draft(),
    list = history[selection] || [];
  if (!list.length) return;
  if (d.index === -1) d.before = { can: d.can, pgn: d.pgn, data: d.data };
  d.index = Math.max(-1, Math.min(list.length - 1, d.index + diff));
  Object.assign(d, d.index === -1 ? d.before : list[d.index]);
  if (el('canid')) el('canid').value = d.can;
  if (el('pgn')) el('pgn').value = d.pgn;
  el('rawdata').value = d.data;
}
async function duplicate(row) {
  const e = rows.find((x) => x.seq === Number(row.dataset.row));
  if (!e || !['TX', 'RX'].includes(e.dir) || !node(e.id)) return;
  if (selection !== e.id) select(e.id);
  const n = selected(),
    d = draft();
  tab = 'send';
  if (n.type === 'J1939') {
    const requested = e.decoded?.requested || e.pgn;
    d.manual = requested || '';
    d.sid = find(requested) ? requested : 'raw';
  } else if (isDiagnostic(n)) {
    const sid = e.data.slice(0, 2);
    const values = isDiagnosticRequest(e) && find(sid)
      ? await rpc('request_fields', { protocol: n.type, data: e.data })
      : null;
    if (selection !== e.id || d !== draft()) return;
    d.manual = e.data;
    d.sid = values ? sid : 'raw';
    values?.forEach((v, i) => (d.values[sid + '_' + i] = v));
  } else {
    d.data = e.data;
    d.index = -1;
    if (n.type === 'CAN') d.can = e.can;
    if (n.type === 'J1939-TP') d.pgn = e.pgn;
  }
  editor();
  (el('rawdata') || el('manual') || el('arg0'))?.focus({ preventScroll: true });
  status('Copied to Send' + (passive(n) ? ' · TX disabled' : ''));
}

function close() {
  modal = '';
  q('popup').innerHTML = '';
  r.querySelector('.work').inert = false;
  r.querySelector('.toolbar').inert = false;
}
function dialog(key, title, content, submit) {
  modal = key;
  r.querySelector('.work').inert = true;
  r.querySelector('.toolbar').inert = true;
  q('popup').innerHTML =
    '<div class="veil"><div class="dialog ' +
    (key === 'filters' ? 'wide' : '') +
    '" role="dialog" aria-modal="true" aria-label="' +
    esc(title) +
    '"><div class="heading flex"><b>' +
    esc(title) +
    '</b>' +
    act('close', icon('close'), 'right plain', 'aria-label="Close"') +
    '</div><div class="edit">' +
    content +
    '<span class="err" id="dialogerr" role="alert"></span><div class="flex bottom">' +
    act('close', submit ? 'Cancel' : 'Close', 'right') +
    (submit ? act('apply', submit, 'accent') : '') +
    '</div></div></div></div>';
  q('popup').querySelector('input,select')?.focus({ preventScroll: true });
}
const nameField = (v) => field('Name', 'custom', v, '', 'maxlength="48"');
const check = (id, label, value = false) =>
  '<label class="check"><input type="checkbox" id="' +
  id +
  '" ' +
  (value ? 'checked' : '') +
  '>' +
  label +
  '</label>';
function rates(n) {
  return (
    field(
      n.type === 'UART' ? 'Baud rate (8N1)' : 'Bit rate (bit/s)',
      'rate',
      n.rate,
      '',
      'type="number" min="1"',
    ) +
    (n.device?.startsWith('j2534:')
      ? '<span class="small">Classic CAN · No hardware listen-only mode</span>'
      : n.type === 'CAN'
        ? check('fd', 'CAN FD', n.fd) +
          field('Data rate (bit/s)', 'datarate', n.data_rate || 2000000, '', 'type="number" min="1"')
        : '')
  );
}
let devices = [],
  managedDevice = '';
const pickedDevice = () => devices.find((d) => d.id === el('newdev').value);
function inWorkspace(device, port) {
  return ws.nodes.some(
    (n) =>
      !n.parent &&
      ((n.device === device.id && (n.interface || '') === port.key) ||
        (port.legacy_id && n.device === port.legacy_id)),
  );
}
async function addInterface(preselected = '') {
  const info = await rpc('devices');
  devices = info.devices;
  const serial = devices.filter((d) => d.id.startsWith('uart:'));
  devices = devices.filter((d) => d.interfaces.some((port) => !inWorkspace(d, port)));
  if (preselected && !devices.some((d) => d.id === preselected))
    throw Error('No additional interfaces are available on this device.');
  const initial = preselected || devices[0]?.id || 'uart:';
  const options = devices
    .filter((d) => !d.id.startsWith('uart:'))
    .map((d) => opt(d.id, d.label, initial))
    .join('');
  let uart = '';
  if (!preselected) {
    const manual = { id: 'uart:', label: 'Enter serial port', interfaces: [{ type: 'UART', key: '' }] };
    devices.push(manual);
    uart =
      '<optgroup label="UART">' +
      serial
        .map((d) =>
          inWorkspace(d, d.interfaces[0])
            ? '<option disabled>' + esc(d.interfaces[0].name) + ' (already added)</option>'
            : opt(d.id, d.label, initial),
        )
        .join('') +
      opt(manual.id, manual.label, initial) +
      '</optgroup>';
  }
  dialog(
    'add',
    preselected ? 'Add interfaces' : 'Add device',
    '<label>Device<select id="newdev"' +
      (preselected ? ' disabled' : '') +
      '>' +
      uart +
      options +
      '</select></label><div id="newopts" class="stack"></div>' +
      info.errors.map((e) => '<span class="err">' + esc(e) + '</span>').join(''),
    'Add',
  );
  addOptions();
}
function addOptions() {
  const dev = pickedDevice(),
    ports = dev.interfaces;
  if (ports.length === 1) {
    const port = ports[0];
    el('newopts').innerHTML =
      (dev.id === 'uart:'
        ? field('Serial port', 'uartpath', '', '', 'placeholder="COM3 or /dev/ttyUSB0"') +
          field('Name', 'custom', '', '', 'maxlength="48" placeholder="Use port name"')
        : nameField((port.legacy_id ? dev.label : port.name).slice(0, 48))) +
      rates({ device: dev.id, type: port.type, rate: port.type === 'CAN' ? 500000 : 115200 }) +
      check('monitor', 'Passive');
    el('monitor').disabled = dev.id === 'uart:' || port.listen_only === false;
    if (port.fd === false && el('fd')) el('fd').disabled = true;
    return;
  }
  const current = deviceRoots(dev.id);
  el('newopts').innerHTML =
    (current.length ? '' : field('Device name', 'custom', dev.label.slice(0, 48), '', 'maxlength="48"')) +
    '<div class="flex"><b>Interfaces</b><span class="right small">Rate (bit/s)</span></div>' +
    ports
      .map((port, i) => {
        const used = inWorkspace(dev, port);
        const checked = !used && !port.optional;
        return (
          '<div class="device-option"><label class="check"><input type="checkbox" name="port" value="' +
          i +
          '" ' +
          (used ? 'disabled' : checked ? 'checked' : '') +
          '>' +
          esc(port.name) +
          '</label>' +
          (used
            ? '<span class="small">Already added</span>'
            : '<input id="portRate' +
              i +
              '" type="number" min="1" aria-label="' +
              esc(port.name) +
              ' rate" value="' +
              (port.type === 'CAN' ? 500000 : 115200) +
              '" ' +
              (checked ? '' : 'disabled') +
              '>') +
          '</div>'
        );
      })
      .join('') +
    (dev.id.startsWith('j2534:')
      ? '<span class="small">Classic CAN · No hardware listen-only mode. Select 3/11 only if the adapter supports J2534-2. Disconnect the device before switching modes.</span>'
      : '') +
    '<span class="small">Interfaces start disconnected. Configure each interface separately after adding it.</span>';
}
function manageDevice(id) {
  managedDevice = id;
  const roots = deviceRoots(id);
  dialog(
    'device',
    'Device',
    nameField(deviceName(id)) +
      '<span class="small" style="overflow-wrap:anywhere">' +
      esc(id) +
      '</span>' +
      roots
        .map(
          (n) =>
            '<div class="device-option"><span>' +
            esc(n.name) +
            ' · ' +
            esc(interfaceName(n)) +
            '</span><span class="small">' +
            (connection(n)?.recovering
              ? 'Recovering'
              : connection(n)?.connected
                ? 'Connected'
                : 'Disconnected') +
            '</span></div>',
        )
        .join('') +
      '<div class="flex">' +
      act('device_connect', 'Connect all') +
      act('device_disconnect', 'Disconnect all') +
      act('addports', 'Add interfaces') +
      '</div>' +
      act('remove-device', 'Remove device', 'plain err'),
    'Save',
  );
}
async function addSelectedPorts(dev, name) {
  const ports = [...r.querySelectorAll('input[name=port]:checked')].map((input) => {
    const p = dev.interfaces[Number(input.value)],
      rate = Number(el('portRate' + input.value).value);
    if (!Number.isSafeInteger(rate) || rate < 1) throw Error('Enter a positive rate for ' + p.name + '.');
    return { device: dev.id, interface: p.key, id: uid(), name: p.name, type: p.type, rate };
  });
  if (!ports.length) throw Error('Select at least one interface.');
  await commit((w) => {
    (w.device_names ??= {})[dev.id] = name || w.device_names[dev.id] || dev.label.slice(0, 48);
    w.nodes.push(...ports);
  }, ports[0].id);
  status('Added ' + ports.map((p) => p.name).join(', ') + '. Connect when ready.');
}
function addresses(n, bus) {
  const j1939 = n.type === 'J1939-TP';
  return (
    '<label>CAN frame format<select id="isofmt">' +
    opt('classic', 'Classic CAN · 8 bytes', n.fd ? 'fd' : 'classic') +
    '<option value="fd" ' +
    (n.fd ? 'selected ' : '') +
    (bus.fd ? '' : 'disabled') +
    '>CAN FD · 64 bytes, BRS' +
    (bus.fd ? '' : ' (requires FD interface)') +
    '</option></select></label>' +
    '<div class="fields">' +
    field(j1939 ? 'Local address (hex)' : 'TX CAN ID', 'tx', n.tx, 'fill') +
    field(j1939 ? 'Peer address (hex)' : 'RX CAN ID', 'rx', n.rx, 'fill') +
    '</div><span class="small">' +
    (j1939 ? 'Use assigned addresses 00–FD. No automatic address claim. Classic uses J1939-21 even on an FD bus. Select FD for J1939-22.'
      : 'Use 1–3 hex digits for standard IDs and 4–8 for extended IDs.') + '</span>' +
    (j1939 ? check('broadcast', 'Broadcast raw transport sends (diagnostics stay directed)', n.broadcast) : '')
  );
}
function addChild(type) {
  const parent = selected();
  if (!childTypes(parent).includes(type)) return;
  dialog(
    'child',
    'Add ' + type,
    nameField(type) +
      '<input type="hidden" id="childType" value="' + type + '" data-parent="' + parent.id + '">' +
      (type === 'Terminal' ? terminalFields() : '') +
      (type === 'J1939-TP' ? addresses({ type, tx: 'F9', rx: '00' }, parent) : '') +
      (type === 'ISO-TP' ? addresses({ tx: '7E0', rx: '7E8' }, parent) : '') +
      (imported(parent) ? '<span class="small">Passive · Decode existing traffic</span>' : check('monitor', 'Passive')),
    'Add',
  );
}
function config() {
  const n = selected();
  let s = nameField(n.name);
  if (!n.parent && imported(n)) return dialog('config', 'Rename capture', s, 'Apply');
  if (!n.parent) {
    s +=
      (n.interface || ws.device_names?.[n.device]
        ? '<span class="small">' + esc(interfaceAddress(n)) + '</span>'
        : field('Interface', 'device', n.device)) + rates(n);
    if (n.type === 'CAN') {
      const value = n.filters === null ? 'all' : n.filters.length ? 'custom' : 'none';
      s +=
        '<label>Raw CAN subscription<select id="filtermode">' +
        opt('all', 'All standard and extended IDs', value) +
        opt('none', 'Transport subscriptions only', value) +
        opt('custom', 'Custom filters', value) +
        '</select></label><label id="filterbox" style="display:' +
        (value === 'custom' ? 'flex' : 'none') +
        '">ID and mask pairs (hex), one per line<textarea id="pairs" spellcheck="false" placeholder="7E0 7F0">' +
        esc((n.filters || []).map((f) => f.id + ' ' + f.mask).join('\n')) +
        '</textarea></label>';
    }
    s +=
      '<span class="small">Changing physical settings disconnects this interface. Reconnect to apply them.</span>';
  } else {
    s +=
      '<label>Parent layer<select id="parent">' +
      ws.nodes
        .filter((p) => validParent(n, p))
        .map((p) => opt(p.id, p.name, n.parent))
        .join('') +
      '</select></label>';
    if (['ISO-TP', 'J1939-TP'].includes(n.type)) s += addresses(n, node(n.parent));
    if (n.type === 'Terminal') s += terminalFields(n.terminal);
    if (isDiagnostic(n))
      s +=
        field('no_response_timeout_ms', 'noms', n.no_response_timeout_ms, '', num) +
        field('timeout_ms', 'maxms', n.timeout_ms, '', num);
    if (isDiagnostic(n) && !['OBD-II', 'J1939'].includes(n.type))
      s +=
        field('Tester present message (hex)', 'keepcfg', n.message) +
        field('Interval (ms)', 'every', n.interval, '', num);
  }
  dialog('config', 'Configure ' + n.type, s, 'Apply');
}
async function filters() {
  const bus = root(selected()),
    manager = await rpc('filters', { layer: bus.id, revision });
  function table(rows, head) {
    return (
      '<table class="filter"><thead><tr><th>' +
      head +
      '</th><th>Format</th><th>ID</th><th>Mask</th><th>Matches</th></tr></thead><tbody>' +
      rows.join('') +
      '</tbody></table>'
    );
  }
  const row = (label, f) =>
    '<tr><td>' +
    label +
    '</td>' +
    (f
      ? '<td>' +
        f.format +
        '</td><td class="mono">' +
        f.id +
        '</td><td class="mono">' +
        f.mask +
        '</td><td>' +
        (parseInt(f.mask, 16) === 0
          ? 'All IDs'
          : parseInt(f.mask, 16) === (f.format === '11-bit' ? 2047 : 536870911)
            ? 'Exact'
            : 'Masked') +
        '</td>'
      : '<td colspan="4" class="muted">No filters</td>') +
    '</tr>';
  const stores = manager.stores.flatMap((s) => {
    const n = node(s.layer),
      owner =
        badge(n) +
        ' ' +
        esc(n.name) +
        ' <small>' +
        s.filters.length +
        ' / ' +
        manager.filter_capacity +
        '</small>';
    const entries = s.filters.length ? s.filters.map((f, i) => row(i ? '' : owner, f)) : [row(owner, null)];
    return entries.concat(
      s.inherited_by.map(
        (id) =>
          '<tr><td>' +
          badge(node(id)) +
          ' ' +
          esc(node(id).name) +
          '</td><td colspan="4" class="muted">Uses ' +
          esc(n.name) +
          ' · no separate CAN store</td></tr>',
      ),
    );
  });
  const counts = manager.stores.reduce((count, s) => count + s.filters.length, 0);
  const summary =
    '<div class="flex"><b class="' +
    (manager.applied ? 'live' : 'muted') +
    '">' +
    (manager.applied ? 'Applied' : 'Offline preview') +
    '</b><span>' +
    manager.stores.length +
    ' / ' +
    manager.store_capacity +
    ' stores</span><span class="right">' +
    counts +
    ' subscriptions → ' +
    manager.combined.length +
    ' combined filters</span></div>' +
    (manager.monitoring ? '<div class="small">CAN Monitor accepts all standard and extended IDs. Layer subscriptions are unchanged.</div>' : '');
  const combined = manager.combined.map((f, i) => row('Filter ' + (i + 1), f));
  dialog(
    'filters',
    'CanFilterManager · ' + bus.name,
    summary +
      table(combined.length ? combined : [row('Backend', null)], 'Combined') +
      '<b>CanFilterStore by layer</b>' +
      table(stores, 'Layer') +
      '<div class="small">A set mask bit must match. Broader filters cover narrower subscriptions. Raw CAN subscriptions are editable under Configure.</div>' +
      act('editfilters', 'Configure ' + esc(bus.name)),
    '',
  );
}
function logger(edit) {
  const n = edit
    ? selected()
    : { name: 'Logger ' + (ws.logs.length + 1), sources: [selected().type === 'Terminal' ? selected().parent : node(selection)?.id || ws.nodes[0].id] };
  function part(i, depth = 0) {
    if (i.type === 'Terminal') return '';
    return (
      '<label class="check" style="margin-left:' +
      depth * 17 +
      'px"><input type="checkbox" name="source" value="' +
      i.id +
      '" ' +
      (n.sources.includes(i.id) ? 'checked' : '') +
      '>' +
      esc(depth ? i.name : sourceName(i)) +
      '<small>' +
      i.type +
      '</small></label>' +
      ws.nodes
        .filter((p) => p.parent === i.id)
        .map((p) => part(p, depth + 1))
        .join('')
    );
  }
  dialog(
    edit ? 'editlog' : 'logger',
    edit ? 'Log sources' : 'New log window',
    nameField(n.name) +
      '<div class="stack"><b>Include layers</b>' +
      ws.nodes
        .filter((i) => !i.parent)
        .map((i) => part(i))
        .join('') +
      '</div>' +
      (edit ? act('remove', 'Close log window', 'plain err') : ''),
    edit ? 'Apply' : 'Open',
  );
}
const branch = (id) => [id, ...ws.nodes.filter((n) => n.parent === id).flatMap((n) => branch(n.id))];
const uid = () => 'n' + crypto.getRandomValues(new Uint32Array(3)).join('');
function remove() {
  const n = selected(),
    kids = branch(n.id).slice(1);
  dialog(
    'delete',
    'Remove ' + n.name + '?',
    kids.length
      ? '<span>Also removes ' +
          kids.map((id) => esc(node(id).name)).join(', ') +
          ' and any logs left without sources.</span>'
      : '<span>Remove from this workspace?</span>',
    'Remove',
  );
}
function showIpc(session) {
  q('ipc').textContent = session ? 'IPC · ' + session.name : 'IPC';
  q('ipc').title = session?.endpoint || 'Local IPC session';
}
async function apply() {
  if (modal === 'clear-buffer') {
    const update = await rpc('buffer_clear', { revision });
    close();
    lost = 0;
    state(update, true);
    status('Master buffer cleared');
    return;
  }
  if (modal === 'settings') {
    const limits = { rows: el('bufferrows').valueAsNumber, mib: el('buffermib').valueAsNumber };
    if (!Number.isSafeInteger(limits.rows) || !Number.isSafeInteger(limits.mib) || limits.rows < 1 || limits.mib < 1)
      throw Error('Enter positive whole numbers for both limits.');
    await rpc('buffer_settings', { limits });
    close();
    status('Buffer settings saved');
    return;
  }
  if (modal === 'ipc_start' || modal === 'ipc_stop') {
    const session = await rpc(modal, { name: el('ipcname').value.trim() });
    showIpc(session);
    close();
    status(session ? 'IPC listening on ' + session.endpoint : 'IPC stopped');
    return;
  }
  const n = selected(),
    path = el('uartpath')?.value.trim(),
    serial = /^com\d+$/i.test(path) ? path.toUpperCase() : path,
    name = el('custom')?.value.trim() || serial?.slice(0, 48);
  if (el('uartpath') && !serial) throw Error('Enter a serial port.');
  if (el('custom') && !name) throw Error('Enter a name.');
  if (modal === 'columns') return applyColumns(n);
  if (modal === 'device') {
    await commit((w) => ((w.device_names ??= {})[managedDevice] = name));
    return;
  }
  if (modal === 'delete' || modal === 'delete-device') {
    const whole = modal === 'delete-device',
      label = whole ? deviceName(managedDevice) : n.name;
    const gone = whole ? deviceRoots(managedDevice).flatMap((p) => branch(p.id)) : branch(n.id);
    await commit((w) => {
      w.nodes = w.nodes.filter((a) => !gone.includes(a.id));
      for (const l of w.logs) l.sources = l.sources.filter((i) => !gone.includes(i));
      w.logs = w.logs.filter((l) => l.sources.length);
    }, '');
    status('Removed ' + label);
    return;
  }
  if (modal === 'logger' || modal === 'editlog') {
    const sources = [...r.querySelectorAll('[name=source]:checked')].map((a) => a.value);
    if (!sources.length) throw Error('Select at least one layer.');
    const id = modal === 'logger' ? uid() : n.id;
    await commit((w) => {
      w.logs = w.logs.filter((l) => l.id !== id).concat({ id, name, sources });
    }, id);
    return;
  }
  if (modal === 'child') {
    const type = el('childType').value;
    if (n.id !== el('childType').dataset.parent || !childTypes(n).includes(type))
      throw Error('The selected layer changed. Close this dialog and choose a layer again.');
    const id = uid();
    const layer = { id, type, name, parent: n.id, passive: imported(n) || el('monitor').checked };
    if (type === 'J1939-TP') layer.broadcast = el('broadcast').checked;
    if (type === 'J1939') layer.no_response_timeout_ms = 1250;
    if (type === 'Terminal') layer.terminal = terminalOptions();
    if (el('tx'))
      Object.assign(layer, {
        tx: address(el('tx').value),
        rx: address(el('rx').value),
        fd: el('isofmt').value === 'fd',
      });
    await commit((w) => w.nodes.push(layer), id);
    return;
  }
  const cfg = { name };
  if (el('broadcast')) cfg.broadcast = el('broadcast').checked;
  if (el('termCols')) cfg.terminal = terminalOptions();
  if (el('rate')) {
    cfg.rate = +el('rate').value;
    if (!Number.isSafeInteger(cfg.rate) || cfg.rate < 1) throw Error('Enter a positive bit rate.');
    if (el('fd')) {
      cfg.fd = el('fd').checked;
      cfg.data_rate = +el('datarate').value;
    }
  }
  if (modal === 'add') {
    const dev = pickedDevice();
    if (dev.interfaces.length > 1) return addSelectedPorts(dev, name);
    const id = uid(),
      port = dev.interfaces[0];
    Object.assign(cfg, {
      device: serial ? 'uart:' + serial : dev.id,
      interface: port.key,
      type: port.type,
      id,
      passive: el('monitor').checked,
    });
    await commit((w) => w.nodes.push(cfg), id);
    status('Added ' + name + '. Connect when ready.');
    return;
  }
  if (el('parent')) cfg.parent = el('parent').value;
  if (el('device')) cfg.device = el('device').value.trim();
  if (el('tx')) {
    cfg.fd = el('isofmt').value === 'fd';
    cfg.tx = address(el('tx').value);
    cfg.rx = address(el('rx').value);
  }
  if (el('noms'))
    Object.assign(cfg, {
      no_response_timeout_ms: int('noms'),
      timeout_ms: int('maxms'),
    });
  if (el('keepcfg'))
    Object.assign(cfg, {
      message: asHex(el('keepcfg').value),
      interval: int('every'),
    });
  if (el('filtermode')) {
    const policy = el('filtermode').value;
    cfg.filters =
      policy === 'all'
        ? null
        : policy === 'none'
          ? []
          : el('pairs')
              .value.trim()
              .split(/\r?\n/)
              .map((line) => {
                const parts = line.trim().split(/\s+/);
                if (parts.length !== 2) throw Error('Supply ID and mask on each line.');
                return { id: address(parts[0]), mask: address(parts[1]) };
              });
  }
  await editLayer(n.id, cfg);
}
function editLayer(id, cfg) {
  return commit((w) =>
    Object.assign(
      w.nodes.find((n) => n.id === id),
      cfg,
    ),
  );
}
async function timer(enabled) {
  const id = selection;
  if (enabled) await timing();
  if (selection !== id) throw Error('Target changed. Timer update cancelled.');
  const result = await rpc('tester_present', { revision, layer: selection, enabled });
  state(result);
  editor();
  status('Tester present ' + (enabled ? 'running' : 'stopped'));
}
async function action(a, b, e) {
  await timingQueue.catch(() => {});
  const n = selected();
  switch (a) {
    case 'clear-buffer':
      if (!retained) return status('Master buffer is empty');
      dialog('clear-buffer', 'Clear master buffer?',
        '<div>Remove all captured rows from every session, including imported frames and decoded messages? Interfaces will stay connected.</div>' +
        '<div class="small">Save a .ctlog first to keep the current capture.</div>', 'Clear all rows');
      break;
    case 'settings': {
      const { limits, rows, bytes } = await rpc('buffer_settings');
      dialog('settings', 'Settings',
        '<b>Master buffer</b><div class="small"><span id="bufferusage">' +
        bufferUsage(rows, bytes) + '</span> in use</div><div class="fields">' +
        field('Maximum rows', 'bufferrows', limits.rows, 'fill', 'type="number" min="1024" max="10000000"') +
        field('Memory limit (MiB)', 'buffermib', limits.mib, 'fill', 'type="number" min="1"') +
        '</div><div class="small">All layers share this buffer. Live capture expires the oldest rows when either limit is reached.</div>', 'Save');
      break;
    }
    case 'ipc': {
      const session = await rpc('ipc_status');
      dialog(
        session ? 'ipc_stop' : 'ipc_start',
        'Local IPC',
        field('Session name', 'ipcname', session?.name || 'bench', '', session ? 'readonly' : 'maxlength="40"') +
          (session
            ? field('Endpoint', 'ipcpath', session.endpoint, '', 'readonly') +
              field('MCP command', 'ipccmd', 'commtool --mcp --attach ' + session.name, '', 'readonly')
            : '<p>Local clients can configure this workspace, open interfaces and send traffic.</p>'),
        session ? 'Stop IPC' : 'Start IPC',
      );
      break;
    }
    case 'view':
      select(b.dataset.id);
      break;
    case 'add':
      await addInterface();
      break;
    case 'device':
      manageDevice(b.dataset.device);
      break;
    case 'addports':
      await addInterface(managedDevice);
      break;
    case 'device_connect':
    case 'device_disconnect': {
      const result = await rpc(a, { device: managedDevice, revision });
      close();
      state(result);
      status(a === 'device_connect' ? 'Device connected' : 'Device disconnected');
      break;
    }
    case 'remove-device':
      dialog(
        'delete-device',
        'Remove ' + deviceName(managedDevice) + '?',
        '<span>Remove all interfaces, their layers and any logs left without sources?</span>',
        'Remove',
      );
      break;
    case 'add-layer':
      addChild(b.dataset.type);
      break;
    case 'term-raw':
      select(n.parent);
      break;
    case 'term-clear':
      await rpc('terminal_clear', { layer: selection, revision });
      terminalLatest();
      break;
    case 'term-latest':
      terminalLatest();
      break;
    case 'term-send':
      await sendTerminalLine();
      break;
    case 'delete':
      remove();
      break;
    case 'columns':
      chooseColumns();
      break;
    case 'reset-columns': {
      const labels = columnLabels(n);
      el('column-list').innerHTML = columnList(labels, Object.keys(labels));
      break;
    }
    case 'move-up':
    case 'move-down': {
      const line = b.closest('.column-line');
      if (a === 'move-up') line.previousElementSibling?.before(line);
      else line.nextElementSibling?.after(line);
      b.focus({ preventScroll: true });
      break;
    }
    case 'config':
      config();
      break;
    case 'catfish':
      await rpc('tool_open', { tool: 'catfish', layer: selection });
      break;
    case 'monitor':
      await rpc('monitor_open', { layer: n.id, revision });
      break;
    case 'filters':
      await filters();
      break;
    case 'editfilters':
      close();
      select(root(n).id);
      config();
      break;
    case 'save_log':
    case 'load_log':
    case 'import_capture':
    case 'export_capture':
    case 'save':
    case 'load':
      await changeFile(a, b?.dataset.extension);
      break;
    case 'close':
      close();
      break;
    case 'apply':
      await apply();
      break;
    case 'logger':
      logger(false);
      break;
    case 'editlog':
      logger(true);
      break;
    case 'remove':
      await commit((w) => (w.logs = w.logs.filter((l) => l.id !== n.id)), '');
      break;
    case 'time':
      await commit((w) => (w.clock = w.clock === 'micro' ? 'full' : 'micro'));
      break;
    case 'latest':
      box.focus({ preventScroll: true });
      latest();
      break;
    case 'send':
      await send(e.shiftKey);
      break;
    case 'tester':
      tab = 'tester';
      editor();
      break;
    case 'sendtab':
      tab = 'send';
      editor();
      break;
    case 'start':
    case 'stop':
      await timer(a === 'start');
      break;
    case 'connect': {
      const connected = connection(n)?.connected;
      const v = await rpc(connected ? 'interface_disconnect' : 'interface_connect', {
        layer: root(n).id,
        revision,
      });
      state(v);
      if (n.type === 'Terminal' && !connected) focusTerminal();
      status(connected ? 'Disconnected' : 'Connected');
      break;
    }
  }
}
function closeMenus(except) {
  for (const menu of r.querySelectorAll('.menu[open]')) if (menu !== except) menu.open = false;
}
document.addEventListener('click', (e) => closeMenus(e.target.closest('summary')?.parentElement));
document.addEventListener('focusin', (e) => closeMenus(e.target.closest('.menu')));
r.addEventListener('click', (e) => {
  const b = e.target.closest('[data-do]'),
    row = e.target.closest('[data-row]');
  if (!b) {
    if (row && e.target.closest('td.gutter')) attempt(() => expand(row));
    return;
  }
  attempt(() => action(b.dataset.do, b, e));
});
box.addEventListener('contextmenu', (e) => {
  if (e.target.closest('thead')) {
    e.preventDefault();
    attempt(() => action('columns'));
  }
});
r.addEventListener('dblclick', (e) => {
  const row = e.target.closest('[data-row]');
  if (row && !e.target.closest('td.gutter')) {
    e.preventDefault();
    attempt(() => duplicate(row));
  }
});
r.addEventListener('input', (e) => {
  const id = e.target.id,
    val = e.target.value;
  if (modal || id === 'termLine' || e.target.closest('#ctviewfilter,#ctquick')) return;
  const d = draft();
  if (id === 'rawdata' || id === 'canid' || id === 'pgn') {
    d[{ rawdata: 'data', canid: 'can', pgn: 'pgn' }[id]] = val;
    d.index = -1;
  }
  if (id === 'manual') d.manual = val;
  if (id.startsWith('arg')) d.values[d.sid + '_' + id.slice(3)] = val;
  preview();
});
r.addEventListener('change', (e) => {
  const id = e.target.id;
  if (e.target.name === 'port') {
    el('portRate' + e.target.value).disabled = !e.target.checked;
    return;
  }
  if (id === 'newdev') {
    addOptions();
    return;
  }
  if (id === 'filtermode') el('filterbox').style.display = e.target.value === 'custom' ? 'flex' : 'none';
  if (id === 'parent' && el('isofmt')) {
    const fd = node(e.target.value).fd;
    el('isofmt').options[1].disabled = !fd;
    el('isofmt').options[1].textContent = 'CAN FD · 64 bytes, BRS' + (fd ? '' : ' (requires FD interface)');
  }
  if (id === 'mode')
    attempt(async () => {
      try {
        await editLayer(selection, { passive: e.target.value === 'passive' });
      } finally {
        heading();
      }
    });
  if (id === 'service') {
    draft().sid = e.target.value;
    editor();
    el('service').focus({ preventScroll: true });
  }
  if (['noresp', 'total', 'keepmsg', 'interval'].includes(id)) attempt(timing);
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closeMenus();
  if (e.key === 'Escape' && modal) {
    close();
    return;
  }
  if (modal) {
    if (e.key === 'Enter' && e.target.tagName === 'INPUT') {
      e.preventDefault();
      attempt(apply);
    }
    return;
  }
  if (selected().type === 'Terminal' && terminalKey(e)) return;
  if (viewFilter.keydown(e)) return;
  const key = e.key.toLowerCase();
  if ((e.ctrlKey || e.metaKey) && ['s', 'o'].includes(key)) {
    e.preventDefault();
    closeMenus();
    attempt(() => changeFile((key === 's' ? 'save' : 'load') + (e.shiftKey ? '_log' : '')));
    return;
  }
  const row = e.target.closest('[data-row]');
  if (row && e.key === 'Enter') {
    attempt(() => expand(row));
    return;
  }
  if (e.target.tagName !== 'INPUT') return;
  const raw = ['rawdata', 'canid', 'pgn'].includes(e.target.id);
  if (raw && ['ArrowUp', 'ArrowDown'].includes(e.key)) {
    e.preventDefault();
    recall(e.key === 'ArrowUp' ? 1 : -1);
  }
  if (e.key === 'Enter') {
    e.preventDefault();
    if (e.repeat && !(raw && e.shiftKey)) return;
    attempt(() => (tab === 'tester' ? timer(true) : send(e.shiftKey)));
  }
});
const dest = (e) => e.target.closest('[data-id]');
r.addEventListener('dragstart', (e) => {
  drag = dest(e)?.dataset.id || '';
  if (!node(drag)?.parent) {
    e.preventDefault();
    return;
  }
  e.dataTransfer.setData('text/plain', drag);
  e.dataTransfer.effectAllowed = 'move';
});
r.addEventListener('dragover', (e) => {
  const b = dest(e);
  if (b && node(drag) && validParent(node(drag), node(b.dataset.id))) {
    e.preventDefault();
    b.classList.add('drop');
    e.dataTransfer.dropEffect = 'move';
  }
});
r.addEventListener('dragleave', (e) => dest(e)?.classList.remove('drop'));
r.addEventListener('dragend', () => {
  drag = '';
  r.querySelectorAll('.drop').forEach((b) => b.classList.remove('drop'));
});
r.addEventListener('drop', (e) => {
  e.preventDefault();
  const target = node(dest(e)?.dataset.id),
    layer = node(drag);
  if (!layer || !validParent(layer, target)) return;
  attempt(() => editLayer(layer.id, { parent: target.id }));
  drag = '';
});
el('logo').innerHTML = icons.icon;
rpc('check_update').then(showUpdate).catch(() => {});
q('import').title = providers.map((p) => p.name).join(', ');
q('exports').insertAdjacentHTML('afterend', providers.map((p) =>
  act('export_capture', esc(p.name) + ' (.' + p.extensions[0] + ')', 'plain',
    'data-extension="' + p.extensions[0] + '" title="' + (p.extensions[0] === 'pcap'
      ? 'One SocketCAN bus. Direction is unavailable in PCAP.'
      : p.extensions[0] === 'csv' ? 'Classic CAN data frames only' : 'All CAN buses') + '"')
).join(''));
attempt(async () => {
  showIpc(await rpc('ipc_status'));
  await Promise.all(protocols.map(async (protocol) => {
    catalogs[protocol] = await rpc('editor_catalog', { protocol });
  }));
  await sync();
});
