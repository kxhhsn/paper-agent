'use strict';
// Screens: finding and adding them, what each of them shows, and a tab for
// every kind with what only that kind needs.

const pagesShown = [['clock', '时钟'], ['weather', '天气'], ['assets', '行情'], ['music', '音乐'], ['calendar', '日历']]
  .map(([id, name]) => [id, `固定显示：${name}`]);
const kinds = {
  papers3: ['PaperS3', 'Tablet', '安装固件，配置 Wi-Fi'], note4: ['NOTE4', 'Mic', '连接与声音'], browser: ['平板与手机', 'Globe', '用浏览器作为屏幕'],
};
const phases = {downloading: '正在下载固件', connecting: '正在连接', writing: '正在写入，请不要拔线', restarting: '正在重启设备'};
const wifiStates = {
  setup: '等待设置', connecting: '正在连接 Wi-Fi', free: '已连接 Wi-Fi，尚未添加', offline: 'Wi-Fi 已连接，无法访问电脑', online: '已连接',
};
const foundStates = {free: '可以添加', taken: '正由其他电脑使用', leaving: '正在退出连接', waiting: '请求连接'};
let kindShown = '', foundScreens = null;
/** What is on the USB cable and was there a moment ago, and the firmware that
 *  can be written. */
let cable = null, cableTimer, port = '', pluggedAt = 0, releases = null, releaseError = '', ownFile = null;
/** The Wi-Fi of the screen on the cable. */
let networks = [], wifiText = '', usbScreen = null;

