'use strict';
// The program itself: network, sound, start, updates and its log.

let logLines = null, newest = null;
const updating = {downloading: '正在下载安装包', installing: '正在安装，请在本机输入密码确认'};

pages.settings = {
  title: '设置', subtitle: '网络、声音、更新与日志',
  draw: () => `<div class="layout even"><div class="stack">
      ${card('网络访问', '<div id="set-network" class="settings"></div>', {name: 'Wifi'})}
      ${card('声音输出', '<div id="set-sound" class="settings"></div>', {name: 'Volume2'})}
    </div><div class="stack">
      ${card('应用程序', '<div id="set-desktop" class="settings"></div>', {name: 'Monitor'})}
      ${card('版本与更新', '<div id="set-version" class="settings"></div>', {name: 'RefreshCw'})}
    </div></div>
    ${card('运行日志', '<pre id="log" class="fill">正在读取…</pre>', {name: 'ScrollText', hint: '最近的运行信息，不包含密钥与录音',
    side: `<span class="line">${button('复制', 'log-copy')}${button(icon('RefreshCw') + '刷新', 'log-load')}</span>`})}`,
  enter() { loadApp(); this.log(); },
  async log() {
    try { logLines = (await get('/api/app/log')).lines; } catch (error) { return toast(error.message, true); }
    const el = $('#log');
    if (el) { el.textContent = logLines.join('\n') || '暂无日志。'; el.scrollTop = 1e9; }
  },
  update() {
    if (!appInfo) return;
    this.network(appInfo); this.sound(appInfo); this.desktop(appInfo); this.version(appInfo);
  },
  network({settings: s, addresses: [address], password}) {
    const link = address && `<span class="line"><code>${esc(address)}</code>${button('复制', 'copy', `data-text="${esc(address)}"`)}</span>`;
    // Without a desktop there is no other way to this page than the network.
    const ways = s.server ? '' : toggle('局域网访问', s.lan, 'data-change="app-switch" data-name="lan"', '允许屏幕通过 Wi-Fi 获取画面') +
      toggle('远程网页控制', s.web_control, 'data-change="app-switch" data-name="web_control"',
        '允许同一网络中的其他设备打开控制页面，仅在可信网络中启用');
    const change = button(password ? '修改' : '设置', 'password') + (isLocal || !password ? '' : button('退出登录', 'sign-out'));
    put('#set-network', ways + (link ? setting(s.server ? '访问地址' : '本机地址', link) : '') +
      (s.web_control ? setting('访问密码', `<span class="line">${change}</span>`, password ? '其他设备打开控制页面时需要输入'
        : '尚未设置，同一网络中的任何设备都能打开控制页面') : '') +
      `<details class="more"><summary>高级：端口与主机名</summary><form class="line" data-submit="app-port">
        <label class="field"><span>端口</span><input name="port" type="number" min="1024" max="65535" value="${s.port}" required></label>
        <label class="field grow"><span>主机名（可选）</span>
          <input name="hosts" value="${esc(s.allowed_hosts.join('、'))}" placeholder="例如 paper.local" spellcheck="false"></label>
        <button>保存</button></form></details>`);
  },
  sound({settings, speakers}) {
    const chosen = settings.speaker, list = speakers.map(s => [s.name, s.description + (s.default ? '（系统默认）' : '')]);
    if (chosen && !speakers.some(s => s.name === chosen)) list.push([chosen, chosen + '（未连接）']);
    put('#set-sound', setting('输出设备', `<select data-change="app-speaker" aria-label="输出设备">
        ${options([['', '跟随系统'], ...list], chosen)}</select>`, '电脑播放音乐和播报回答时使用') +
      setting('播报音量', slider(state.config.voice_volume, 200, 'volume', '播报音量'), '与音乐音量独立，100% 与音乐响度接近') +
      (speakers.some(s => s.name !== 'auto_null') ? '' : `<p class="note bad">${settings.server
        ? '这台主机没有声音输出。添加 NOTE4 后，可以由它播放音乐与语音。'
        : '未检测到音箱，音乐和语音播报无法输出。请连接音箱或在系统蓝牙设置中配对。'}</p>`));
  },
  desktop({desktop, data, chinese_font: font, settings: {server, time_zone: zone}, system_zone: own, time}) {
    const buttons = button(icon('ExternalLink') + '在浏览器中打开', 'app-browse') + button(icon('Power') + '退出', 'app-quit');
    const again = desktop.service ? setting('系统服务', button(icon('RefreshCw') + '重新启动', 'app-restart'), '开机后自动运行') : '';
    // On a desktop the user has told the system long ago.
    const times = () => setting('时区', chooser('zones', `value="${esc(zone || own)}" data-change="app-zone" aria-label="时区"`),
      `现在是 ${esc(time)}${zone ? '' : '，与主机相同'}`);
    if (server) return put('#set-desktop', again + times() + `<div><strong>数据目录</strong><br><code>${esc(data)}</code></div>` + noFont(font));
    put('#set-desktop', (isLocal ? toggle('开机自动启动', desktop.autostart, 'data-change="autostart"', '登录系统后在后台运行') : '') +
      (isLocal && !desktop.in_menu ? setting('应用菜单', button('添加', 'app-menu'), '尚未出现在系统的应用菜单中') : '') +
      `<div><strong>数据目录</strong><br><code>${esc(data)}</code></div>` + noFont(font) +
      (isLocal ? setting('窗口与进程', `<span class="line">${buttons}</span>`)
        : '<p class="note">开机启动与退出程序需在运行 Paper Agent 的电脑上操作。</p>'));
  },
  version({version, upgrades, repository, settings: {server}}) {
    const job = state.update || {phase: 'idle'}, running = job.phase in updating, loading = job.phase === 'downloading';
    const about = !newest ? '程序与固件均从 GitHub Releases 获取' : !newest.version ? newest.text : !newest.newer ? '已是最新版本'
      : `发现新版本 ${esc(newest.version)}，<a href="${esc(newest.page)}" target="_blank" rel="noopener">查看更新说明</a>`;
    const check = button('检查更新', 'app-check');
    const act = !newest?.newer || server ? check
      : isLocal && newest.package ? button(upgrades ? '下载并安装' : '下载安装包', 'app-update', running ? 'disabled' : '', 'primary')
        : newest.link ? `<a class="button" href="${esc(newest.link)}">下载安装包</a>` : check;
    const text = running ? `${updating[job.phase]}${loading ? ` ${job.percent}%` : ''}` : job.message;
    put('#set-version', setting(`Paper Agent ${esc(version)}`, act, about) +
      (running || ['done', 'failed'].includes(job.phase) ? `<div>
        ${running ? `<div class="progress"><div style="width:${job.percent}%"></div></div>` : ''}
        <p class="note ${job.phase === 'failed' ? 'bad' : ''}" role="status">${esc(text)}</p></div>` : '') +
      (server && newest?.newer ? `<div><strong>更新方法</strong>
        <p class="note">在主机上重新运行安装命令，设置与数据会保留。</p>${command(installer())}</div>` : '') +
      `<div>${mirrorSetting()}</div>` +
      setting('GitHub 仓库', `<a href="https://github.com/${esc(repository)}" target="_blank" rel="noopener">${esc(repository)}</a>`));
  },
};
const noFont = font => font ? '' : '<p class="note bad">系统未安装中文字体，屏幕上的汉字无法显示。请安装 Noto Sans CJK 或文泉驿字体。</p>';
/** What somebody types on a computer without a desktop, with a button that copies it. */
const command = text => `<div class="line"><code class="grow">${esc(text)}</code>${button('复制', 'copy', `data-text="${esc(text)}"`)}</div>`;
function installer() {
  const address = `https://github.com/${appInfo.repository}/releases/latest/download/install-server.sh`, {mirror} = appInfo.settings;
  return `curl -fsSL ${mirror ? `${mirror}/` : ''}${address} | sudo bash`;
}
/** The way downloads take. It stands beside the firmware as well. */
function mirrorSetting() {
  const {mirror} = appInfo.settings;
  return toggle('镜像加速', !!mirror, 'data-change="app-mirror-on"', '下载程序与固件时使用，下载后核对校验值') +
    (mirror ? `<form class="line" data-submit="app-mirror">
      <input name="mirror" value="${esc(mirror)}" spellcheck="false" aria-label="镜像地址" required><button>保存</button></form>` : '');
}
/** With another way the list of versions may become readable. */
async function changeMirror(mirror, message) {
  await changeApp({mirror}, message);
  releases = null;
  if (current === 'screens') return pages.screens.loadReleases();
}
const desktopAct = (action, more = {}) => post('/api/app/action', {action, ...more});
lists.zones = () => [['', Intl.supportedValuesOf('timeZone').map(name => [name])]];
Object.assign(acts, {
  'app-zone': el => changeApp({time_zone: el.value.trim() === appInfo.system_zone ? '' : el.value.trim()}),
  'app-switch'(el) {
    if (el.dataset.name === 'web_control' && el.checked && !confirm('启用后，同一网络中的任何设备都能查看和修改设置。继续？')) {
      el.checked = false;
      return;
    }
    return changeApp({[el.dataset.name]: el.checked});
  },
  password() {
    const asks = appInfo.password && !isLocal, gone = appInfo.password && isLocal && !appInfo.settings.server;
    const field = (name, label, use) => `<label class="field"><span>${label}</span>
      <input name="${name}" type="password" maxlength="100" autocomplete="${use}" required></label>`;
    openDialog(appInfo.password ? '修改访问密码' : '设置访问密码', `<form class="stack" data-submit="password-save">
      ${asks ? field('old', '现在的密码', 'current-password') : ''}
      ${field('password', '新密码（至少 8 个字符）', 'new-password')}${field('again', '再次输入新密码', 'new-password')}
      <p class="note">保存后，其他设备需要用新密码重新登录。</p>
      <div class="line">${gone ? button('取消密码', 'password-none') : ''}<span class="grow"></span><button class="primary">保存</button></div></form>`);
  },
  async 'password-save'(form) {
    const {old, password, again} = form.elements;
    if (password.value !== again.value) throw new Error('两次输入的新密码不一致。');
    await post('/api/login/password', {old: old?.value, password: password.value});
    closeDialog(); toast('访问密码已保存');
    await loadApp();
  },
  async 'password-none'() {
    if (!confirm('取消后，同一网络中的任何设备都能打开控制页面。继续？')) return;
    await post('/api/login/password', {password: ''});
    closeDialog(); toast('已取消访问密码');
    await loadApp();
  },
  async 'sign-out'() { await post('/api/login/leave'); location.reload(); },
  async 'app-restart'(el) {
    if (!confirm('重新启动时，屏幕和音乐会中断几秒。继续？')) return;
    await busy(el, () => desktopAct('restart'), '正在重新启动…');
  },
  'app-port'(form) {
    const {port, hosts} = form.elements;
    return changeApp({port: +port.value, allowed_hosts: hosts.value.split(/[,，、\s]+/).filter(Boolean)});
  },
  'app-speaker': el => changeApp({speaker: el.value}),
  'app-mirror': form => changeMirror(form.elements.mirror.value.trim()),
  'app-mirror-on': el => changeMirror(el.checked ? appInfo.mirror : '', el.checked ? '已启用镜像加速' : '已关闭，将直接从 GitHub 下载'),
  async autostart(el) {
    const on = el.checked;
    try { await desktopAct('autostart', {on}); toast(on ? '下次登录时自动启动' : '已关闭自动启动'); }
    catch (error) { el.checked = !on; throw error; }
  },
  'app-menu': async () => { await desktopAct('add_to_menu'); toast('已添加到应用菜单'); await loadApp(); },
  'app-browse': () => desktopAct('browse'),
  'app-quit': () => { if (confirm('退出后屏幕将显示离线，遥控器和语音也会停用。确定退出？')) return desktopAct('quit'); },
  'app-check': el => busy(el, async () => {
    releases = (await post('/api/releases', {refresh: true})).releases;
    newest = releases.find(r => !r.preview) || {text: '尚未发布正式版本'};
    drawPage();
  }, '正在查询…'),
  'app-update': el => busy(el, () => post('/api/app/update')),
  'log-load': el => busy(el, () => pages.settings.log()),
  'log-copy': () => copy((logLines || []).join('\n')),
  volume: el => save({voice_volume: +el.value}, ''),
});
