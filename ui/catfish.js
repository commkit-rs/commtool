'use strict';
const el = id => document.getElementById(id);
const all = selector => document.querySelectorAll(selector);
const pending = new Map(), drafts = new Map();
let nextId = 0, revision, endpoints = [], target, profile;
let links = {}, localStreams = [], file, useFile = false, syncing = false;
let selectedId, messageTimer;
let running = false, editing = null, page = 'rules', offset = 0, activePoll = false;
let after = 0, firstTime, hits = {}, ruleIds = [], activity = [], queued = 0;
const pageSize = 100;

function rpc(method, args = {}) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, {resolve, reject});
    window.ipc.postMessage(JSON.stringify({id, method, args}));
  });
}
window.reply = ({id, value, error}) => {
  const waiter = pending.get(id);
  pending.delete(id);
  if (waiter) error ? waiter.reject(Error(error)) : waiter.resolve(value);
};
function message(text = '', error = false, action = '') {
  el('message').dataset.action = action;
  clearTimeout(messageTimer);
  if (text && !error) messageTimer = setTimeout(() => message(), 5500);
  el('message').textContent = text;
  el('message').classList.toggle('error', error);
}
async function perform(action, id) {
  const root = el('ctdesk');
  root.inert = true;
  message();
  try { await action(); }
  catch (e) { message(e.message, true, id); }
  finally { root.inert = false; controls(); }
}
function on(id, action) { el(id).onclick = () => perform(action, id); }
function options(id, choices) {
  el(id).replaceChildren(...choices.map(([value,label]) => new Option(label,value)));
}
const ruleId = index => ruleIds[index] ?? index;
async function commit(method, candidate = profile, extra = {}) {
  const result = await rpc(method, {layer: target.id, profile: candidate, ...extra});
  if (result) replaceProfile(result.profile, result.ids);
  return result;
}
function replaceProfile(value, ids) {
  profile = value;
  drafts.set(value.transport, value);
  ruleIds = ids || [];
  if (!ids) hits = {};
  editing = null;
  el('editor').hidden = true;
  renderFallback();
  renderRules();
}
function renderFallback() {
  const fallback = profile.fallback;
  el('fallback').value = fallback === 'silent' ? fallback : Object.keys(fallback)[0];
  const protocols = target.protocol.diagnostics;
  el('fallback').querySelector('[value=positive]').disabled = !protocols.some(d => d.positive);
  el('fallback').querySelector('[value=error]').disabled = !protocols.length;
  options('protocol', protocols.map(d => [d.kind,d.kind]));
  if (fallback !== 'silent') el('protocol').value = Object.values(fallback)[0];
  options('type', [['','Transport'], ...protocols.map(d => [d.kind,d.kind])]);
  showFallback();
}
function showFallback() {
  const mode = el('fallback').value;
  el('protocol').hidden = mode === 'silent';
  const protocols = target.protocol.diagnostics;
  for (const [i,option] of Array.from(el('protocol').options).entries()) {
    option.disabled = mode === 'positive' && !protocols[i].positive;
  }
  if (el('protocol').selectedOptions[0]?.disabled) {
    el('protocol').value = protocols.find(d => d.positive)?.kind || '';
  }
}
el('fallback').onchange = el('protocol').onchange = () => perform(async () => {
  showFallback();
  const mode = el('fallback').value;
  const fallback = mode === 'silent' ? mode : {[mode]: el('protocol').value};
  try { await commit('apply', {...profile, fallback}); }
  catch (e) { renderFallback(); throw e; }
});