pages.screens = {
  title: '屏幕', subtitle: '添加屏幕、主屏与副屏、固件与网络',
  draw: () => '<div id="screen-waiting"></div>' +
    card('我的屏幕', `<div id="screen-list"></div><div id="screen-found"></div>
      <details id="by-address" hidden><summary>按 IP 地址查找</summary><form class="line" data-submit="screen-find">
        <input name="address" placeholder="例如 192.168.1.20" spellcheck="false" autocomplete="off" aria-label="设备的 IP 地址" required>
        <button>查找</button></form></details>`,
    {name: 'Tablet', hint: '遥控器和语音控制主屏，其他屏幕可分别设置显示内容',
      side: button(icon('Search') + '搜索屏幕', 'screen-find', '', 'primary')}) +
    '<div class="shelves" id="screen-kinds" role="tablist" aria-label="屏幕类型"></div><div id="screen-kind" class="stack"></div>',
  enter() {
    foundScreens = null;
    if (!kinds[kindShown]) kindShown = state?.screens[0]?.kind || 'papers3';
    this.watch();
    if (!appInfo) loadApp();
    if (!releases) this.loadReleases();
  },
  leave() { clearTimeout(cableTimer); },
  /** Look every two seconds what is on the cable. */
  async watch() {
    clearTimeout(cableTimer);
    if (current !== 'screens') return;
    if (!document.hidden && kindShown === 'papers3') {
      try {
        cable = await get('/api/firmware');
        if (!cable.devices.some(d => d.port === port)) port = cable.devices[0]?.port || '';
        if (port) pluggedAt = Date.now();
        this.papers3();
      } catch { /* shown as disconnected already */ }
    }
    cableTimer = setTimeout(() => this.watch(), 2000);
  },
  async loadReleases(refresh = false) {
    try { releases = (await post('/api/releases', {refresh})).releases; releaseError = ''; }
    catch (error) { releases = []; releaseError = error.message; }
    if (current === 'screens') drawPage();
  },
  /** The newest firmware, if a screen has an older one. */
  newer(screen) {
    const latest = releases?.find(r => !r.preview && r.firmware[screen.kind]), numbers = version => version.split('.').map(Number);
    if (!latest || !screen.firmware) return '';
    const old = numbers(screen.firmware), first = numbers(latest.version).map((n, i) => n - (old[i] || 0)).find(n => n);
    return first > 0 ? latest.version : '';
  },
  update() {
    const list = state.screens;
    put('#screen-waiting', state.waiting.map(s => `<section class="card alert"><span class="card-icon">${icon(kinds[s.kind][1])}</span>
      <div class="grow"><h2>${esc(screenModel(s))}请求连接</h2>
        <p>${esc(s.address)}${s.battery != null ? ` · 电量 ${s.battery}%` : ''}。添加后才会显示内容。</p></div>
      <span class="line">${button('忽略', 'screen-remove', `data-id="${esc(s.id)}"`)}${button('添加', 'screen-add', screenData(s), 'primary')}</span>
      </section>`).join(''));
    put('#screen-list', list.length ? `<ul class="rows">${list.map(s => this.row(s)).join('')}</ul>`
      : empty('尚未添加屏幕。点击“搜索屏幕”查找局域网中的 PaperS3 与 NOTE4，或在下方按类型查看添加方法。'));
    this.found();
    put('#screen-kinds', Object.entries(kinds).map(([id, [name, sign, about]]) => {
      const mine = list.filter(s => s.kind === id), online = mine.filter(s => s.online).length;
      return `<button role="tab" data-act="screen-kind" data-id="${id}" aria-selected="${id === kindShown}">
        <span class="row-icon">${icon(sign)}</span>
        <span><strong>${name}</strong><small>${mine.length ? `${mine.length} 块，${online} 块在线` : about}</small></span></button>`;
    }).join(''));
    this[kindShown]();
  },
  row(s) {
    const id = `data-id="${esc(s.id)}"`, newer = this.newer(s);
    const about = [
      s.online ? '在线' : s.note4?.status || '离线', s.name ? screenModel(s) : '', s.firmware ? '固件 ' + s.firmware : '',
      s.battery != null ? `电量 ${s.battery}%` : '', s.signal != null ? `信号 ${s.signal > -60 ? '强' : s.signal > -75 ? '中' : '弱'}` : '', s.address,
    ].filter(Boolean).join(' · ');
    const shows = s.main ? [['main', '主屏'], ...pagesShown]
      : [['main', '设为主屏'], ['', '副屏：跟随主屏'], ['own', '副屏：独立操作'], ...pagesShown];
    const update = newer ? ` · <button type="button" class="link inline" data-act="screen-kind" data-id="papers3">可更新到 ${esc(newer)}</button>` : '';
    return `<li><span class="dot ${s.online ? 'on' : ''}"></span><span class="grow"><input class="bare" value="${esc(s.name)}" maxlength="20"
        placeholder="${esc(screenName(s))}（点击命名）" data-change="screen-name" ${id} aria-label="屏幕名称"><small>${esc(about)}${update}</small></span>
      <select data-change="screen-show" ${id} aria-label="显示内容">${options(shows, s.main ? 'main' : s.show)}</select>
      ${small('Trash2', '移除屏幕', 'screen-remove', id)}</li>`;
  },
  /** What a search has shown. */
  found() {
    const rows = foundScreens, known = s => state.screens.some(other => other.id === s.id);
    const row = s => {
      const about = [s.address, foundStates[s.state], s.firmware ? '固件 ' + s.firmware : '', s.battery != null ? `电量 ${s.battery}%` : ''];
      const action = known(s) ? '<span class="badge on">已添加</span>' : s.state === 'taken' ? '' : button('添加', 'screen-add', screenData(s), 'primary');
      return `<li><span class="row-icon">${icon(kinds[s.kind][1])}</span><span class="grow"><strong>${esc(screenModel(s))}</strong>
        <small>${esc(about.filter(Boolean).join(' · '))}</small></span>${action}</li>`;
    };
    const none = '没有找到屏幕。请确认设备已开机，并与本机连接同一个局域网：PaperS3 需先配置 Wi-Fi，NOTE4 需启用“联网保持”。' + ({
      macos: '首次搜索时系统会询问是否允许访问本地网络，也可以在“系统设置 → 隐私与安全性 → 本地网络”中开启。',
      windows: '如果 Windows 防火墙询问，请允许 Paper Agent 使用专用网络。',
    }[appInfo?.system] || '');
    put('#screen-found', !rows ? '' : '<h3>搜索结果</h3>' +
      (rows.length ? `<ul class="rows">${rows.map(row).join('')}</ul>` : `<p class="note">${none}</p>`));
    $('#by-address').hidden = !rows;
  },

  // --------------------------------------------------------------- PaperS3
  /** Firmware and Wi-Fi go over the cable. Without one there is only a hint. */
  papers3() {
    const guide = `<details class="more"><summary>首次使用的步骤</summary><ol class="how">
      <li><b>安装固件</b><p class="note">用支持数据传输的 USB 线连接本机，并长按侧边按键开机。识别后在这里写入固件。</p></li>
      <li><b>连接 Wi-Fi</b><p class="note">在同一处填写 Wi-Fi。没有数据线时，用手机扫描屏幕上的二维码，再选择 Wi-Fi 并填写密码。</p></li>
      <li><b>添加屏幕</b><p class="note">点击页面顶部的“搜索屏幕”，找到后点击“添加”，无需填写 IP 地址。</p></li></ol></details>`;
    const plugged = `<div class="layout even"><div class="stack">${card('安装或更新固件', '<div id="flash" class="flow"></div>',
      {name: 'Usb', hint: '从 GitHub 获取，通过 USB 写入'})}</div>
      <div class="stack">${card('配置 Wi-Fi', '<div id="wifi"></div><p class="note" id="wifi-note"></p>',
    {name: 'Wifi', hint: '写入后屏幕会重启并自动添加'})}</div></div>`;
    // It leaves the cable for a moment when it starts again.
    const here = port || state.firmware?.phase in phases || Date.now() - pluggedAt < 9000;
    put('#screen-kind', !cable ? waiting : here ? plugged : card('没有通过 USB 连接的 PaperS3', guide,
      {name: 'Usb', hint: '接上数据线后，可在这里安装固件、配置 Wi-Fi。已经添加的屏幕无需再连接'}));
    if (cable && here) { this.flash(); this.wifi(); }
  },
  flash() {
    const {devices} = cable, job = state.firmware || {phase: 'idle'}, running = job.phase in phases, board = devices.find(d => d.port === port);
    const usable = (releases || []).filter(r => r.firmware.papers3), first = usable.find(r => !r.preview) || usable[0];
    const chosen = $('#release')?.value || first?.version || '', release = usable.find(r => r.version === chosen);
    const device = d => `<label class="check"><input type="radio" name="port" value="${esc(d.port)}" data-change="flash-port"
      ${d.port === port ? 'checked' : ''}>${esc(d.name)} <small>${esc(d.port)}</small></label>`;
    const version = (r, i) => [r.version, `${r.version}${i ? '' : '（最新）'}${r.preview ? '（测试版）' : ''}${r.published ? ` · ${r.published}` : ''}`];
    const notes = release?.notes ? `<details><summary>更新说明</summary><pre>${esc(release.notes)}</pre></details>` : '';
    const online = usable.length ? `<div class="line"><select id="release" data-change="flash-release" class="grow" aria-label="固件版本">
        ${options(usable.map(version), chosen)}</select>${small('RefreshCw', '重新获取', 'flash-refresh')}</div>${notes}`
      : `<p class="note">${!releases ? '正在读取版本列表…' : esc(releaseError || '尚未发布固件。')}</p>
        ${releases ? button('重新获取', 'flash-refresh') : ''}`;
    const file = `<label class="file">${icon('ArrowUpRight')}选择本地 .bin 文件<input type="file" accept=".bin" data-change="flash-file"></label>`;
    const own = () => `<p class="note">本地文件 ${esc(ownFile.name)}：${ownFile.version ? '版本 ' + esc(ownFile.version) : '未标明版本'}。</p>
      ${button('改用 GitHub 版本', 'flash-file-clear')}`;
    const measured = ['writing', 'downloading'].includes(job.phase);
    const status = running ? `${phases[job.phase]}${measured ? ` ${job.percent}%` : '…'}` : job.phase === 'idle' ? '' : job.message;
    const ready = !running && board && !board.denied && (ownFile || chosen);
    put('#flash', `<div>${devices.map(device).join('') || '<p class="note">正在等待屏幕重新连接…</p>'}</div>
      ${board?.denied ? `<p class="note bad">没有访问该串口的权限。</p>${isLocal || onServer() ? button('授权', 'authorize') : ''}` : ''}
      ${ownFile ? own() : `${online}${appInfo ? `<div>${mirrorSetting()}</div>` : ''}${file}`}
      <label class="check"><input type="checkbox" id="forget">同时清除设备上的 Wi-Fi 配置</label>
      ${running ? `<div class="progress"><div style="width:${measured ? job.percent : 100}%"></div></div>` : ''}
      ${status ? `<p class="note ${job.phase === 'failed' ? 'bad' : ''}" role="status">${esc(status)}</p>` : ''}
      <div class="line"><button class="primary" data-act="flash-start" ${ready ? '' : 'disabled'}>${running ? '正在安装…' : '安装固件'}</button></div>`);
    if (job.phase === 'done' && job.device && !wifiText) { usbScreen = job.device; wifiText = describeDevice(usbScreen); }
  },
  wifi() {
    const ssid = networks.length ? chooser('networks', 'name="ssid" required') : '<input name="ssid" required autocomplete="off">';
    put('#wifi', `<form class="stack" data-submit="wifi-save">
      <label class="field"><span>Wi-Fi 名称（仅支持 2.4 GHz）</span><span class="line">${ssid}${button('查找', 'wifi-scan')}</span></label>
      <label class="field"><span>密码</span>
        <input name="password" type="password" autocomplete="off" placeholder="${usbScreen?.ssid ? 'Wi-Fi 不变则留空' : ''}"></label>
      <div class="line"><button class="primary">写入并添加</button>${button('读取当前配置', 'wifi-read')}</div></form>`);
    const other = followsOther(usbScreen);
    put('#wifi-note', esc(wifiText) + (other ? `<br>该屏幕当前连接到另一台电脑（${esc(other)}）。 ${button('改为本机', 'wifi-here')}` : ''));
  },

  // ----------------------------------------------------------------- NOTE4
  note4() {
    const row = s => {
      const id = `data-id="${esc(s.id)}"`, places = [['1', screenName(s)], ['', '电脑']];
      return `<div class="settings note4"><div class="line"><span class="dot ${s.online ? 'on' : ''}"></span>
          <span class="grow"><strong>${esc(screenName(s))}</strong><small>${esc(s.online ? '已连接' : s.note4.status)} · ${esc(s.address)}</small></span>
          ${s.note4.on ? button('断开', 'note4-off', id) : button('连接', 'note4-on', id, 'primary')}</div>
        ${setting('播放音乐', `<select data-change="music-place" aria-label="播放音乐的设备">
          ${options([['', '电脑'], [s.id, screenName(s)]], state.config.music_screen === s.id ? s.id : '')}</select>`,
    '与“音乐”页音量旁的选择相同')}
        ${setting('播报回答', `<select data-change="note4-speak" ${id} aria-label="播报回答的设备">${options(places, s.note4.speak ? '1' : '')}</select>`,
    '适用于按住 NOTE4 确认键提出的问题')}
        ${setting('NOTE4 音量', slider(s.note4.volume, 100, 'note4-volume', 'NOTE4 音量', id), '播报与音乐共用')}</div>`;
    };
    const own = state.screens.filter(s => s.note4);
    put('#screen-kind', layout(card('连接与声音', own.length ? own.map(row).join('') : empty('尚未添加 NOTE4。请点击页面顶部的“搜索屏幕”。'),
      {name: 'Mic', hint: '通过原厂固件的局域网接口连接，无需刷写固件'}), card('使用说明', `<ul class="plain-list">
        <li>原厂固件须为 3.7.2 或更高版本，设备与本机处于同一局域网。</li>
        <li>在设备“设置 → 网络同步”中启用“联网保持”，再搜索并添加。保持联网会增加耗电。</li>
        <li>按键功能显示在画面底部。按住确认键一秒后开始说话，松开结束。</li>
        <li>播放音乐时按住确认键会暂停，回答结束后继续。NOTE4 的扬声器为单声道。</li>
        <li>同时按住上、下键三秒返回原厂界面。此后不会自动重新连接，可在此处点击“连接”，或在设备“设置 → 网络同步”中选择“连接管理端”。</li>
      </ul>`, {name: 'BookMarked'})));
  },

  // --------------------------------------------------------------- browsers
  browser() {
    const address = appInfo?.addresses[0], link = `${esc(address)}/screen`;
    put('#screen-kind', card('平板与手机', !address ? empty('未检测到局域网地址，请检查网络连接。') : `<ol class="how">
        <li><b>打开地址</b><p class="note">在平板或手机的浏览器中打开以下地址。</p>
          <div class="line"><code>${link}</code>${button('复制', 'copy', `data-text="${link}"`)}</div></li>
        <li><b>添加屏幕</b><p class="note">该设备会出现在本页顶部，点击“添加”后开始显示。</p></li>
        <li><b>全屏显示</b><p class="note">第一次点击画面进入全屏，之后的点击等同于触摸屏幕。</p></li></ol>` +
      (state.app.lan ? '' : `<div class="line"><p class="note bad grow">局域网访问未启用，其他设备无法打开该地址。</p>
        ${button('启用', 'lan-on', '', 'primary')}</div>`), {name: 'Globe', hint: '任何带浏览器的设备都可作为屏幕'}));
  },
};

