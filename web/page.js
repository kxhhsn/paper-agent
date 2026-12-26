'use strict';
// What all pages share: the state sent by the program, drawing, saving, and
// the way from one page to another. Every change takes effect at once.

const $ = (path, root = document) => root.querySelector(path);
const $$ = (path, root = document) => [...root.querySelectorAll(path)];
const esc = text => String(text ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;'}[c]));
const icon = name => `<svg class="icon" aria-hidden="true"><use href="#i-${name}"/></svg>`;
const isLocal = ['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname);

/** The latest state, in the parts the program sends. */
let state = null;
/** The program runs on a computer without a desktop, where this page does what the desktop would. */
const onServer = () => !!state?.app.server;
/** Facts that are only asked for when a page needs them. */
let appInfo = null;
const pages = {};
let current = '';

// ------------------------------------------------------------------ drawing

/** Fields that somebody can be in the middle of. */
const typable = 'input:not([type=checkbox], [type=radio], [type=range]), textarea, select';
/** Replace the content of an element if it is different. An element in which
 *  somebody is typing or carrying something waits until that is over. */
function put(target, html) {
  const el = typeof target === 'string' ? $(target) : target;
  if (!el) return;
  if (el.drawn === html) { el.later = null; return; }
  const field = document.activeElement;
  const typing = el !== field && el.contains(field) && field.matches(typable);
  if (typing || held && el.contains(held.from)) { el.later = html; return; }
  el.drawn = html; el.later = null;
  const focused = el.contains(field) && field.dataset.key;
  // What was typed into a form that is not sent yet stays.
  const typed = $$('form input, form textarea', el).filter(f => f.name && f.type !== 'checkbox' && f.value !== f.defaultValue)
    .map(f => [`form[data-submit="${f.form.dataset.submit}"] [name="${f.name}"]`, f.value]);
  el.innerHTML = html;
  for (const [path, value] of typed) { const f = $(path, el); if (f) f.value = value; }
  if (focused) $(`[data-key="${CSS.escape(focused)}"]`, el)?.focus();
}
document.addEventListener('focusout', () => setTimeout(() => {
  for (const el of $$('#page *')) if (el.later) { const html = el.later; el.later = null; put(el, html); }
}, 150));

/** A framed part of a page. `hint` stands below the title, `side` beside it. */
const card = (title, body, {name = '', hint = '', side = '', id = '', kind = ''} = {}) =>
  `<section class="card ${kind}"${id ? ` id="${id}"` : ''}><header>${name ? `<span class="card-icon">${icon(name)}</span>` : ''}
    <div class="grow"><h2>${title}</h2>${hint ? `<p>${hint}</p>` : ''}</div>${side}</header>${body}</section>`;
/** Two columns, where the first one carries what the page is about. */
const layout = (main, side) => `<div class="layout"><div class="stack">${main}</div><div class="stack">${side}</div></div>`;
/** One setting in a line: what it is on the left, the control on the right. */
const setting = (label, control, help = '') =>
  `<div class="setting"><span class="grow"><strong>${label}</strong>${help ? `<small>${help}</small>` : ''}</span>${control}</div>`;
const toggle = (label, on, attributes, help = '') =>
  `<label class="toggle"><span><strong>${label}</strong>${help ? `<small>${help}</small>` : ''}</span>
    <input type="checkbox" role="switch" ${on ? 'checked' : ''} ${attributes}></label>`;
const options = (list, value) =>
  list.map(([id, label]) => `<option value="${esc(id)}" ${id === value ? 'selected' : ''}>${esc(label)}</option>`).join('');
const button = (label, act, more = '', kind = '') => `<button type="button" class="${kind}" data-act="${act}" ${more}>${label}</button>`;
const small = (name, label, act, more = '') =>
  `<button type="button" class="plain" data-act="${act}" ${more} aria-label="${label}" title="${label}">${icon(name)}</button>`;
/** A slider that shows its value while it is moved. */
const slider = (value, most, change, label, more = '') =>
  `<span class="slide"><input type="range" min="0" max="${most}" step="5" value="${value}" data-input="slide" data-change="${change}" ${more}
    aria-label="${label}"><output>${value}%</output></span>`;
/** Buttons for what a list does not contain yet: [[id, name, sign], …]. */
const additions = (list, act) => !list.length ? '' : `<div class="line additions"><span class="note">添加</span>
  ${list.map(([id, name, sign]) => button(icon(sign) + esc(name), act, `data-type="${esc(id)}"`)).join('')}</div>`;
const without = (list, i) => list.filter((_, n) => n !== i);
const empty = text => `<p class="empty">${text}</p>`;
const spinner = '<span class="spinner" aria-hidden="true"></span>';
/** Instead of something that is still read. It says so, and only appears if that takes a while. */
const waiting = `<p class="note waiting">${spinner}正在读取…</p>`;

let toastTimer;
function toast(text, bad = false) {
  const el = $('#toast');
  el.textContent = text;
  el.className = 'show' + (bad ? ' bad' : '');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.className = ''; }, bad ? 6000 : 2600);
}