function connection(t) {
  if (!t) return '';
  return t.passive ? 'Passive' : links[t.bus] || 'Disconnected';
}
function controls() {
  const locked = !target || editing !== null;
  for (const button of all('[data-edit]')) button.disabled = locked;
  el('target').disabled = running || editing !== null || !endpoints.length;
  el('save').disabled = !profile || editing !== null;
  el('apply').disabled = !target;
  // The engine checks the actual connection on Start, even between status updates.
  el('run').textContent = running ? 'Stop' : 'Start';
  el('run').classList.toggle('stop', running);
  el('run').disabled = !running && (!target || target.passive || editing !== null);
  el('import').hidden = editing !== null;
  el('merge').disabled = locked || !el('stream').value;
  el('stream').disabled = el('merge').disabled;
  updateStatus();
}
function updateStatus() {
  const state = running ? 'Running' : connection(target);
  if (state === 'Connected' && el('state').textContent === 'Disconnected' &&
      el('message').dataset.action === 'run') message();
  el('state').textContent = state;
  el('state').classList.toggle('live', running || state === 'Connected');
}
function selectTarget(t) {
  const changed = target?.id !== t?.id || target?.protocol.kind !== t?.protocol.kind;
  target = t;
  el('target').value = t?.id || '';
  el('route').textContent = t?.route || '';
  if (changed) {
    message();
    if (t && profile?.transport !== t.protocol.kind) {
      const transport = t.protocol.kind;
      offset = 0;
      replaceProfile(drafts.get(transport) || {transport, fallback:'silent', rules:[]});
    } else {
      renderRules();
    }
  }
  showStreams(!changed);
}
function updateEndpoints(result) {
  const before = connection(target);
  links = result.links;
  if (!result.endpoints) {
    if (before !== connection(target)) updateStatus();
    return;
  }
  revision = result.revision;
  endpoints = result.endpoints;
  localStreams = result.streams;
  const online = t => connection(t) === 'Connected';
  if (!selectedId) {
    const contextual = endpoints.filter(t => t.bus === result.selected);
    const preferred = endpoints.find(t => t.id === result.selected) ||
      contextual.find(online) || contextual[0] || endpoints.find(online) ||
      endpoints.find(t => !t.passive) || endpoints[0];
    selectedId = preferred?.id;
  }
  const selected = endpoints.find(t => t.id === selectedId && (!profile || profile.transport === t.protocol.kind));
  const choices = endpoints.map(t => [t.id, t.name + ' · ' + t.protocol.kind]);
  if (!selected) choices.unshift(['', endpoints.length ? 'Select transport' : 'No transports']);
  options('target', choices);
  if (!selected && choices.length > 1) el('target').options[0].disabled = true;
  selectTarget(selected);
}
async function sync() {
  if (running || syncing || el('ctdesk').inert) return;
  syncing = true;
  try {
    const result = await rpc('endpoints', {revision, layer: initialLayer});
    if (!running && !el('ctdesk').inert) updateEndpoints(result);
  } catch (e) { message(e.message, true); }
  finally { syncing = false; }
}
el('target').onchange = () => {
  selectedId = el('target').value;
  selectTarget(endpoints.find(t => t.id === selectedId));
};
on('save', async () => {
  const name = await rpc('save', {profile});
  if (name) message('Saved ' + name);
});
on('load', async () => {
  if (await commit('load', null)) show('rules');
});
function show(name) {
  page = name;
  for (const tab of all('nav [data-page]')) {
    const selected = tab.dataset.page === name;
    el(tab.dataset.page).hidden = !selected;
    tab.setAttribute('aria-pressed', selected);
  }
  el('search').value = '';
  el('search').placeholder = 'Filter ' + page;
  offset = 0;
  if (page === 'activity') renderActivity();
  if (page === 'rules') renderRules();
}
for (const tab of all('nav [data-page]')) tab.onclick = () => show(tab.dataset.page);
el('search').oninput = () => {
  offset = 0;
  if (page === 'rules') renderRules();
  else renderActivity();
};

