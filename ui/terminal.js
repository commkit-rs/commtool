const terminalView = q('terminal');
const termHistory = new Map();
let termOffset = 0, termVersion, termScreen, termRecall = 0;

function terminalFields(t = {}) {
  return '<div class="flex">' +
    field('Columns', 'termCols', t.cols ?? 80, 'grow', 'type="number" min="2" max="240"') +
    field('Rows', 'termRows', t.rows ?? 24, 'grow', 'type="number" min="2" max="100"') +
    field('Scrollback lines', 'termHistory', t.scrollback ?? 1000, 'grow', 'type="number" min="0" max="10000"') +
    '</div><div class="flex"><label class="grow">Input<select id="termMode">' +
    opt(false, 'Direct keyboard', !!t.line_mode) + opt(true, 'Line editor', !!t.line_mode) +
    '</select></label><label class="grow">Enter<select id="termEnter">' +
    ['CRLF', 'CR', 'LF'].map(k => opt(k, k, t.enter ?? 'CRLF')).join('') +
    '</select></label><label class="grow">Backspace<select id="termBack">' +
    opt(true, 'DEL (7F)', t.backspace_del ?? true) + opt(false, 'BS (08)', t.backspace_del ?? true) +
    '</select></label></div>' +
    check('termEcho', 'Local echo', t.local_echo) +
    check('termReplies', 'Answer cursor, status and device queries on live RX', t.replies);
}

function terminalOptions() {
  return {
    cols: +el('termCols').value, rows: +el('termRows').value, scrollback: +el('termHistory').value,
    line_mode: el('termMode').value === 'true', enter: el('termEnter').value,
    backspace_del: el('termBack').value === 'true', local_echo: el('termEcho').checked,
    replies: el('termReplies').checked,
  };
}

function openTerminal(n) {
  termOffset = termRecall = 0;
  termVersion = termScreen = undefined;
  terminalView.replaceChildren();
  const options = n.terminal || {};
  q('count').textContent = (options.cols ?? 80) + ' × ' + (options.rows ?? 24);
  q('send').innerHTML = '<div class="term-controls flex">' +
    (options.line_mode
      ? '<input id="termLine" class="grow" autocomplete="off" spellcheck="false" aria-label="Terminal line">' +
        act('term-send', 'Send', 'accent')
      : '<span class="grow">Direct keyboard</span>') +
    '<span class="small">' + (options.local_echo ? 'Local echo · ' : '') + (options.enter ?? 'CRLF') + '</span>' +
    '<span class="small" title="Shift+Page Up / Page Down to scroll. Shift+End to follow. Ctrl+C copies selected text or sends interrupt.">Shortcuts</span>' +
    act('term-latest', 'Latest', '', 'disabled') + '</div>';
  updateTerminalInput(n);
  if (!modal) focusTerminal();
}

function updateTerminalInput(n) {
  for (const control of q('send').querySelectorAll('#termLine,[data-do=term-send]')) control.disabled = !active(n);
}
function focusTerminal() {
  const line = el('termLine');
  (line && !line.disabled ? line : terminalView).focus({ preventScroll: true });
}
function terminalLatest() {
  termOffset = 0;
  termVersion = undefined;
  focusTerminal();
}

