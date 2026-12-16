'use strict';
const el = (id) => document.getElementById(id);
const grid = el('grid'), body = el('rows');
const hex = Array.from({length: 256}, (_, n) => n.toString(16).toUpperCase().padStart(2, '0'));
// Apply numerical settings on commit so editing a timeout can't expire rows mid-entry.
const ms = (id) => Number(el(id).defaultValue);
let height = 28, busy = false, timer, sequence = 0;
const pending = [];

for (const slot of document.querySelectorAll('[data-icon]')) slot.innerHTML = icons[slot.dataset.icon];
function closeMenus(inside) {
  for (const menu of document.querySelectorAll('details[open]')) {
    if (!menu.contains(inside)) menu.open = false;
  }
}
document.addEventListener('pointerdown', (e) => closeMenus(e.target));
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closeMenus(null);
});
function showError(message) {
  el('error').textContent = message;
}
function stamp(us) {
  const seconds = Math.floor(us / 1000000);
  const two = (n) => String(n).padStart(2, '0');
  return two(Math.floor(seconds / 3600) % 24) + ':' + two(Math.floor(seconds / 60) % 60) + ':' +
    two(seconds % 60) + '.' + String(us % 1000000).padStart(6, '0');
}
function write(node, value) {
  if (node.textContent !== value) node.textContent = value;
}
function makeRow() {
  const line = document.createElement('div');
  line.className = 'line';
  line.setAttribute('role', 'row');
  line.innerHTML = '<div class="metadata">' + '<span role="cell"></span>'.repeat(5) +
    '</div><div class="payload" role="cell"></div>';
  body.appendChild(line);
  return line;
}
function paintByte(cell, sample, index, bits, delta, mute) {
  const [value, mask, recent, direction] = sample;
  const key = [value, mask, recent, direction, bits, delta, mute].join();
  if (cell.signature === key) return;
  cell.signature = key;
  cell.title = 'Byte ' + index + ' · Mask 0x' + hex[mask];
  const tone = delta ? (direction > 0 ? 'up' : direction < 0 ? 'down' : 'quiet') : (mute && mask ? 'quiet' : '');
  let html = '<span class="hex ' + tone + '">' + hex[value] + '</span>';
  if (bits) {
    html += '<span class="bits">';
    for (let bit = 7; bit >= 0; bit--) {
      const flag = 1 << bit, set = value & flag;
      const color = delta ? (recent & flag ? (set ? 'up' : 'down') : 'quiet') : (mute && (mask & flag) ? 'quiet' : '');
      html += '<i class="' + (set ? 'on ' : '') + color + '" title="Byte ' + index + ' · Bit ' + bit +
        ' = ' + (set ? 1 : 0) + (mask & flag ? ' · Masked' : '') + '"></i>';
    }
    html += '</span>';
  }
  cell.innerHTML = html;
}
function draw(page) {
  const bits = el('bits').checked, delta = el('mode').value === 'Delta', mute = el('mute').checked;
  body.style.height = page.total * height + 'px';
  body.style.paddingTop = page.start * height + 'px';
  while (body.childElementCount > page.rows.length) body.lastChild.remove();
  page.rows.forEach((row, i) => {
    const line = body.children[i] || makeRow();
    const [id, time, dir, interval, count] = line.firstChild.children;
    write(id, row.id);
    write(time, stamp(row.time));
    write(dir, row.dir);
    dir.className = row.dir.toLowerCase();
    write(interval, row.interval == null ? '—' : (row.interval / 1000).toFixed(3));
    write(count, String(row.count));
    const data = line.lastChild;
    while (data.childElementCount > row.bytes.length) data.lastChild.remove();
    row.bytes.forEach((sample, j) => {
      const cell = data.children[j] || data.appendChild(document.createElement('span'));
      cell.className = 'byte';
      paintByte(cell, sample, j, bits, delta, mute);
    });
  });
  const playing = !page.paused, learning = page.remaining > 0;
  const toggle = el('toggle');
  if (toggle.disabled || toggle.dataset.paused !== String(page.paused)) {
    toggle.disabled = false;
    toggle.dataset.paused = String(page.paused);
    toggle.innerHTML = playing ? icons.pause + 'Pause' : icons.play + 'Play';
  }
  write(el('name'), page.name);
  write(el('count'), page.total + (page.total === 1 ? ' ID' : ' IDs'));
  write(el('status'), page.paused ? 'Paused' : page.recovering ? 'Recovering' :
    page.connected ? 'Live · All CAN IDs' : 'Disconnected');
  write(el('display'), el('mode').value + (bits ? ' · Bits 7–0' : '') +
    (el('expire').checked ? ' · Expires after ' + ms('timeout') + ' ms' : ''));
  write(el('empty'), page.total ? '' : !page.connected ? 'Connect this interface in Commtool' :
    playing ? 'Waiting for CAN frames' : 'Paused');
  write(el('learning'), learning ? (playing ? 'Recording ' : 'Paused ') + (page.remaining / 1000).toFixed(1) + ' s' : '');
  write(el('learn'), learning ? 'Stop recording' : 'Record changes');
  el('learn').disabled = page.paused && !learning;
  el('duration').disabled = el('granularity').disabled = learning;
}
function refresh(action) {
  if (action) pending.push(action);
  if (busy) return;
  clearTimeout(timer);
  busy = true;
  window.ipc.postMessage(JSON.stringify({
    method: 'monitor_update', id: ++sequence,
    args: {
      layer, action: pending.shift() || '',
      keep_ms: ms('keep'), duration_ms: ms('duration'), granularity: el('granularity').value,
      hide: el('hide').checked, expiration_ms: el('expire').checked ? ms('timeout') : 0,
      start: Math.max(0, Math.floor(grid.scrollTop / height) - 5),
      limit: Math.ceil(grid.clientHeight / height) + 10,
    },
  }));
}
window.reply = ({error, value}) => {
  busy = false;
  if (error) showError(error);
  else draw(value);
  if (pending.length) refresh();
  else timer = setTimeout(refresh, value?.paused ? 250 : 60);
};
el('toggle').onclick = () => refresh(el('toggle').dataset.paused === 'true' ? 'play' : 'pause');
el('clear').onclick = () => refresh('clear');
el('learn').onclick = () => {
  if (!el('duration').disabled && !el('duration').reportValidity()) return;
  refresh(el('duration').disabled ? 'stop' : 'learn');
};
document.addEventListener('change', (e) => {
  if (e.target.type === 'number') {
    if (e.target.value && e.target.validity.valid) e.target.defaultValue = e.target.value;
    else e.target.value = e.target.defaultValue;
  }
  if (e.target === el('bits')) {
    const index = grid.scrollTop / height;
    const total = parseFloat(body.style.height || 0) / height;
    height = e.target.checked ? 43 : 28;
    el('ctdesk').classList.toggle('show-bits', e.target.checked);
    body.style.height = total * height + 'px';
    grid.scrollTop = index * height;
  }
  el('timeout').disabled = !el('expire').checked;
  refresh();
});
grid.addEventListener('scroll', () => refresh());
window.addEventListener('resize', () => refresh());
refresh();
