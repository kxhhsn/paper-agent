'use strict';
// The program itself: network, sound, start, updates and its log.

let logLines = null, updateText = '';

pages.settings = {
  title: '设置', subtitle: '网络、声音、更新与日志',
  draw: () => `<div class="layout even"><div class="stack">
      ${card('网络访问', '<div id="set-network" class="settings"></div>', {name: 'Wifi'})}
      ${card('声音输出', '<div id="set-sound" class="settings"></div>', {name: 'Volume2'})}
    </div><div class="stack">
      ${card('应用程序', '<div id="set-desktop" class="settings"></div>', {name: 'Monitor'})}
      ${card('版本与更新', '<div id="set-version" class="settings"></div>', {name: 'RefreshCw'})}
    </div></div>
    ${card('运行日志', '<pre id="log" class="fill">正在读取…</pre>', {name: 'ScrollText', hint: '最近的运行信息，不包含密钥与录音', side: `<span class="line">${button('复制', 'log-copy')}${button(icon('RefreshCw') + '刷新', 'log-load')}</span>`})}`,
  enter() { loadApp(); this.log(); },
  async log() {
    try { logLines = (await get('/api/app/log')).lines; } catch (error) { return toast(error.message, true); }
    const el = $('#log');
    if (el) { el.textContent = logLines.join('\n') || '暂无日志。'; el.scrollTop = 1e9; }
  },
  update() {
    if (!appInfo) return;
    const {desktop, addresses, speakers} = appInfo, settings = appInfo.settings;
    const address = addresses[0];
    put('#set-network', toggle('局域网访问', settings.lan, 'data-change="app-switch" data-name="lan"', '允许屏幕通过 Wi-Fi 获取画面') +
      toggle('远程网页控制', settings.web_control, 'data-change="app-switch" data-name="web_control"', '允许同一网络中的其他设备打开控制页面，仅在可信网络中启用') +
      (address ? setting('本机地址', `<span class="line"><code>${esc(address)}</code>${button('复制', 'copy', `data-text="${esc(address)}"`)}</span>`) : '') +
      `<form class="setting" data-submit="app-port"><span class="grow"><strong>端口与主机名</strong><small>主机名可选，例如 paper.local</small></span><span class="line"><input name="port" type="number" min="1024" max="65535" value="${settings.port}" required aria-label="端口" style="width:96px"><input name="hosts" value="${esc(settings.allowed_hosts.join('、'))}" placeholder="主机名" spellcheck="false" aria-label="主机名" style="width:130px;flex:none"><button>保存</button></span></form>`);
    const known = speakers.some(s => s.name === settings.speaker) || !settings.speaker;
    put('#set-sound', setting('输出设备', `<select data-change="app-speaker" aria-label="输出设备">${options([['', '跟随系统'], ...speakers.map(s => [s.name, s.description + (s.default ? '（系统默认）' : '')]), ...(known ? [] : [[settings.speaker, settings.speaker + '（未连接）']])], settings.speaker)}</select>`, '从下一首歌开始生效') +
      setting('播报音量', `<span class="line" style="width:55%"><input type="range" min="0" max="200" step="5" value="${state.config.voice_volume}" data-input="volume-show" data-change="volume" aria-label="播报音量"><output data-volume style="min-width:44px;text-align:right">${state.config.voice_volume}%</output></span>`, '与音乐音量独立') +
      (speakers.every(s => s.name === 'auto_null') ? '<p class="note bad">未检测到音箱，音乐和语音播报无法输出。请连接音箱或在系统蓝牙设置中配对。</p>' : ''));
    put('#set-desktop', (isLocal ? toggle('开机自动启动', desktop.autostart, 'data-change="autostart"', '登录系统后在后台运行') : '') +
      (isLocal && !desktop.in_menu ? setting('应用菜单', button('添加', 'app-menu'), '尚未出现在系统的应用菜单中') : '') +
      `<div><strong>数据目录</strong><br><code>${esc(appInfo.data)}</code></div>` +
      (appInfo.chinese_font ? '' : '<p class="note bad">系统未安装中文字体，屏幕上的汉字无法显示。请安装 Noto Sans CJK 或文泉驿字体。</p>') +
      (isLocal ? setting('窗口与进程', `<span class="line">${button(icon('ExternalLink') + '在浏览器中打开', 'app-browse')}${button(icon('Power') + '退出', 'app-quit')}</span>`) : '<p class="note">开机启动与退出程序需在运行 Paper Agent 的电脑上操作。</p>'));
    put('#set-version', setting(`Paper Agent ${esc(appInfo.version)}`, button('检查更新', 'app-update'), updateText || '程序与固件均从 GitHub Releases 获取') +
      setting('GitHub 仓库', `<input data-change="app-repo" value="${esc(settings.firmware_repo || appInfo.repository || '')}" placeholder="用户名/paper-agent" spellcheck="false" aria-label="GitHub 仓库">`));
  },
};
const desktopAct = (action, more = {}) => post('/api/app/action', {action, ...more});
Object.assign(acts, {
  'app-switch'(el) {
    if (el.dataset.name === 'web_control' && el.checked && !confirm('启用后，同一网络中的任何设备都能查看和修改设置。继续？')) { el.checked = false; return; }
    return changeApp({[el.dataset.name]: el.checked});
  },
  'app-port': form => changeApp({port: +form.elements.port.value, allowed_hosts: form.elements.hosts.value.split(/[,，、\s]+/).filter(Boolean)}),
  'app-speaker': el => changeApp({speaker: el.value}),
  'app-repo': el => changeApp({firmware_repo: el.value.trim()}).then(() => { releases = null; }),
  async autostart(el) {
    const on = el.checked;
    try { await desktopAct('autostart', {on}); toast(on ? '下次登录时自动启动' : '已关闭自动启动'); } catch (error) { el.checked = !on; throw error; }
  },
  'app-menu': async () => { await desktopAct('add_to_menu'); toast('已添加到应用菜单'); await loadApp(); },
  'app-browse': () => desktopAct('browse'),
  'app-quit': () => { if (confirm('退出后屏幕将显示离线，遥控器和语音也会停用。确定退出？')) return desktopAct('quit'); },
  'app-update': el => busy(el, async () => {
    const list = (await post('/api/firmware/releases', {refresh: true})).releases, latest = list.find(r => !r.preview);
    updateText = !latest ? '仓库中没有正式版本' : latest.newer ? `发现新版本 ${esc(latest.version)}，<a href="${esc(latest.page)}" target="_blank" rel="noopener">查看下载页</a>` : '已是最新版本';
    drawPage();
  }, '正在查询…'),
  'log-load': el => busy(el, () => pages.settings.log()),
  'log-copy': () => copy((logLines || []).join('\n')),
  'volume-show': el => { for (const out of $$('[data-volume]')) out.textContent = el.value + '%'; },
  volume: el => save({voice_volume: +el.value}, ''),
});
