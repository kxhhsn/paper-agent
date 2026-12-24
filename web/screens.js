'use strict';
// Screens: names, what each of them shows, and installing the firmware.

const shows = [['', '同步显示'], ['own', '独立操作'], ['clock', '固定：时钟'], ['weather', '固定：天气'], ['assets', '固定：行情'], ['music', '固定：音乐']];
let cable = null, releases = null, releaseError = '', port = '', ownFile = null, cableTimer, networks = [], wifiText = '', usbScreen = null;
const boards = {papers3: 'PaperS3', m5paper: 'M5Paper'};
const phases = {downloading: '正在从 GitHub 下载', connecting: '正在连接', writing: '正在写入，请不要拔线', restarting: '正在重启设备'};
const wifiStates = {setup: '等待设置', connecting: '正在连接 Wi-Fi', offline: 'Wi-Fi 已连接，无法访问本机', online: '已连接'};

pages.screens = {
  title: '屏幕', subtitle: '显示设备、固件与网络配置',
  draw: () => `<div id="screen-lan"></div>` + layout(
    card('已连接的屏幕', '<div id="screen-list"></div>', {name: 'Tablet', hint: '同步显示的屏幕跟随遥控器，独立操作的屏幕只响应自身触摸'}) +
    card('固件安装与更新', '<div id="flash"></div>', {name: 'Usb', hint: '通过 USB 写入，支持 M5Stack PaperS3 与 M5Paper', id: 'flash-card'}),
    card('Wi-Fi 配置', '<div id="wifi"></div>', {name: 'Wifi', hint: '通过 USB 写入，也可按屏幕上的提示用手机配置'}) +
    card('平板与手机', '<div id="browser-screen" class="flow"></div>', {name: 'Globe', hint: '任何带浏览器的设备都可作为屏幕'})),
  enter() {
    this.watch(); if (!appInfo) loadApp(); if (!releases) this.loadReleases();
  },
  leave() { clearTimeout(cableTimer); },
  async watch() {
    clearTimeout(cableTimer);
    if (current !== 'screens') return;
    if (!document.hidden) {
      try { cable = await get('/api/firmware'); if (!cable.devices.some(d => d.port === port)) port = cable.devices[0]?.port || ''; this.flash(); this.wifi(); } catch { /* shown as disconnected already */ }
    }
    cableTimer = setTimeout(() => this.watch(), 2000);
  },
  devices() { this.watch(); },
  async loadReleases(refresh = false) {
    try { releases = (await post('/api/firmware/releases', {refresh})).releases; releaseError = ''; }
    catch (error) { releases = []; releaseError = error.message; }
    if (current === 'screens') this.flash();
  },
  update() {
    const list = state.screens;
    put('#screen-lan', state.app.lan ? '' : `<section class="card alert"><div class="grow"><h2>局域网访问未启用</h2><p>屏幕通过 Wi-Fi 从本机获取画面，启用后才能连接。</p></div>${button('启用', 'lan-on', '', 'primary')}</section>`);
    put('#screen-list', list.length ? `<ul class="rows">${list.map(s => {
      const about = [s.online ? '在线' : '离线', s.model && !s.id.startsWith('web-') ? s.model : '', s.firmware ? '固件 ' + s.firmware : '', s.battery != null ? `电量 ${s.battery}%` : '', s.signal != null ? `信号 ${s.signal > -60 ? '强' : s.signal > -75 ? '中' : '弱'}` : '', s.address].filter(Boolean).join(' · ');
      return `<li><span class="dot ${s.online ? 'on' : ''}"></span><span class="grow"><input class="bare" value="${esc(s.name)}" placeholder="${esc(screenName(s))}（点击命名）" maxlength="20" data-change="screen-name" data-id="${esc(s.id)}" aria-label="屏幕名称"><small>${esc(about)}</small></span>
        <select data-change="screen-show" data-id="${esc(s.id)}" aria-label="显示内容">${options(shows, s.show)}</select>${s.online ? '' : small('Trash2', '移除屏幕', 'screen-remove', `data-id="${esc(s.id)}"`)}</li>`;
    }).join('')}</ul>` : empty('暂无屏幕。安装固件并配置 Wi-Fi 后，屏幕会自动出现在这里。'));
    const address = appInfo?.addresses[0];
    put('#browser-screen', address ? `<div class="line"><code class="grow">${esc(address)}/screen</code>${button('复制', 'copy', `data-text="${esc(address)}/screen"`)}</div>
      ${state.app.lan ? '' : '<p class="note bad">请先启用局域网访问。</p>'}<p class="note">在该设备的浏览器中打开以上地址，点击画面进入全屏。</p>` : empty('未检测到局域网地址，请检查网络连接。'));
    this.flash(); this.wifi();
  },
  flash() {
    if (!cable) return put('#flash', spinner);
    const devices = cable.devices, job = state.firmware || {phase: 'idle'}, running = job.phase in phases;
    const board = devices.find(d => d.port === port);
    // Each model has a file of its own.
    const usable = (releases || []).filter(r => board ? r.firmware[board.board] : Object.keys(r.firmware).length), chosen = $('#release')?.value || usable.find(r => !r.preview)?.version || usable[0]?.version || '';
    const release = usable.find(r => r.version === chosen);
    const status = running ? `${phases[job.phase]}${job.phase === 'writing' || job.phase === 'downloading' ? ` ${job.percent}%` : '…'}` : job.phase === 'idle' ? '' : job.message;
    put('#flash', `<ol class="how"><li><b>连接设备</b>
        ${devices.length ? devices.map(d => `<label class="check"><input type="radio" name="port" value="${esc(d.port)}" data-change="flash-port" ${d.port === port ? 'checked' : ''}>${esc(d.name)} <small>${esc(d.port)}</small></label>`).join('') : '<p class="note">未检测到设备。请使用支持数据传输的 USB 线，并长按侧边按键开机。</p>'}
        ${devices.some(d => d.denied) ? `<p class="note bad">没有访问该串口的权限。</p>${isLocal ? button('授权', 'authorize') : ''}` : ''}</li>
      <li><b>选择固件</b>${ownFile ? `<p class="note ${board && ownFile.board !== board.board ? 'bad' : ''}">本地文件 ${esc(ownFile.name)}：适用于 ${boards[ownFile.board]}，${ownFile.version ? '版本 ' + esc(ownFile.version) : '未标明版本'}。${board && ownFile.board !== board.board ? '与已连接的型号不符。' : ''}</p>${button('改用 GitHub 版本', 'flash-file-clear')}`
        : `${usable.length ? `<div class="line"><select id="release" data-change="flash-release" class="grow">${options(usable.map((r, i) => [r.version, `${r.version}${i === 0 ? '（最新）' : ''}${r.preview ? '（测试版）' : ''} · ${r.published}`]), chosen)}</select>${small('RefreshCw', '重新获取', 'flash-refresh')}</div>${release?.notes ? `<details><summary>更新说明</summary><pre>${esc(release.notes)}</pre></details>` : ''}`
          : `<p class="note">${!releases ? '正在读取版本列表…' : esc(releaseError || (releases.length ? '已发布的版本中没有适用于该型号的固件。' : '仓库中没有已发布的固件。'))}</p>${releases ? `<details ${cable.repository ? '' : 'open'}><summary>GitHub 仓库</summary><form class="line" data-submit="flash-repo"><input name="repo" value="${esc(cable.repository || '')}" placeholder="用户名/paper-agent" spellcheck="false"><button>应用</button></form></details>` : ''}`}
        <label class="file">${icon('ArrowUpRight')}选择本地 .bin 文件<input type="file" accept=".bin" data-change="flash-file"></label>`}</li>
      <li><b>写入设备</b><label class="check"><input type="checkbox" id="forget">同时清除设备上的 Wi-Fi 配置</label>
        <button class="primary wide" data-act="flash-start" ${running || !port || board?.denied || !(ownFile ? ownFile.board === board?.board : chosen) ? 'disabled' : ''}>${running ? '正在安装…' : '安装固件'}</button>
        ${running ? `<div class="progress"><div style="width:${job.phase === 'writing' || job.phase === 'downloading' ? job.percent : 100}%"></div></div>` : ''}${status ? `<p class="note ${job.phase === 'failed' ? 'bad' : ''}" role="status">${esc(status)}</p>` : ''}</li></ol>`);
    if (job.phase === 'done' && job.device && !wifiText) { usbScreen = job.device; wifiText = describeDevice(usbScreen); this.wifi(); }
  },
  wifi() {
    put('#wifi', !port ? empty('通过 USB 连接屏幕后可在此配置。') : `<form class="stack" data-submit="wifi-save">
      <label class="field"><span>Wi-Fi 名称（仅支持 2.4 GHz）</span><span class="line"><input name="ssid" list="networks" required autocomplete="off" data-key="ssid"><datalist id="networks">${networks.map(n => `<option value="${esc(n.ssid)}">${n.signal} dBm${n.secure ? '' : ' · 无密码'}</option>`).join('')}</datalist>${button('查找', 'wifi-scan')}</span></label>
      <label class="field"><span>密码</span><input name="password" type="password" autocomplete="off" placeholder="${usbScreen?.ssid ? 'Wi-Fi 不变则留空' : ''}"></label>
      <label class="field"><span>服务器地址（本机）</span><input name="server" value="${esc(appInfo?.addresses[0] || '')}" spellcheck="false" required></label>
      <div class="line"><button class="primary">写入屏幕</button>${button('读取当前配置', 'wifi-read')}</div></form>`);
    const el = $('#wifi');
    let note = $('#wifi-note');
    if (!note) { note = document.createElement('p'); note.id = 'wifi-note'; note.className = 'note'; el.after(note); }
    const other = followsOther(usbScreen);
    note.innerHTML = esc(wifiText) + (other ? `<br>该屏幕当前连接到另一台电脑（${esc(other)}）。 ${button('改为本机', 'wifi-here')}` : '');
  },
};
const describeDevice = d => `${d.model ? d.model + ' · ' : ''}固件 ${d.firmware} · ${wifiStates[d.state] || d.state}${d.ssid ? ' · ' + d.ssid : ''}${d.address ? ' · ' + d.address : ''}`;
/** The other computer a screen takes its pictures from, if it is not this one. */
function followsOther(d) {
  if (!d?.server || !appInfo?.addresses.length || appInfo.addresses.includes(d.server)) return '';
  return d.server.replace(/^http:\/\//, '');
}
/** Keep a screen in the settings, with a change. */
function changeScreen(id, change, message) {
  const known = state.config.screens, old = known.find(s => s.id === id);
  const next = {id, name: '', show: '', ...old, ...change};
  return save({screens: old ? known.map(s => s.id === id ? next : s) : [...known, next]}, message);
}
/** The screen restarts; from now on it needs a way in. */
async function wifiSaved(text) {
  usbScreen = null; wifiText = text;
  pages.screens.wifi();
  if (!state.app.lan) await changeApp({lan: true}, '已保存，并启用了局域网访问');
}
async function wifiRequest(el, label, data) {
  return busy(el, async () => {
    try { return await post('/api/firmware/wifi', {port, ...data}); }
    catch (error) { wifiText = error.message; pages.screens.wifi(); }
  }, label);
}
Object.assign(acts, {
  'lan-on': () => changeApp({lan: true}, '已启用'),
  'screen-name': el => changeScreen(el.dataset.id, {name: el.value.trim()}, '已保存'),
  'screen-show': el => changeScreen(el.dataset.id, {show: el.value}, '已保存'),
  'screen-remove': el => save({screens: state.config.screens.filter(s => s.id !== el.dataset.id)}, '已移除').then(() => { state.screens = state.screens.filter(s => s.id !== el.dataset.id); drawPage(); }),
  'flash-port': el => { port = el.value; pages.screens.flash(); },
  'flash-release': () => { document.activeElement.blur(); pages.screens.flash(); },
  'flash-refresh': el => busy(el, () => pages.screens.loadReleases(true)),
  async 'flash-repo'(form) { await changeApp({firmware_repo: form.elements.repo.value.trim()}); releases = null; document.activeElement.blur(); pages.screens.watch(); return pages.screens.loadReleases(true); },
  async 'flash-file'(el) {
    const file = el.files[0];
    if (!file) return;
    const response = await fetch('/api/firmware/file', {method: 'POST', headers: {'Content-Type': 'application/octet-stream'}, body: file});
    const result = await response.json();
    if (!response.ok) throw new Error(result.error);
    ownFile = {name: file.name, version: result.version, board: result.board};
    pages.screens.flash();
  },
  'flash-file-clear': () => { ownFile = null; pages.screens.flash(); },
  async 'flash-start'() {
    const forget_settings = $('#forget').checked;
    if (forget_settings && !confirm('将清除设备上的 Wi-Fi 与服务器地址，之后需要重新配置。继续？')) return;
    wifiText = ''; usbScreen = null;
    await post('/api/firmware/flash', {port, release: ownFile ? '' : $('#release').value, forget_settings});
  },
  'wifi-scan': async el => { const r = await wifiRequest(el, '查找中…', {operation: 'scan'}); if (r) { networks = r.networks; wifiText = networks.length ? `找到 ${networks.length} 个网络，点输入框选择。` : '没有找到 2.4 GHz 网络。'; const ssid = $('#wifi [name=ssid]').value; pages.screens.wifi(); $('#wifi [name=ssid]').value = ssid; } },
  'wifi-read': async el => { const r = await wifiRequest(el, '读取中…', {operation: 'info'}); if (r) { usbScreen = r.device; wifiText = r.device ? describeDevice(r.device) : '屏幕没有回应。旧固件不支持这个功能，请先安装新固件。'; pages.screens.wifi(); if (r.device?.ssid) $('#wifi [name=ssid]').value = r.device.ssid; } },
  async 'wifi-here'(el) {
    const r = await wifiRequest(el, '正在切换…', {operation: 'save', ssid: usbScreen.ssid, password: '', server: appInfo.addresses[0]});
    if (r) return wifiSaved('屏幕正在重启，几秒后会出现在上面。');
  },
  async 'wifi-save'(form) {
    const f = form.elements;
    const r = await wifiRequest($('.primary', form), '保存中…', {operation: 'save', ssid: f.ssid.value, password: f.password.value, server: f.server.value.trim()});
    if (!r) return;
    f.password.value = '';
    return wifiSaved('已保存，屏幕正在重启并连接 Wi-Fi。');
  },
});