function cell(row,text,style = '') {
  const td = row.insertCell();
  td.textContent = text;
  td.className = style;
  td.title = text;
  return td;
}
const wire = m => m.meta ? m.meta + ' · ' + m.data : m.data;
const normalize = s => s.toLowerCase().replace(/\s+/g,'');
function renderRules() {
  const rows = el('entries'), query = normalize(el('search').value);
  const rules = profile?.rules || [];
  const visible = [];
  rules.forEach((r,i) => {
    if (!query || normalize([r.diagnostic || 'Transport',r.name,wire(r.request),wire(r.response)].join('|')).includes(query)) visible.push(i);
  });
  offset = Math.min(offset, Math.max(0,Math.floor((visible.length-1)/pageSize)*pageSize));
  rows.replaceChildren();
  for (const i of visible.slice(offset,offset+pageSize)) {
    const r = rules[i], id = ruleId(i), row = rows.insertRow();
    row.classList.toggle('current', i === editing);
    const enabled = document.createElement('input');
    enabled.type = 'checkbox';
    enabled.checked = r.enabled;
    enabled.disabled = !target || editing !== null;
    enabled.setAttribute('aria-label','Enable rule ' + (id+1));
    enabled.onchange = () => perform(async () => {
      const rules = profile.rules.slice();
      rules[i] = {...r, enabled: enabled.checked};
      try { await commit('apply', {...profile, rules}); }
      catch (e) { enabled.checked = r.enabled; throw e; }
    });
    cell(row,'','short').append(enabled);
    cell(row, (id+1) + ' · ' + (r.diagnostic ? r.diagnostic + ' / ' + r.name : 'Transport'));
    cell(row,wire(r.request),'mono');
    cell(row,wire(r.response),'mono');
    cell(row,r.delay_ms+' ms');
    cell(row,hits[id] || 0,'short').dataset.hit = id;
    const edit = document.createElement('button');
    edit.className = 'plain';
    edit.textContent = 'Edit';
    edit.disabled = enabled.disabled;
    edit.onclick = () => openEditor(i);
    cell(row,'','short').append(edit);
  }
  el('empty').hidden = visible.length > 0;
  el('empty').textContent = rules.length ? 'No matches' : 'No rules';
  el('rulesTab').textContent = 'Rules (' + rules.length + ')';
  el('pager').hidden = visible.length <= pageSize;
  el('total').textContent = visible.length ? (offset+1) + '–' + Math.min(offset+pageSize, visible.length) + ' of ' + visible.length + ' rules' : '0 rules';
  el('prev').disabled = offset === 0;
  el('next').disabled = offset + pageSize >= visible.length;
}
for (const [id,step] of [['prev',-1],['next',1]]) el(id).onclick = () => {
  offset += pageSize * step;
  renderRules();
  el('entries').closest('.scroll').scrollTop = 0;
};
function openEditor(index) {
  editing = index;
  const rule = profile.rules[index];
  el('heading').textContent = rule ? 'Rule ' + (ruleId(index)+1) : 'New rule';
  el('type').value = rule?.diagnostic || '';
  el('delay').value = rule?.delay_ms || 0;
  for (const key of ['request','response']) {
    const field = el(key);
    field.value = rule?.[key].data || '';
    const meta = field.previousElementSibling;
    meta.replaceChildren();
    if (target.protocol.metadata) {
      const input = document.createElement('input');
      input.placeholder = target.protocol.metadata;
      input.setAttribute('aria-label',key+' '+input.placeholder);
      input.id = key+'Meta';
      input.value = rule?.[key].meta || '';
      meta.append(input);
    }
  }
  el('remove').hidden = !rule;
  el('editor').hidden = false;
  message();
  controls();
  renderRules();
  el('request').focus();
}
el('add').onclick = () => openEditor(profile.rules.length);
function closeEditor() {
  editing = null;
  el('editor').hidden = true;
  controls();
  renderRules();
  message();
}
el('cancel').onclick = closeEditor;
on('remove', () => commit('remove', profile, {index: editing}));
on('apply', async () => {
  const read = key => ({data: el(key).value,meta: el(key+'Meta')?.value || ''});
  const rules = profile.rules.slice();
  if (!el('delay').checkValidity() || !el('delay').value) throw Error('Invalid delay');
  rules[editing] = {diagnostic: el('type').value || null,enabled: rules[editing]?.enabled ?? true,
    delay_ms: Number(el('delay').value),request: read('request'),response: read('response')};
  const index = editing;
  const adding = index === profile.rules.length;
  await commit('apply', {...profile,rules});
  if (adding) {
    el('search').value = '';
    offset = Math.floor(index/pageSize)*pageSize;
    renderRules();
  }
  el('entries').querySelector('[data-hit="' + ruleId(index) + '"]')?.scrollIntoView({block:'nearest'});
});