const termPalette = [
  '#15191f', '#e86a70', '#77bc83', '#e0b96b', '#699ceb', '#c586d0', '#65bcbc', '#d4d9e1',
  '#717984', '#ff858b', '#91df9c', '#ffda85', '#98c0ff', '#e3a2f0', '#84e0df', '#ffffff',
];
function termColor(c, fallback) {
  if (c == null) return fallback;
  if (typeof c === 'string') return c;
  if (c < 16) return termPalette[c];
  if (c >= 232) {
    const v = 8 + 10 * (c - 232);
    return 'rgb(' + [v,v,v] + ')';
  }
  const channel = n => n ? 55 + 40 * n : 0;
  return 'rgb(' + [36,6,1].map(d => channel(Math.floor((c - 16) / d) % 6)) + ')';
}
function terminalRun([text, fg, bg, flags, width]) {
  let color = termColor(fg, termPalette[7]), background = termColor(bg, termPalette[0]);
  if (flags & 32) [color, background] = [background, color];
  const decoration = [(flags & 8) && 'underline', (flags & 128) && 'line-through'].filter(Boolean).join(' ');
  return '<span style="width:' + width + 'ch;color:' + (flags & 64 ? background : color) +
    ';background:' + background + (flags & 1 ? ';font-weight:bold' : '') +
    (flags & 2 ? ';opacity:.6' : '') + (flags & 4 ? ';font-style:italic' : '') +
    (flags & 16 ? ';animation:term-blink 1s step-end infinite' : '') +
    (decoration ? ';text-decoration:' + decoration : '') + '">' + esc(text) + '</span>';
}
async function refreshTerminal() {
  if (termOffset && termVersion !== undefined) return;
  const g = generation, offset = termOffset;
  const screen = await rpc('terminal_read', { layer: selection, revision, styled: true, offset, after: termVersion });
  if (g !== generation || offset !== termOffset || screen.unchanged) return;
  termScreen = screen;
  termOffset = screen.offset;
  termVersion = screen.version;
  const latest = q('send').querySelector('[data-do=term-latest]');
  latest.disabled = !termOffset;
  latest.textContent = termOffset ? 'Latest · ' + termOffset + ' lines back' : 'Latest';
  const cursor = screen.cursor;
  terminalView.innerHTML = '<div class="term-grid" style="width:' + screen.cols + 'ch">' +
    screen.lines.map(line => '<div>' + line.map(terminalRun).join('') + '</div>').join('') +
    (cursor.visible && !termOffset
      ? '<i style="top:' + (cursor.row - 1) * 20 + 'px;left:' + (cursor.column - 1) + 'ch"></i>' : '') + '</div>';
  if (!termOffset && cursor.visible) {
    const y = cursor.row * 20 + 16;
    if (y > terminalView.scrollTop + terminalView.clientHeight) terminalView.scrollTop = y - terminalView.clientHeight;
    else if (y - 36 < terminalView.scrollTop) terminalView.scrollTop = y - 36;
  }
}
function termScroll(delta) {
  termOffset = Math.max(0, Math.min(termScreen?.scrollback ?? 0, termOffset + delta));
  termVersion = undefined;
}
terminalView.addEventListener('wheel', e => {
  if (e.shiftKey || !e.deltaY || !termScreen?.scrollback) return;
  if (!termOffset && (e.deltaY > 0 || terminalView.scrollTop > 0)) return;
  e.preventDefault();
  termScroll(-Math.sign(e.deltaY) * 3);
}, { passive: false });

async function terminalSend(args) {
  const n = selected();
  requireActive(n);
  if (!active(n)) throw Error('Connect the UART before sending.');
  if (termOffset) termScroll(-termOffset);
  await rpc(args.key ? 'terminal_key' : 'terminal_write', { layer: n.id, revision, ...args });
}
async function sendTerminalLine() {
  const line = el('termLine'), text = line.value, id = selection;
  await terminalSend({ text, enter: true });
  const list = termHistory.get(id) || [];
  if (text && text !== list[0]) termHistory.set(id, [text, ...list.slice(0, 99)]);
  if (line === el('termLine')) {
    if (line.value === text) line.value = '';
    termRecall = 0;
    line.focus();
  }
}
terminalView.addEventListener('paste', e => {
  if (modal || selected().type !== 'Terminal' || el('termLine')) return;
  e.preventDefault();
  const text = e.clipboardData.getData('text/plain');
  if (text) attempt(() => terminalSend({ text, paste: true }));
});
function terminalKey(e) {
  const line = el('termLine');
  if (e.target !== terminalView && e.target !== line) return false;
  if (e.isComposing) return true;
  if (e.shiftKey && ['PageUp', 'PageDown', 'End'].includes(e.key)) {
    e.preventDefault();
    if (e.key === 'End') terminalLatest();
    else termScroll((e.key === 'PageUp' ? 1 : -1) * (termScreen?.rows || 1));
    return true;
  }
  if (line) {
    if (e.target !== line) return true;
    if (e.key === 'Enter') {
      e.preventDefault();
      if (!e.repeat) attempt(sendTerminalLine);
    } else if (['ArrowUp', 'ArrowDown'].includes(e.key)) {
      e.preventDefault();
      const list = termHistory.get(selection) || [];
      termRecall = Math.max(0, Math.min(list.length, termRecall + (e.key === 'ArrowUp' ? 1 : -1)));
      line.value = list[termRecall - 1] || '';
    }
    return true;
  }
  const k = e.key;
  if (e.metaKey || (e.ctrlKey && (k.toLowerCase() === 'v' ||
      (k.toLowerCase() === 'c' && !window.getSelection().isCollapsed)))) return true;
  let args;
  if (e.ctrlKey && /^[a-z@\[\\\]\^_]$/i.test(k)) args = { key: 'Ctrl' + '+' + k };
  else if (!e.ctrlKey && Array.from(k).length === 1) args = { text: (e.altKey ? '\x1b' : '') + k };
  else if (/^(Enter|Backspace|Tab|Escape|Arrow(Up|Down|Left|Right)|Home|End|Insert|Delete|PageUp|PageDown|F([1-9]|1[012]))$/.test(k)) args = { key: k };
  if (args) {
    e.preventDefault();
    attempt(() => terminalSend(args));
  }
  return true;
}