/** Show a dialog. `body` may contain a form with `data-submit`. */
function openDialog(title, body) {
  const box = $('#dialog');
  box.innerHTML = `<header><h2>${title}</h2>${small('X', '关闭', 'close-dialog')}</header><div class="dialog-body">${body}</div>`;
  if (!box.open) box.showModal();
  $('input:not([type=checkbox]), textarea', box)?.focus();
  return box;
}
const closeDialog = () => $('#dialog').close();

// ------------------------------------------------------------------ requests

async function request(method, path, body) {
  let response;
  try {
    response = await fetch(path, {method, cache: 'no-store', ...(body === undefined ? {} :
      {headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)})});
  } catch { throw new Error('Paper Agent 没有响应，请确认它还在运行。'); }
  const result = await response.json().catch(() => ({}));
  // Somebody has changed the password, or this browser has not been here for months.
  if (response.status === 401) location.reload();
  if (!response.ok) throw new Error(result.error || '操作没有成功。');
  return result;
}
const get = path => request('GET', path);
const post = (path, body = {}) => request('POST', path, body);

/** Change settings. Everything that is not mentioned stays as it is. */
async function save(change, message = '已保存') {
  try {
    const answer = await post('/api/config', change);
    if (state) { state.config = answer.config; drawPage(); }
    if (message) toast(message);
    return true;
  } catch (error) {
    refused(error);
    return false;
  }
}
/** Say why a change was not accepted, and show the old values again. */
function refused(error) {
  toast(error.message, true);
  for (const el of $$('#page *')) el.drawn = null;
  drawPage(true);
}
async function changeApp(change, message = '已保存') {
  try {
    appInfo = await post('/api/app', change);
    drawPage(true);
    toast(message);
    // The page has to follow the program to its new port.
    if (change.port && String(appInfo.port) !== location.port) location.port = appInfo.port;
  } catch (error) { refused(error); }
}
async function loadApp() {
  try { appInfo = await get('/api/app'); drawPage(true); } catch (error) { toast(error.message, true); }
}
/** Run something from a button, which rests meanwhile. */
async function busy(el, work, label) {
  const before = el?.innerHTML;
  if (el) { el.disabled = true; if (label) el.innerHTML = spinner + label; }
  try { return await work(); }
  catch (error) { toast(error.message, true); }
  finally { if (el) { el.disabled = false; if (label) el.innerHTML = before; } }
}

// ------------------------------------------------------------------- events

/** Actions of all pages, called by `data-act`, `data-change`, `data-submit`. */
const acts = {
  'close-dialog': closeDialog,
  'go': el => { location.hash = el.dataset.to; },
  'slide': el => { $('output', el.parentElement).textContent = el.value + '%'; },
  'copy': el => copy(el.dataset.text),
};
function run(name, el, event) {
  const act = acts[name];
  if (act) Promise.resolve(act(el, event)).catch(error => toast(error.message, true));
}
document.addEventListener('click', event => {
  const el = event.target.closest('[data-act]');
  if (el && !el.disabled) run(el.dataset.act, el, event);
  const place = event.target.closest('[data-page]');
  if (place) location.hash = place.dataset.page;
});
document.addEventListener('change', event => {
  const name = event.target.dataset.change;
  if (name) run(name, event.target, event);
});
// A whole form may listen to what is typed into its fields.
document.addEventListener('input', event => {
  const el = event.target.closest('[data-input]');
  if (el) run(el.dataset.input, el, event);
});
document.addEventListener('submit', event => {
  event.preventDefault();
  const name = event.target.dataset.submit;
  if (name) run(name, event.target, event);
});

// ------------------------------------------------------ fields with a list

/** Where such fields take their entries from: functions of the field that
 *  return groups, [[title, [[value, hint, unusable], …]], …]. They may ask the
 *  program. */
const lists = {};
/** A field to type into or to choose from a list. The lists of browsers only
 *  show what resembles the text in the field; this one shows everything. */
const chooser = (list, attributes) =>
  `<span class="chooser"><input ${attributes} data-list="${list}" role="combobox" aria-expanded="false" autocomplete="off" spellcheck="false">
    ${icon('ChevronDown')}</span>`;
let openList = null;

