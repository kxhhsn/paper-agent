'use strict';
// Remotes: a drawing of the device with what every key does.

let paired = null, openRemote = '', addingRemote = false;
/** Own addresses that a key can ask, because they need no further words. */
let askable = [];
const remoteState = address => state.remotes.find(r => r.address === address) || {names: {}, usual: [], connection: '', keys: ''};
const isReceiver = address => address.startsWith('input:');

/** Places on the drawing. Some remotes send another code for the same key. */
const remoteSlots = [
  {id: 'power', name: '电源', symbol: 'Power', codes: ['KEY_F24', 'KEY_POWER', 'KEY_SLEEP'], at: [58, 50]},
  {id: 'up', name: '上', symbol: 'ChevronUp', codes: ['KEY_UP'], at: [100, 105],
    path: 'M49.1 107.1A72 72 0 0 1 150.9 107.1L125.5 132.5A36 36 0 0 0 74.5 132.5Z'},
  {id: 'left', name: '左', symbol: 'ChevronLeft', codes: ['KEY_LEFT'], at: [46, 158],
    path: 'M49.1 208.9A72 72 0 0 1 49.1 107.1L74.5 132.5A36 36 0 0 0 74.5 183.5Z'},
  {id: 'back', name: '返回', symbol: 'Undo2', codes: ['KEY_BACK', 'KEY_BACKSPACE', 'KEY_ESC'], at: [58, 272]},
  {id: 'home', name: '主页', symbol: 'House', codes: ['KEY_HOME', 'KEY_HOMEPAGE'], at: [58, 332]},
  {id: 'menu', name: '菜单', symbol: 'Menu', codes: ['KEY_COMPOSE', 'KEY_MENU'], at: [58, 392]},
  {id: 'voice', name: '语音', symbol: 'Mic', codes: [], at: [142, 50], right: true, fixed: '按住说话，松开发送'},
  {id: 'right', name: '右', symbol: 'ChevronRight', codes: ['KEY_RIGHT'], at: [154, 158], right: true,
    path: 'M150.9 107.1A72 72 0 0 1 150.9 208.9L125.5 183.5A36 36 0 0 0 125.5 132.5Z'},
  {id: 'ok', name: '确认', symbol: 'Check', codes: ['KEY_ENTER', 'KEY_OK', 'KEY_SELECT', 'KEY_KPENTER'], at: [100, 158], right: true, size: 34},
  {id: 'down', name: '下', symbol: 'ChevronDown', codes: ['KEY_DOWN'], at: [100, 211], right: true,
    path: 'M150.9 208.9A72 72 0 0 1 49.1 208.9L74.5 183.5A36 36 0 0 0 125.5 183.5Z'},
  {id: 'louder', name: '音量 +', symbol: 'Plus', codes: ['KEY_VOLUMEUP'], at: [142, 272], right: true, half: 'M119 272a23 23 0 0 1 46 0v30h-46Z'},
  {id: 'quieter', name: '音量 −', symbol: 'Minus', codes: ['KEY_VOLUMEDOWN'], at: [142, 332], right: true,
    half: 'M119 302h46v30a23 23 0 0 1-46 0Z'},
  {id: 'tv', name: 'TV', symbol: 'Tv', codes: ['KEY_GRAVE', 'KEY_TV'], at: [142, 392], right: true},
];