const screenData = s => `data-id="${esc(s.id)}" data-kind="${esc(s.kind)}" data-address="${esc(s.address)}"`;
const describeDevice = d => [`固件 ${d.firmware}`, wifiStates[d.state] || d.state, d.ssid, d.address].filter(Boolean).join(' · ');
/** The other computer a screen takes its pictures from, if it is not this one. */
function followsOther(d) {
  if (!d?.server || !appInfo?.addresses.length || appInfo.addresses.includes(d.server)) return '';
  return d.server.replace(/^http:\/\//, '');
}
const changeScreen = (id, change, message) => save({screens: state.config.screens.map(s => s.id === id ? {...s, ...change} : s)}, message);
const changeNote = (id, change, message) =>
  changeScreen(id, {note4: {...state.config.screens.find(s => s.id === id).note4, ...change}}, message);
const findScreens = (el, address) => busy(el, async () => {
  foundScreens = (await post('/api/screens', {operation: 'find', address})).found;
  pages.screens.found();
}, '正在搜索…');
lists.networks = () => [['', networks.map(n => [n.ssid, `${n.signal} dBm${n.secure ? '' : ' · 无密码'}`])]];
/** The screen restarts; from now on it needs a way in. */
async function wifiSaved(text) {
  usbScreen = null; wifiText = text;
  pages.screens.papers3();
  if (!state.app.lan) await changeApp({lan: true}, '已保存，并启用了局域网访问');
}
/** Ask the screen on the cable. A problem is shown below the fields. */
const wifiRequest = (el, label, data) => busy(el, async () => {
  try { return await post('/api/firmware/wifi', {port, ...data}); }
  catch (error) { wifiText = error.message; pages.screens.papers3(); }
}, label);

Object.assign(acts, {
  'lan-on': () => changeApp({lan: true}, '已启用'),
  'screen-kind': el => { kindShown = el.dataset.id; pages.screens.update(); pages.screens.watch(); },
  'screen-find': (el, event) =>
    event.type === 'submit' ? findScreens($('button', el), el.elements.address.value.trim()) : findScreens(el, ''),
  'screen-add': el => busy(el, async () => {
    const {id, kind, address} = el.dataset;
    await post('/api/screens', {operation: 'add', id, kind, address});
    kindShown = kind; pages.screens.update(); pages.screens.watch();
    toast('已添加，正在连接');
  }, '正在添加…'),
  'screen-name': el => changeScreen(el.dataset.id, {name: el.value.trim()}, '已保存'),
  'screen-show'(el) {
    const {id} = el.dataset;
    if (el.value !== 'main') return changeScreen(id, {show: el.value}, '已保存');
    // One that always showed the same page follows the remote again.
    const screens = state.config.screens.map(s => s.id === id && !['', 'own'].includes(s.show) ? {...s, show: ''} : s);
    return save({main_screen: id, screens}, '已设为主屏');
  },
  async 'screen-remove'(el) {
    const {id} = el.dataset, known = state.screens.find(s => s.id === id);
    if (known && !confirm(`移除“${screenName(known)}”？移除后不会自动重新出现，需要时可以再次搜索并添加。`)) return;
    await post('/api/screens', {operation: 'remove', id});
    toast(known ? '已移除' : '已忽略');
  },

  'note4-on': el => changeNote(el.dataset.id, {on: true}, '正在连接'),
  'note4-off': el => changeNote(el.dataset.id, {on: false}, '已断开，设备返回原厂界面'),
  'note4-speak': el => changeNote(el.dataset.id, {speak: !!el.value}),
  'note4-volume': el => changeNote(el.dataset.id, {volume: Number(el.value)}),

  'flash-port': el => { port = el.value; pages.screens.papers3(); },
  'flash-release': () => { document.activeElement.blur(); pages.screens.flash(); },
  'flash-refresh': el => busy(el, () => pages.screens.loadReleases(true)),
  async 'flash-file'(el) {
    const [file] = el.files;
    if (!file) return;
    const response = await fetch('/api/firmware/file', {method: 'POST', headers: {'Content-Type': 'application/octet-stream'}, body: file});
    const result = await response.json();
    if (!response.ok) throw new Error(result.error);
    ownFile = {name: file.name, version: result.version};
    pages.screens.flash();
  },
  'flash-file-clear': () => { ownFile = null; pages.screens.flash(); },
  async 'flash-start'() {
    const forget_settings = $('#forget').checked;
    if (forget_settings && !confirm('将清除设备上的 Wi-Fi 配置，之后需要重新配置。继续？')) return;
    wifiText = ''; usbScreen = null;
    await post('/api/firmware/flash', {port, release: ownFile ? '' : $('#release').value, forget_settings});
  },

  async 'wifi-scan'(el) {
    const r = await wifiRequest(el, '查找中…', {operation: 'scan'}), typed = $('#wifi [name=ssid]').value;
    if (!r) return;
    networks = r.networks;
    wifiText = networks.length ? `找到 ${networks.length} 个网络。` : '没有找到 2.4 GHz 网络。';
    pages.screens.wifi();
    const field = $('#wifi [name=ssid]');
    field.value = typed;
    if (networks.length) { field.focus(); return showList(field); }
  },
  async 'wifi-read'(el) {
    const r = await wifiRequest(el, '读取中…', {operation: 'info'});
    if (!r) return;
    usbScreen = r.device;
    wifiText = r.device ? describeDevice(r.device) : '屏幕没有回应，请先安装固件。';
    pages.screens.wifi();
    if (r.device?.ssid) $('#wifi [name=ssid]').value = r.device.ssid;
  },
  async 'wifi-here'(el) {
    const r = await wifiRequest(el, '正在切换…', {operation: 'save', ssid: usbScreen.ssid, password: '', server: appInfo.addresses[0]});
    if (r) return wifiSaved('屏幕正在重启，几秒后出现在“我的屏幕”中。');
  },
  async 'wifi-save'(form) {
    const {ssid, password} = form.elements, server = appInfo?.addresses[0];
    if (!server) throw new Error('未检测到局域网地址，请检查本机的网络连接。');
    if (!await wifiRequest($('.primary', form), '保存中…', {operation: 'save', ssid: ssid.value, password: password.value, server})) return;
    password.value = '';
    return wifiSaved('已写入。屏幕正在重启并连接 Wi-Fi，几秒后出现在“我的屏幕”中。');
  },
});