function closeList() {
  openList?.field.setAttribute('aria-expanded', 'false');
  openList?.box.remove();
  openList = null;
}
async function showList(field, refresh = false) {
  closeList();
  const box = document.createElement('div'), mine = openList = {field, box, groups: [], words: ''};
  box.className = 'entries';
  box.setAttribute('role', 'listbox');
  box.innerHTML = waiting;
  field.setAttribute('aria-expanded', 'true');
  field.after(box);
  try {
    mine.groups = await lists[field.dataset.list](field, refresh);
    if (openList !== mine) return;
    drawList();
    const chosen = $('[aria-selected=true]', box);
    if (chosen) box.scrollTop = chosen.offsetTop - box.clientHeight / 2;
    box.scrollIntoView({block: 'nearest', behavior: 'smooth'});
  } catch (error) { box.innerHTML = `<p class="note bad">${esc(error.message)}</p>`; }
}
/** The entries that contain what was typed since the list is open. */
function drawList() {
  const {field, box, groups, words} = openList;
  const entry = ([value, hint, unusable]) =>
    `<button type="button" role="option" tabindex="-1" aria-selected="${value === field.value}" data-value="${esc(value)}"
      ${unusable ? 'disabled' : ''}><span>${esc(value)}</span>${hint ? `<small>${esc(hint)}</small>` : ''}</button>`;
  const fits = ([value]) => value.toLowerCase().includes(words);
  const fitting = groups.map(([title, entries]) => [title, entries.filter(fits)]).filter(([, entries]) => entries.length);
  box.innerHTML = fitting.map(([title, entries]) => (title ? `<h4>${title}</h4>` : '') + entries.map(entry).join('')).join('')
    || `<p class="note">${words ? '没有相符的项，将使用输入的内容。' : '列表为空。'}</p>`;
}
function takeEntry(entry) {
  const {field} = openList;
  field.value = entry.dataset.value;
  closeList();
  field.dispatchEvent(new Event('change', {bubbles: true}));
}
document.addEventListener('click', event => {
  const inside = event.target.closest('.entries'), entry = event.target.closest('[data-value]:enabled');
  if (inside && entry) takeEntry(entry);
  // Otherwise the label around the field would open the list again.
  if (inside) event.preventDefault();
  else if (event.target.matches('[data-list]') && openList?.field !== event.target) showList(event.target);
});
// The field keeps the focus while somebody uses its list.
document.addEventListener('mousedown', event => { if (event.target.closest('.entries')) event.preventDefault(); });
document.addEventListener('focusout', event => { if (event.target === openList?.field) closeList(); });
document.addEventListener('input', event => {
  if (event.target !== openList?.field || !openList.groups.length) return;
  openList.words = event.target.value.trim().toLowerCase();
  drawList();
});
document.addEventListener('keydown', event => {
  if (!event.target.matches?.('[data-list]')) return;
  const step = {ArrowDown: 1, ArrowUp: -1}[event.key];
  if (!openList) {
    if (step) { event.preventDefault(); showList(event.target); }
    return;
  }
  const entries = $$('button:enabled', openList.box), at = entries.findIndex(e => e.classList.contains('at'));
  if (event.key === 'Escape') closeList();
  else if (event.key === 'Enter' && at >= 0) { event.preventDefault(); takeEntry(entries[at]); }
  else if (step && entries.length) {
    event.preventDefault();
    const chosen = entries.findIndex(e => e.getAttribute('aria-selected') === 'true');
    const next = at < 0 ? Math.max(0, chosen) : (at + step + entries.length) % entries.length;
    entries[at]?.classList.remove('at');
    entries[next].classList.add('at');
    entries[next].scrollIntoView({block: 'nearest'});
  }
});

async function copy(text) {
  try { await navigator.clipboard.writeText(text); }
  catch {
    // Pages from another computer's address have no clipboard access.
    const field = document.createElement('textarea');
    field.value = text; document.body.append(field); field.select();
    document.execCommand('copy'); field.remove();
  }
  toast('已复制');
}

// -------------------------------------------------------------------- pages

/** `draw` creates the page, `update` keeps it current. */
function openPage(name) {
  if (!pages[name]) name = 'home';
  if (current !== name) pages[current]?.leave?.();
  current = name;
  const page = pages[name];
  for (const el of $$('[data-page]')) el.setAttribute('aria-current', el.dataset.page === name ? 'page' : 'false');
  $('#title').textContent = page.title;
  $('#subtitle').textContent = page.subtitle;
  $('#page-actions').innerHTML = page.actions?.() || '';
  document.title = `${page.title} · Paper Agent`;
  document.body.classList.remove('menu-open');
  $('#page').innerHTML = page.draw();
  scrollTo(0, 0);
  page.enter?.();
  drawPage(true);
}
function drawPage(all = false) {
  if (state && current) pages[current].update(all);
}
addEventListener('hashchange', () => openPage(location.hash.slice(1)));
$('#menu').onclick = () => document.body.classList.add('menu-open');
$('#shade').onclick = () => document.body.classList.remove('menu-open');

// --------------------------------------------------------------- connection

let retry = 500;
function connect() {
  const socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/events`);
  const status = (text, on) => { $('#connection').textContent = text; $('#connection').classList.toggle('on', on); };
  socket.onopen = () => { retry = 500; status('已连接', true); };
  socket.onmessage = event => {
    const news = JSON.parse(event.data);
    // The program was upgraded while this page was open.
    if (state && news.build && news.build !== state.build) return location.reload();
    state = Object.assign(state || {}, news);
    drawPage();
  };
  socket.onclose = () => {
    status('连接断开，正在重试…', false);
    setTimeout(connect, retry);
    retry = Math.min(retry * 1.6, 8000);
    get('/api/login').then(login => { if (!login.open) location.reload(); }).catch(() => {});
  };
}