function remoteDrawing(slots, pressed) {
  const face = ({path, half, size, at: [x, y]}) => path ? `<path class="hit" d="${path}"/>` : half ? `<path class="face" d="${half}"/>`
    : `<circle class="face" cx="${x}" cy="${y}" r="${size || 23}"/>`;
  const sign = ({id, symbol, at: [x, y]}) => id === 'ok' ? `<text x="${x}" y="${y + 5.5}">OK</text>`
    : `<use href="#i-${symbol}" x="${x - 11}" y="${y - 11}" width="22" height="22"/>`;
  const key = s => `<g class="rk ${s.id === pressed ? 'pressed' : ''}" data-slot="${s.id}" data-act="key-find" tabindex="0" role="button"
    aria-label="${s.name}">${face(s)}${sign(s)}</g>`;
  const lower = Math.max(...slots.map(s => s.at[1])) + 74;
  return `<svg class="remote" viewBox="0 0 200 ${lower + 4}" aria-label="遥控器示意图"><defs><linearGradient id="shell" x1="0" x2="1" y1="0" y2="1">
      <stop stop-color="#fff"/><stop offset="1" stop-color="#e9ebf3"/></linearGradient></defs>
    <rect x="4" y="3" width="192" height="${lower - 4}" rx="44" fill="url(#shell)" stroke="#d3d7e4" stroke-width="1.5"/>
    ${slots.some(s => s.path) ? '<circle cx="100" cy="158" r="72" fill="#fff" stroke="#d6dae6"/>' : ''}${slots.map(key).join('')}</svg>`;
}

