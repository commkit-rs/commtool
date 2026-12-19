// Display filters belong to a particular log view, never to the CAN subscription.
const viewFilter = (() => {
  const bar = q('viewfilter'), panel = q('quick');
  bar.innerHTML = '<div class="vf-line">' +
    '<div class="vf-input"><label for="vf-query">Filter view</label>' +
    '<input id="vf-query" type="text" autocomplete="off" spellcheck="false" role="combobox" ' +
    'aria-autocomplete="list" aria-controls="vf-popup" aria-expanded="false">' +
    '<button id="vf-clear" class="plain" title="Clear display filter" aria-label="Clear display filter">×</button></div>' +
    '<button id="vf-toggle" title="Choose values from the full log (Ctrl+Shift+F)" aria-controls="ctquick">Quick Filter</button>' +
    '<button id="vf-bypass" title="Toggle full log (Alt+B)">Show all</button>' +
    '<button id="vf-saved" title="Saved and recent filters">Saved</button>' +
    '<button id="vf-help" aria-label="Filter syntax" title="Filter syntax">?</button></div>' +
    '<div id="vf-warning" class="small err" role="status" hidden></div>';
  panel.innerHTML = '<div class="vf-line"><select id="vf-field" aria-label="Quick Filter field"></select>' +
    '<button id="vf-done" class="plain" aria-label="Close Quick Filter">×</button></div>' +
    '<div class="vf-line"><button id="vf-include">Include</button><button id="vf-exclude">Exclude</button></div>' +
    '<input id="vf-search" type="search" aria-label="Search values" placeholder="Search values and names…" autocomplete="off">' +
    '<div class="vf-line vf-actions"><button id="vf-all">Select all</button><button id="vf-none">Clear</button>' +
    '<button id="vf-invert">Invert</button><button id="vf-sort" title="Change sort order">Count ↓</button></div>' +
    '<div id="vf-list"></div><div class="vf-line"><span id="vf-selected" class="grow small"></span>' +
    '<button id="vf-reset">Reset</button><button id="vf-apply" class="accent">Done</button></div>';
  const ui = id => el('vf-' + id), input = ui('query'), search = ui('search'), field = ui('field'), list = ui('list');
  const pop = document.createElement('div');
  pop.id = 'vf-popup';
  pop.hidden = true;
  r.append(pop);

  const layers = new Map(), max = Number.MAX_SAFE_INTEGER;
  let current, fields = {}, types = [], choices = [], byCount = true;
  let delay, session = 0, suggestion = 0, index = 0, picks = [], jump, original, near, neighbors = [];
  let cache = new Map(), latestSeq = 0, lostCount = 0, nextRefresh = 0, selectedIDs = new Set(), excluded = false, base = '';
  const common = { dir: 'Direction', len: 'Payload length', data: 'Payload pattern', time: 'Time (µs)', seq: 'Sequence' };
  const can = { id: 'CAN ID', format: 'Standard / extended', fd: 'CAN FD', brs: 'Bit rate switch', rtr: 'Remote frame' };
  const j1939 = { pgn: 'PGN', sa: 'Source address', da: 'Destination address', prio: 'Frame priority' };
  const diagnostic = { sid: 'SID (wire)', service: 'Service', nrc: 'Negative response code' };
  const numeric = ['len', 'time', 'seq'];
  const supports = k => Object.hasOwn(fields, k);
  const query = () => current && !current.bypass ? current.expr : null;
  const args = () => ({ revision, layers: sources(), filter: query(), near });
  const isQuick = k => supports(k) && !numeric.includes(k) && k !== 'data';
  const primary = () => Object.keys(fields).find(isQuick);
  const fmt = n => n.toLocaleString();
  const hex = (s, width) => s.toUpperCase().padStart(width, '0');

  // Parse once per edit. Rust evaluates this small predicate tree over retained events.
  function value(key, raw) {
    if (key === 'layer') return raw;
    let s = raw.toUpperCase().replace(/^0X/, '');
    if (key === 'prio') {
      if (!/^[0-7]$/.test(s)) throw Error('Priority must be 0–7.');
      return s;
    }
    if (key === 'pgn' && /^#\d+$/.test(s)) s = Number(s.slice(1)).toString(16).toUpperCase();
    if (['fd', 'rtr', 'brs'].includes(key)) {
      if (s === '1') return 'TRUE';
      if (s === '0') return 'FALSE';
      if (!['TRUE', 'FALSE'].includes(s)) throw Error('Use true or false.');
    }
    if (key === 'dir' && !['RX', 'TX', 'ERR', 'INFO'].includes(s)) throw Error('Choose RX, TX, ERR or INFO.');
    if (key === 'format' && !['STD', 'EXT'].includes(s)) throw Error('Choose STD or EXT.');
    if (key === 'pgn' && !/^[A-F0-9]+$/.test(s)) {
      if (!s || !/^[A-Z0-9_.?*-]+$/.test(s)) throw Error('Use a hex PGN, #decimal or an acronym.');
      return s;
    }
    if (['dir', 'format', 'fd', 'rtr', 'brs'].includes(key)) return s;
    const width = key === 'id' ? 8 : key === 'pgn' ? 6 : 2;
    if (!s || s.length > width || /[^0-9A-F*?]/.test(s)) throw Error('Expected a hex value for ' + key + '.');
    if (/[*?]/.test(s)) return s;
    if (key === 'id') {
      if (parseInt(s, 16) > 0x1fffffff) throw Error('CAN ID out of range.');
      return hex(s, s.length > 3 || parseInt(s, 16) > 0x7ff ? 8 : 3);
    }
    if (key === 'pgn') return hex(parseInt(s, 16).toString(16), 4);
    return hex(s, 2);
  }
  function condition(token) {
    let m = token.match(/^([a-z]+(?:\[\d+\])?)(!=|==|>=|<=|:|=|>|<)(.*)$/i);
    if (!m) {
      const k = primary();
      if (!k || k === 'dir' || k === 'layer' || !/^[\w*?.-]+$/.test(token)) throw Error('Choose a field and enter a value.');
      m = ['', k, ':', token];
    }
    let [, key, op, raw] = m;
    key = key.toLowerCase();
    const byteAt = key.match(/^data\[(\d+)\]$/);
    if (!byteAt && !supports(key)) throw Error('Field “' + key + '” is unavailable in this view.');
    if (!raw || raw.endsWith(',')) throw Error('Choose a value for ' + key + '.');
    if (raw.includes('"') && !/^"[^"]+"$/.test(raw)) throw Error('Complete the quoted value.');
    raw = raw.replaceAll('"', '');
    const invert = term => op === '!=' ? { not: term } : term;
    if (numeric.includes(key) || byteAt) {
      const parts = raw.split('..');
      const numbers = parts.map(s => {
        const ok = byteAt ? /^(0x)?[0-9a-f]{1,2}$/i.test(s) : /^\d+$/.test(s);
        const n = parseInt(s, byteAt ? 16 : 10);
        if (!ok || !Number.isSafeInteger(n) || n >= max) throw Error(byteAt ? 'Use a hex byte.' : 'Use decimal numbers.');
        return n;
      });
      let [lo, hi = lo] = numbers;
      if (lo > hi || parts.length > 2 || (parts.length === 2 && op !== ':')) throw Error('Use an ascending range such as len:1..8.');
      if (op.startsWith('>')) { if (op === '>') lo++; hi = max; }
      if (op.startsWith('<')) { if (op === '<') hi--; lo = 0; }
      if (hi < lo) throw Error('Range is empty.');
      if (byteAt && +byteAt[1] > 1048576) throw Error('Byte index out of range.');
      return invert({ range: { field: byteAt ? 'byte' : key, index: byteAt ? +byteAt[1] : null, lo, hi } });
    }
    if (![':', '=', '==', '!='].includes(op)) throw Error('Use : or != for ' + key + '.');
    if (key === 'data') {
      const pattern = clean(raw);
      if (!/^(?:[\dA-F?]{2})+$/.test(pattern)) throw Error('Enter complete byte pairs, using ?? for any byte.');
      return invert({ data: pattern.match(/../g).join(' ') });
    }
    const values = [], patterns = [];
    for (const part of raw.split(',')) {
      if (!part) throw Error('Missing list value.');
      const v = value(key, part);
      if (/[*?]/.test(v)) patterns.push(v);
      else values.push(v);
    }
    return invert({ text: { field: key, values, patterns } });
  }
  function parse(text) {
    const tokens = text.match(/(?:[^"()\s|!]|!=|"[^"]*"?)+|[()|!]/g) || [];
    if (!tokens.length) return null;
    if (tokens.length > 128) throw Error('Use comma lists to group values.');
    let i = 0;
    function atom(depth) {
      if (depth > 18) throw Error('Too many nested conditions.');
      const t = tokens[i++];
      if (!t || t === ')' || t === '|') throw Error('Add a condition.');
      if (t === '!') return { not: atom(depth + 1) };
      if (t !== '(') return condition(t);
      const group = or(depth + 1);
      if (tokens[i++] !== ')') throw Error('Close the group with ).');
      return group;
    }
    function and(depth) {
      const a = [atom(depth)];
      while (i < tokens.length && ![')', '|'].includes(tokens[i])) a.push(atom(depth));
      return a.length === 1 ? a[0] : { and: a };
    }
    function or(depth) {
      const a = [and(depth)];
      while (tokens[i] === '|') { i++; a.push(and(depth)); }
      return a.length === 1 ? a[0] : { or: a };
    }
    const expr = or(0);
    if (i !== tokens.length) throw Error('Unexpected closing parenthesis.');
    return expr;
  }

  function hide() {
    suggestion++;
    pop.hidden = true;
    picks = [];
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
  }
  function show(at, title, items, autocomplete = false) {
    hide();
    if (!items.length) return;
    picks = items;
    index = 0;
    pop.setAttribute('role', autocomplete ? 'listbox' : 'menu');
    pop.innerHTML = '<div class="vf-title small">' + esc(title) + '</div>' +
      items.map(([a, b, , count], i) =>
        '<button type="button" class="plain" role="' + (autocomplete ? 'option' : 'menuitem') +
        '" id="vf-item-' + i + '" data-pick="' + i + '"><code>' + esc(a) + '</code><span>' +
        esc(b) + '</span><small>' + esc(count) + '</small></button>').join('') +
      (autocomplete ? '<div class="vf-title small">↑ ↓ move · Tab complete · Enter apply · Esc close</div>' : '');
    pop.hidden = false;
    const bounds = r.getBoundingClientRect();
    pop.style.left = Math.max(2, Math.min(at.left - bounds.left, r.clientWidth - pop.offsetWidth - 5)) + 'px';
    pop.style.top = Math.max(2, Math.min(at.bottom - bounds.top + 3, r.clientHeight - pop.offsetHeight - 5)) + 'px';
    pop.scrollTop = 0;
    if (autocomplete) { input.setAttribute('aria-expanded', 'true'); highlight(0); }
  }
  function highlight(i) {
    index = (i + picks.length) % picks.length;
    for (const b of pop.querySelectorAll('button')) b.classList.toggle('vf-on', +b.dataset.pick === index);
    input.setAttribute('aria-activedescendant', 'vf-item-' + index);
    el('vf-item-' + index).scrollIntoView({ block: 'nearest' });
  }
  function choose(i) {
    const fn = picks[i]?.[2];
    hide();
    fn?.();
  }
  pop.onmousedown = e => e.preventDefault();
  pop.onclick = e => {
    const b = e.target.closest('[data-pick]');
    if (b) choose(+b.dataset.pick);
  };
  document.addEventListener('pointerdown', e => { if (!pop.contains(e.target) && e.target !== input) hide(); });
  window.addEventListener('resize', hide);

  function label(k, v, groups) {
    if (k === 'layer') return sourceName(node(v)) || v;
    if (k === 'pgn') return groups.get(v) || '';
    if (k === 'sid' && v === '7F') return 'Negative response';
    if (['sid', 'service', 'mode', 'nrc'].includes(k)) {
      const positive = k === 'sid' && (parseInt(v, 16) & 64);
      const sid = positive ? byte(parseInt(v, 16) - 64) : v;
      const names = types.filter(t => k === 'mode' ? t === 'OBD-II' : ['UDS', 'KWP2000', 'OBD-II'].includes(t)).map(t =>
        k === 'nrc' ? (t === 'KWP2000' ? kwpNrcNames : nrcNames)[parseInt(v, 16)] :
          catalogs[t]?.find(s => s.sid === sid)?.name);
      return (positive ? 'Positive · ' : '') + [...new Set(names.filter(Boolean))].join(' / ');
    }
    return '';
  }
  function values(k, refresh = false) {
    const cached = cache.get(k);
    if (cached && (!refresh || cached.loading || (cached.latest >= latestSeq && cached.lost === lostCount))) return cached.promise;
    const entry = { loading: true };
    const map = cache;
    entry.promise = Promise.all([rpc('view_values', { ...args(), field: k }), k === 'pgn' ? pgnNames() : null])
      .then(([data, groups]) => {
        entry.latest = data.latest;
        entry.lost = data.lost;
        entry.loading = false;
        if (cache !== map) return [];
        return Object.entries(data.counts).map(([v, n]) => ({ v, n, name: label(k, v, groups) }))
          .sort((a, b) => b.n - a.n || a.v.localeCompare(b.v));
      }).catch(e => { map.delete(k); throw e; });
    map.set(k, entry);
    return entry.promise;
  }
  function suggest() {
    hide();
    const token = suggestion;
    const a = input.selectionStart, b = input.selectionEnd;
    const left = input.value.slice(0, a).match(/[^()\s|!]*$/)[0];
    const right = input.value.slice(b).match(/^[^()\s|!]*/)[0];
    const start = a === b ? a - left.length : a, end = a === b ? b + right.length : b;
    const text = a === b ? left : '';
    const insert = s => {
      const more = s.endsWith(':');
      input.setRangeText(s + (more || input.value[end] === ' ' ? '' : ' '), start, end, 'end');
      input.focus();
      edit();
      if (more) suggest();
    };
    const display = (title, items) => {
      if (token === suggestion && items.length && document.activeElement === input)
        show(input.getBoundingClientRect(), title, items.slice(0, 8), true);
    };
    const [key, val] = text.split(':'), k = key.toLowerCase();
    if (val === undefined) {
      const items = Object.entries(fields).filter(([key, title]) => (key + ' ' + title).toLowerCase().includes(k))
        .map(([key, title]) => [key + ':', title, () => insert(key + ':')]);
      if (items.length || !k) { display('Fields in this view', items); return; }
    }
    if (k === 'data' && val === '') {
      display('Payload', [['"FF ?? 00"', 'Pattern anywhere', () => insert('data:"FF ?? 00"')],
        ['data[0]:FF', 'First byte', () => insert('data[0]:FF')]]);
      return;
    }
    const name = val === undefined ? primary() : k;
    if (!isQuick(name)) return;
    const terms = (val ?? key).split(','), fragment = terms.pop().toLowerCase();
    const prior = terms.length ? terms.join(',') + ',' : '';
    attempt(async () => {
      const options = await values(name, true);
      const items = [];
      for (const { v, n, name: title } of options) {
        if (!matchesSearch(v, title, fragment) || terms.includes(v)) continue;
        items.push([v, title || fields[name], () => insert(name + ':' + prior + v), fmt(n)]);
        if (items.length === 8) break;
      }
      display(fields[name] + ' · in full view', items);
    });
  }
  function matchesSearch(v, title, s) {
    return !s || (v + ' ' + title).toLowerCase().includes(s.replace(/[*?]/g, '').replace(/^0x/, ''));
  }
  function remember() {
    if (current?.text) current.recent = [current.text, ...current.recent.filter(s => s !== current.text)].slice(0, 8);
  }
  function redraw(target) {
    generation++;
    inspection = pressedPointer = expanded = null;
    neighbors = [];
    jump = target;
    if (target) following = false;
    else if (!following) box.scrollTop = 0;
    requestPage();
  }
  function buttons() {
    ui('clear').hidden = !input.value;
    ui('bypass').disabled = !current?.expr;
    ui('bypass').textContent = current?.bypass ? 'Resume' : 'Show all';
    ui('bypass').setAttribute('aria-pressed', !!current?.bypass);
    bar.classList.toggle('vf-off', !!current?.bypass);
    ui('toggle').setAttribute('aria-pressed', !panel.hidden);
    ui('toggle').disabled = !ui('warning').hidden && panel.hidden;
    ui('reset').disabled = input.value === original;
  }
  function commitText(fromPicker = false) {
    clearTimeout(delay);
    const text = input.value.trim();
    let expr;
    try { expr = parse(text); }
    catch (e) {
      ui('warning').textContent = e.message + ' Keeping the last valid view.';
      ui('warning').hidden = false;
      input.setAttribute('aria-invalid', 'true');
      buttons();
      return false;
    }
    ui('warning').hidden = true;
    input.removeAttribute('aria-invalid');
    const changed = current.text !== text || current.bypass || near;
    Object.assign(current, { text, expr, bypass: false });
    near = undefined;
    buttons();
    if (changed) redraw();
    if (!fromPicker && !panel.hidden) readIDs();
    return true;
  }
  function edit() {
    clearTimeout(delay);
    delay = setTimeout(() => commitText(), 125);
    ui('clear').hidden = !input.value;
  }
  function applyText(text) {
    hide();
    input.value = text;
    if (commitText()) remember();
  }
  function toggle(seq) {
    if (!current?.expr) return;
    hide();
    const first = rows[firstVisible() - start]?.seq;
    current.bypass = !current.bypass;
    near = undefined;
    buttons();
    redraw(seq || (!following && first));
  }
  function render() {
    hide();
    clearTimeout(delay);
    session++;
    cache = new Map();
    jump = near = undefined;
    neighbors = [];
    panel.hidden = true;
    const n = selected();
    bar.hidden = !n.id || n.type === 'Terminal';
    current = undefined;
    if (bar.hidden) return;
    const nodes = viewNodes(n);
    types = [...new Set(nodes.map(x => x.type))];
    const hasDiag = types.some(t => ['UDS', 'OBD-II', 'KWP2000'].includes(t));
    fields = {
      ...(types.includes('CAN') ? can : {}),
      ...(nodes.some(isJ1939) ? j1939 : {}),
      ...(hasDiag ? diagnostic : {}),
      ...(types.includes('OBD-II') ? { mode: 'OBD-II mode' } : {}),
      ...(n.sources ? { layer: 'Layer' } : {}), ...common,
    };
    const key = selection + ':' + types.slice().sort().join(',');
    if (!layers.has(key)) layers.set(key, { text: '', expr: null, bypass: false, recent: [], saved: [] });
    current = layers.get(key);
    input.value = current.text;
    input.placeholder = 'Ctrl+F · ' + Object.keys(fields).slice(0, 3).join(', ') + ', data…';
    ui('warning').hidden = true;
    input.removeAttribute('aria-invalid');
    const obdOnly = supports('mode') && !types.some(t => ['UDS', 'KWP2000'].includes(t));
    field.innerHTML = Object.keys(fields)
      .filter(k => isQuick(k) && !(obdOnly && k === 'service'))
      .map(k => opt(k, fields[k], current.field || primary())).join('');
    buttons();
  }

  // Edit just one top-level list. Keep other terms intact and group a
  // compound OR before combining it with a new checkbox selection.
  function readIDs() {
    const k = field.value;
    selectedIDs = new Set();
    excluded = false;
    base = current.text;
    const tokens = [...base.matchAll(/(?:[^"()\s|]|"[^"]*")+|[()|]/g)];
    const exact = s => s.replace(/^!/, '').toLowerCase().startsWith(k + ':') && !/[*?"]/.test(s);
    const ids = s => s.slice(s.indexOf(':') + 1).split(',').map(v => value(k, v));
    const terms = tokens.map(m => m[0]);
    let depth = 0, topOr = false, picked;
    for (const token of tokens) {
      const t = token[0];
      if (t === '(') depth++;
      else if (t === ')') depth--;
      else if (!depth && t === '|') topOr = true;
      else if (!depth && exact(t) && !picked) picked = token;
    }
    if (terms.length && terms.every(t => t.startsWith('!') && exact(t))) {
      excluded = true;
      selectedIDs = new Set(terms.flatMap(ids));
      base = '';
    } else if (topOr && terms.every((t, i) => i % 2 ? t === '|' : !t.startsWith('!') && exact(t))) {
      selectedIDs = new Set(terms.filter(t => t !== '|').flatMap(ids));
      base = '';
    } else if (topOr) base = '(' + base + ')';
    else if (picked) {
      excluded = picked[0].startsWith('!');
      selectedIDs = new Set(ids(picked[0]));
      base = [base.slice(0, picked.index).trim(), base.slice(picked.index + picked[0].length).trim()].filter(Boolean).join(' ');
    }
    if (k === 'pgn' && selectedIDs.size) {
      for (const { v, name } of choices) {
        const acronym = name.split(' · ')[0].toUpperCase();
        if (selectedIDs.delete(acronym)) selectedIDs.add(v);
      }
    }
    paint();
  }
  function writeIDs() {
    const clause = selectedIDs.size ? (excluded ? '!' : '') + field.value + ':' + [...selectedIDs].sort().join(',') : '';
    input.value = [clause, base].filter(Boolean).join(' ');
    commitText(true);
    paint();
  }
  let listed = [];
  function paint() {
    const term = search.value.trim().toLowerCase();
    listed = choices.filter(x => matchesSearch(x.v, x.name, term));
    if (!byCount) listed.sort((a, b) => a.v.localeCompare(b.v));
    ui('include').setAttribute('aria-pressed', !excluded);
    ui('exclude').setAttribute('aria-pressed', excluded);
    panel.classList.toggle('vf-excluding', excluded);
    ui('sort').textContent = byCount ? 'Count ↓' : 'Value ↑';
    ui('selected').textContent = (selectedIDs.size ? fmt(selectedIDs.size) + (excluded ? ' excluded' : ' included') : 'No restriction') +
      ' · ' + fmt(listed.length) + ' listed';
    ui('all').textContent = term ? 'Select listed' : 'Select all';
    ui('none').title = term ? 'Clear listed values' : 'Clear this field';
    paintList();
  }
  function paintList() {
    const y = Math.min(list.scrollTop, Math.max(0, listed.length * 29 - list.clientHeight));
    const first = Math.max(0, Math.floor(y / 29) - 5);
    const last = Math.min(listed.length, first + Math.ceil(list.clientHeight / 29) + 12);
    const space = n => '<div style="height:' + (n * 29) + 'px"></div>';
    const focused = list.contains(document.activeElement) ? document.activeElement.value : null;
    list.innerHTML = listed.length ? space(first) + listed.slice(first, last).map(({ v, name, n }) =>
      '<label title="' + esc(v + ' ' + name) + '"><input type="checkbox" value="' + esc(v) + '"' +
      (selectedIDs.has(v) ? ' checked' : '') + '><code>' + esc(v) + '</code><span>' + esc(name) +
      '</span><small>' + fmt(n) + '</small></label>').join('') + space(listed.length - last) :
      '<div class="vf-title small">No matching values in this view.</div>';
    if (focused !== null) [...list.querySelectorAll('input')].find(i => i.value === focused)?.focus({ preventScroll: true });
  }
  async function loadChoices() {
    const s = session, k = field.value;
    const data = await values(k, true);
    if (s !== session || field.value !== k || panel.hidden) return;
    choices = data;
    if (k === 'pgn') readIDs();
    else paint();
  }
  function openQuick() {
    hide();
    if (!panel.hidden) { closeQuick(); return; }
    if (!commitText()) return;
    original = current.text;
    panel.hidden = false;
    choices = [];
    search.value = '';
    readIDs();
    buttons();
    search.focus();
    attempt(loadChoices);
  }
  function closeQuick() {
    panel.hidden = true;
    remember();
    buttons();
    box.focus({ preventScroll: true });
  }
  field.onchange = () => {
    current.field = field.value;
    choices = [];
    search.value = '';
    readIDs();
    attempt(loadChoices);
  };
  list.onscroll = paintList;
  list.onchange = e => {
    const item = e.target;
    if (item.checked) selectedIDs.add(item.value);
    else selectedIDs.delete(item.value);
    writeIDs();
  };
  search.oninput = () => { list.scrollTop = 0; paint(); };
  ui('include').onclick = () => { excluded = false; writeIDs(); };
  ui('exclude').onclick = () => { excluded = true; writeIDs(); };
  for (const op of ['all', 'none', 'invert']) ui(op).onclick = () => {
    if (op === 'none' && !search.value.trim()) selectedIDs.clear();
    else for (const { v } of listed) {
      if (op === 'all' || (op === 'invert' && !selectedIDs.has(v))) selectedIDs.add(v);
      else selectedIDs.delete(v);
    }
    writeIDs();
  };
  ui('sort').onclick = () => { byCount = !byCount; list.scrollTop = 0; paint(); };
  ui('done').onclick = ui('apply').onclick = closeQuick;
  ui('reset').onclick = () => applyText(original);
  ui('clear').onclick = () => { applyText(''); input.focus(); };
  ui('bypass').onclick = () => toggle();
  ui('toggle').onclick = openQuick;

  function savedMenu() {
    const saved = current.saved;
    const pinned = saved.includes(current.text);
    const items = [];
    if (current.text) items.push([pinned ? 'Unsave' : 'Save current', current.text, () => {
      current.saved = pinned ? saved.filter(s => s !== current.text) : [current.text, ...saved];
    }]);
    for (const text of saved) items.push(['Saved', text, () => applyText(text)]);
    for (const text of current.recent) if (!saved.includes(text)) items.push(['Recent', text, () => applyText(text)]);
    if (!items.length) items.push(['No filters yet', 'Enter an expression to save it', () => input.focus()]);
    show(ui('saved').getBoundingClientRect(), 'This view · current session', items);
  }
  ui('saved').onclick = savedMenu;
  ui('help').onclick = () => {
    const examples = [
      ...(supports('id') ? [['id:100,200', 'Either CAN ID'], ['!id:18FE*', 'Exclude matching IDs'], ['fd:true', 'CAN FD frames']] : []),
      ...(supports('pgn') ? [['pgn:EEC1', 'Acronym or hex PGN'], ['pgn:#61444', 'Decimal PGN'], ['sa:00', 'Source from backing frame']] : []),
      ...(supports('sid') ? [['sid:22,62', 'First byte on the wire'], ['service:22', 'Request and replies, including negatives'], ['nrc:78', 'Response pending']] : []),
      ...(supports('mode') ? [['mode:01', 'OBD-II mode and its replies']] : []),
      ['dir:RX len:1..8', 'Spaces mean AND · length in bytes'],
      ['(dir:TX | dir:RX) !len:0', 'Use | for OR and ! to exclude'],
      ['data:"FF ?? 00"', 'Anywhere in payload · ?? any byte'],
      ['data[0]>=80', 'Zero-based index · hex bytes'],
      ['time:1000..2000', 'Timestamp in microseconds'],
      ['seq:1..100', 'Original trace sequence'],
    ];
    show(ui('help').getBoundingClientRect(), 'Click to try · right-click a cell for more actions',
      examples.map(([text, label]) => [text, label, () => applyText(text)]));
  };

  function cell(e) {
    const row = e.target.closest('[data-row]'), cell = e.target.closest('td');
    if (!row || !cell || !current) return;
    const event = rows.find(x => x.seq === +row.dataset.row);
    if (!event) return;
    const n = selected(), source = node(event.id);
    const k = visibleColumns(n, columnLabels(n))[cell.cellIndex - 1];
    const term = { time: 'time:' + event.time, dir: 'dir:' + event.dir, layer: 'layer:' + event.id, bytes: 'len:' + len(event.data) };
    if (event.data && event.data.length < 384) term.hex = term.ascii = 'data:"' + event.data + '"';
    if (event.pgn) term.service = term.id = 'pgn:' + event.pgn;
    else if (event.can) term.id = 'id:' + event.can;
    else if (isDiagnostic(source) && !isJ1939(source) && event.data) {
      const sid = event.data.slice(0, 2);
      const service = sid === '7F' ? event.data.slice(3, 5) : byte(parseInt(sid, 16) & ~64);
      term.id = n.type === 'OBD-II' && event.decoded?.mode ? 'mode:' + event.decoded.mode : 'sid:' + sid;
      if (service) term.service = 'service:' + service;
    }
    const text = term[k] || 'seq:' + event.seq;
    const prev = current.text.includes('|') ? '(' + current.text + ')' : current.text;
    const add = part => applyText([prev, part].filter(Boolean).join(' '));
    const items = [
      ['Only', text, () => applyText(text)],
      ['Include', text, () => add(text)],
      ['Exclude', '!' + text, () => add('!' + text)],
    ];
    if (current.expr) items.push(['Or match', text, () => applyText(current.text + ' | ' + text)]);
    if (query()) items.push([near ? 'Hide nearby' : 'Show nearby', '±3 rows in this view', () => {
      near = near ? undefined : event.seq;
      redraw(event.seq);
    }]);
    if (current.expr) items.push([current.bypass ? 'Resume filter' : 'Show in full log', 'Alt+B', () => toggle(event.seq)]);
    e.preventDefault();
    show({ left: e.clientX, bottom: e.clientY }, 'Filter log view · #' + event.seq, items);
  }
  box.addEventListener('contextmenu', cell);
  box.addEventListener('click', e => { if (e.altKey && !e.target.closest('.gutter')) cell(e); });
  input.oninput = () => { edit(); suggest(); };
  input.onclick = suggest;
  function keydown(e) {
    if (!current || modal) return false;
    const key = e.key.toLowerCase(), ctrl = e.ctrlKey || e.metaKey;
    const focus = e.target === input, inside = panel.contains(e.target) || bar.contains(e.target) || pop.contains(e.target);
    if (ctrl && key === 'f' || key === '/' && !e.target.closest('input,textarea,select,[contenteditable]')) {
      e.preventDefault();
      if (ctrl && e.shiftKey) openQuick();
      else { input.focus(); input.select(); suggest(); }
      return true;
    }
    if (e.altKey && key === 'b') { e.preventDefault(); toggle(); return true; }
    if (key === 'escape') {
      if (!pop.hidden) hide();
      else if (focus && input.value !== current.text) applyText(current.text);
      else if (!panel.hidden) { applyText(original); closeQuick(); }
      else if (near) { const seq = near; near = undefined; redraw(seq); }
      else if (current.bypass) toggle();
      else if (focus) box.focus();
      else return false;
      e.preventDefault();
      return true;
    }
    if (!inside) return false;
    if (focus && !pop.hidden && (key === 'arrowdown' || key === 'arrowup' || key === 'tab' && !e.shiftKey)) {
      e.preventDefault();
      if (key === 'tab') choose(index);
      else highlight(index + (key === 'arrowdown' ? 1 : -1));
    } else if (focus && key === 'enter') {
      e.preventDefault();
      hide();
      if (commitText()) { remember(); box.focus({ preventScroll: true }); }
    } else if (focus && ctrl && key === ' ') { e.preventDefault(); suggest(); }
    else if (focus && ['arrowright', 'arrowleft', 'home', 'end', 'tab'].includes(key)) hide();
    else if (e.target === search && key === 'enter') {
      e.preventDefault();
      if (listed.length === 1) { list.querySelector('input')?.click(); search.select(); }
      else closeQuick();
    }
    // Never let a filter keystroke fall through to the Send composer.
    return !(ctrl && ['s', 'o'].includes(key));
  }
  new ResizeObserver(() => { if (!panel.hidden) paintList(); }).observe(list);
  function update(view, state) {
    latestSeq = state.latest;
    lostCount = state.lost;
    if (current) {
      current.unfiltered = view.unfiltered ?? view.total;
      current.nearby = view.nearby || 0;
      if (view.neighbors) neighbors = view.neighbors;
      if (!panel.hidden && performance.now() > nextRefresh) {
        nextRefresh = performance.now() + 1000;
        const entry = cache.get(field.value);
        if (!entry || entry.latest !== latestSeq || entry.lost !== lostCount) attempt(loadChoices);
      }
    }
  }
  function count() {
    if (!query()) return selection === allTraffic.id ? '' : fmt(total) + ' in view';
    return fmt(Math.max(0, total - current.nearby)) + ' of ' + fmt(current.unfiltered ?? total) +
      (current.nearby ? ' + ' + current.nearby + ' nearby' : ' in view');
  }
  return { render, keydown, args, query, update, count,
    clear: () => layers.clear(),
    neighbor: seq => neighbors.includes(seq),
    jump: () => jump,
    consumed: () => { jump = undefined; },
  };
})();