function streams() { return useFile ? file.streams : localStreams; }
function streamKey(s) { return (s.stack ? 'auto/' : 'layer/') + s.id; }
function showStreams(keepSelection = false) {
  const layer = el('stream');
  const previous = keepSelection && layer.value;
  const compatible = streams().filter(s => s.kind === target?.protocol.kind);
  const chosen = compatible.find(s => streamKey(s) === previous) ||
    (!useFile && compatible.find(s => s.id === target?.id)) || compatible[0];
  const choices = compatible.map(s => [streamKey(s), s.label + (s.protocol ? ' · ' + s.protocol : '')]);
  options('stream', choices.length ? choices : [['','No compatible layers']]);
  if (chosen) layer.value = streamKey(chosen);
  controls();
}
el('source').onchange = () => perform(async () => {
  const choice = el('source').value;
  if (choice === 'browse') {
    el('source').value = useFile ? 'file' : 'local';
    const opened = await rpc('open_log');
    if (!opened) return;
    file = opened;
    options('source', [['local','Local capture'],['file',file.name],['browse','Open .ctlog…']]);
  }
  useFile = choice !== 'local';
  el('source').value = useFile ? 'file' : 'local';
  showStreams();
});
on('merge',async () => {
  const stream = streams().find(s => streamKey(s) === el('stream').value);
  const result = await commit('import',profile,{source:stream.id,stack:!!stream.stack,file:useFile});
  el('search').value = '';
  offset = 0;
  renderRules();
  const r = result.report;
  message([r.added+' added',r.duplicates+' duplicates',r.conflicts+' conflicts',
    (r.skipped+r.incompatible)+' skipped'].join('  ·  '));
});

function renderActivity() {
  const rows = el('events'), query = normalize(el('search').value);
  rows.replaceChildren();
  for (const e of activity) {
    const label = e.rule == null ? e.note : 'Rule ' + (e.rule+1) + ' · ' + e.note;
    if (query && !normalize([e.dir,label,e.message].join('|')).includes(query)) continue;
    const row = rows.insertRow();
    cell(row,((e.at-firstTime)/1000).toFixed(3),'mono');
    cell(row,e.dir,'short '+e.dir);
    cell(row,label);
    cell(row,e.message,'mono');
  }
  el('summary').textContent = after + ' events · ' + queued + ' queued';
  if (el('follow').checked) el('feed').scrollTop = el('feed').scrollHeight;
}
el('clear').onclick = () => { activity = []; renderActivity(); };
function setRunning(value) {
  running = value;
  controls();
  renderRules();
}
async function poll() {
  if (activePoll || !running) return;
  activePoll = true;
  try {
    const status = await rpc('poll',{after});
    if (!running) return;
    if (!status) {
      setRunning(false);
      message('Responder stopped',true);
      void sync();
      return;
    }
    hits = status.hits;
    const changed = queued !== status.queued || status.events.length;
    queued = status.queued;
    if (status.events.length) {
      firstTime ??= status.events[0].at;
      after = status.events.at(-1).seq;
      activity = activity.concat(status.events).slice(-256);
      for (const td of all('[data-hit]')) td.textContent = hits[td.dataset.hit] || 0;
    }
    if (changed && page === 'activity') renderActivity();
  } catch (e) { message(e.message,true); }
  finally { activePoll = false; }
}
setInterval(poll,180);
on('run',async () => {
  if (running) {
    try { await rpc('stop'); }
    finally { setRunning(false); }
  } else {
    await rpc('start',{layer:target.id, profile, binding:target.binding});
    ruleIds = [];
    hits = {};
    firstTime = undefined;
    after = queued = 0;
    activity = [];
    setRunning(true);
    show('activity');
  }
});
show('rules');
controls();
void sync();
window.addEventListener('focus', sync);
setInterval(sync, 750);