pages.remotes = {
  title: '遥控器', subtitle: '设备连接与按键映射',
  actions: () => button(icon('Plus') + '添加遥控器', 'remote-adding'),
  draw: () => `<div id="remote-permission"></div><div id="remote-new"></div><div id="remote-picker" class="picker"></div>
    <div id="remote-mapping"></div>`,
  enter() {
    addingRemote = false;
    this.scan();
    get('/api/endpoints').then(({items}) => {
      askable = items.filter(e => places(e.url + e.body).every(p => p === 'query'));
      if (current === 'remotes') drawPage();
    }).catch(() => {});
    if (!appInfo) loadApp();
  },
  async scan() {
    try { paired = await get('/api/remotes'); } catch (error) { toast(error.message, true); }
    if (current === 'remotes') drawPage();
  },
  update() {
    const {remotes} = state.config, desktop = appInfo?.desktop;
    const denied = state.remotes.some(r => r.key_state === 'denied') || desktop?.needs_permissions && !desktop.permissions && remotes.length > 0;
    put('#remote-permission', denied ? `<section class="card alert"><div class="grow"><h2>需要授权读取按键</h2>
      <p>${onServer() ? '点击后服务会重新启动，约需几秒。' : `系统要求授权一次，之后不再询问。${isLocal ? '' : '请在运行 Paper Agent 的电脑上操作。'}`}</p></div>
      ${isLocal || onServer() ? button('授权', 'authorize', '', 'primary') : ''}</section>` : '');
    if (!remotes.some(r => r.address === openRemote)) openRemote = remotes[0]?.address || '';
    put('#remote-new', addingRemote || !remotes.length ? card('添加遥控器', this.adding(), {
      name: 'Bluetooth', hint: '支持蓝牙语音遥控器、普通蓝牙遥控器与 USB 接收器',
      side: `<span class="line">${button(icon('RefreshCw') + '重新查找', 'remote-scan')}
        ${remotes.length ? small('X', '关闭', 'remote-adding') : ''}</span>`,
    }) : '');
    // With a single remote there is nothing to choose.
    const choice = r => `<button data-act="remote-open" data-address="${esc(r.address)}" aria-pressed="${r.address === openRemote}">
      <span class="row-icon">${icon('Remote')}</span><span>${esc(r.name || r.address)}<small>${this.status(r)}</small></span></button>`;
    put('#remote-picker', remotes.length > 1 ? remotes.map(choice).join('') : '');
    const remote = remotes.find(r => r.address === openRemote);
    put('#remote-mapping', !remote ? '' : paired ? this.mapping(remote) : waiting);
  },
  status(r) {
    const s = remoteState(r.address), ready = s.connection === '已连接' || ['taken', 'shared'].includes(s.key_state);
    const voice = isReceiver(r.address) ? '' : s.connection === '没有语音功能' ? '不支持语音' : s.connection ? `语音：${s.connection}` : '';
    const keys = isReceiver(r.address) && s.key_state === 'missing' ? '接收器未插入' : s.keys;
    const text = [voice, keys, s.battery != null ? `电量 ${s.battery}%` : ''].filter(Boolean).join(' · ');
    return `<span class="dot ${ready ? 'on' : ''}"></span> ${esc(text)}`;
  },
  adding() {
    if (!paired) return waiting;
    const others = paired.found.filter(p => !state.config.remotes.some(r => r.address === p.address));
    const doubtful = others.filter(p => p.keyboard), likely = others.filter(p => !p.keyboard);
    const about = p => isReceiver(p.address) ? 'USB 接收器' : (p.voice ? '支持语音' : '仅按键') + (p.connected ? ' · 已连接' : '');
    const row = p => `<li><button data-act="remote-add" data-address="${esc(p.address)}" data-name="${esc(p.name)}">${icon('Plus')}
      <span class="grow"><strong>${esc(p.name || p.address)}</strong><small>${about(p)}</small></span></button></li>`;
    const list = found => `<ul class="rows found">${found.map(row).join('')}</ul>`;
    const steps = onServer() ? ['<li>在主机上运行 <code>bluetoothctl</code>，输入 <code>scan on</code>。</li>',
      '<li>列出遥控器后，依次输入 <code>pair 地址</code>、<code>trust 地址</code>、<code>connect 地址</code>。</li>']
      : ['<li>打开系统的蓝牙设置。</li>', '<li>在蓝牙设置中选择遥控器并配对。</li>'];
    return `<div class="layout even"><div class="flow">
        ${likely.length ? list(likely) : empty('未发现新的遥控器，请先在系统蓝牙中完成配对。')}
        ${paired.problem ? `<p class="note bad">${esc(paired.problem)}</p>` : ''}
        ${doubtful.length ? `<details><summary>列表中没有？</summary>
          <p class="note">部分接收器会被识别为键盘。添加后，该设备的按键将不再作用于电脑，请确认后再选择。</p>${list(doubtful)}</details>` : ''}</div>
      <div class="flow"><h3>配对步骤</h3><ol class="how close">${steps[0]}
        <li>使遥控器进入配对状态。小米蓝牙遥控器同时按住 <b>主页键</b> 与 <b>菜单键</b> 数秒，其他型号请参考说明书。</li>
        ${steps[1]}<li>返回此页，点击“重新查找”。</li></ol></div></div>`;
  },
  mapping(r) {
    const s = remoteState(r.address), known = {...paired.catalog.names, ...s.names}, address = `data-address="${esc(r.address)}"`;
    const seen = Object.keys(s.names), keys = [...new Set([...s.usual, ...seen])], speaks = !isReceiver(r.address) && s.connection !== '没有语音功能';
    // The code this remote sends, or else the one such remotes usually have.
    const slots = remoteSlots.filter(x => x.fixed ? speaks : x.codes.some(k => keys.includes(k)));
    const codeOf = slot => slot.codes.find(k => seen.includes(k)) || slot.codes.find(k => keys.includes(k));
    const box = (id, name, symbol, key, body) => `<div class="key ${key && s.last === key ? 'pressed' : ''}" data-slot="${id}" title="${key || ''}">
      <strong>${icon(symbol)}${esc(name)}</strong>${body}</div>`;
    const select = key => `<select data-change="key" ${address} data-key-name="${esc(key)}" aria-label="${esc(known[key]?.name || key)}">
      ${this.choices(r.keys[key] ?? known[key]?.usual ?? 'none')}</select>`;
    const column = right => slots.filter(x => !!x.right === right).map(x => {
      const key = codeOf(x);
      return box(x.id, x.name, x.symbol, key, key ? select(key) : `<span class="fixed">${x.fixed}</span>`);
    }).join('');
    // A second code of a key that is on the drawing only matters once it was pressed.
    const used = slots.map(codeOf), drawn = remoteSlots.flatMap(x => x.codes);
    const more = keys.filter(k => !used.includes(k) && (seen.includes(k) || !drawn.includes(k)));
    const pressed = slots.find(x => codeOf(x) && codeOf(x) === s.last)?.id;
    return `<section class="card"><header><span class="card-icon">${icon('Remote')}</span>
        <div class="grow"><h2>${esc(r.name || r.address)}</h2><p>${this.status(r)}</p></div>
        <span class="line">${Object.keys(r.keys).length ? button('恢复默认', 'remote-reset', address) : ''}
          ${small('Trash2', '移除', 'remote-remove', address)}</span></header>
      <div class="mapping"><div class="keys-column">${column(false)}</div>
        <div class="drawing">${remoteDrawing(slots, pressed)}<small>按下按键，对应位置会高亮</small></div>
        <div class="keys-column">${column(true)}</div></div>
      ${more.length ? `<h3>其他按键</h3><div class="more-keys">
        ${more.map(k => box(k, known[k]?.name || k, 'CircleDot', k, select(k))).join('')}</div>` : ''}</section>`;
  },
  /** Everything a key can do, with what it does now chosen. */
  choices(value) {
    const {actions} = paired.catalog, own = askable.map(e => ['tool:' + e.id, e.name]);
    if (value.startsWith('tool:') && !own.some(([id]) => id === value)) own.push([value, '（已删除的接口）']);
    const group = (title, list) => list.length ? `<optgroup label="${title}">${options(list, value)}</optgroup>` : '';
    const groups = [...new Set(actions.map(a => a.group))].map(title => title
      ? group(title, actions.filter(a => a.group === title).map(a => [a.id, a.name])) : options([['none', '无']], value));
    return groups.join('') + group('HTTP 接口', own);
  },
};
// The drawing and the settings belong together.
for (const [event, on] of [['pointerover', true], ['pointerout', false], ['focusin', true], ['focusout', false]]) {
  document.addEventListener(event, e => {
    const slot = e.target.closest?.('[data-slot]')?.dataset.slot;
    if (slot) for (const el of $$(`[data-slot="${CSS.escape(slot)}"]`)) el.classList.toggle('lit', on);
  });
}
const changeRemote = (address, change, message) =>
  save({remotes: state.config.remotes.map(r => r.address === address ? {...r, ...change(r)} : r)}, message);
Object.assign(acts, {
  'remote-adding'() {
    addingRemote = !addingRemote && state.config.remotes.length > 0;
    pages.remotes.update();
    pages.remotes.scan();
  },
  'remote-scan': el => busy(el, () => pages.remotes.scan(), '查找中…'),
  async 'remote-add'(el) {
    const {address, name} = el.dataset;
    const warning = '添加后，该设备的按键仅对 Paper Agent 有效，不再作用于电脑。确定它是遥控器，而不是键盘或鼠标？';
    if (isReceiver(address) && !confirm(warning)) return;
    if (!await save({remotes: [...state.config.remotes, {address, name}]}, '已添加')) return;
    openRemote = address; addingRemote = false; appInfo = null;
    drawPage();
    return loadApp();
  },
  'remote-open': el => { openRemote = el.dataset.address; addingRemote = false; pages.remotes.update(); },
  'remote-remove'(el) {
    const {remotes} = state.config, r = remotes.find(r => r.address === el.dataset.address);
    if (!confirm(`移除“${r.name || r.address}”？系统中的蓝牙配对会保留。`)) return;
    return save({remotes: remotes.filter(x => x !== r), find_remotes: false}, '已移除');
  },
  'remote-reset': el => confirm('将所有按键恢复为默认功能？') && changeRemote(el.dataset.address, () => ({keys: {}}), '已恢复默认'),
  'key-find'(el) {
    const box = $(`.key[data-slot="${el.dataset.slot}"]`);
    box?.scrollIntoView({block: 'nearest', behavior: 'smooth'});
    $('select', box)?.focus({preventScroll: true});
  },
  key: el => changeRemote(el.dataset.address, r => ({keys: {...r.keys, [el.dataset.keyName]: el.value}}), '已保存'),
  authorize: el => busy(el, async () => {
    await post('/api/app/action', {action: 'authorize'});
    toast(onServer() ? '正在重新启动…' : '已授权');
    await loadApp();
    if (current === 'screens') return pages.screens.watch();
  }, '等待授权…'),
});
