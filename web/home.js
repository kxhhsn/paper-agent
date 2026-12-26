'use strict';
// Overview: what is connected, what the screens show, a remote to click on,
// and a question box.

/** The screen whose picture is shown; the main one until another was chosen. */
let chosenScreen = null, shownScreen = '';
let shownFrame = '';
let lastTalk = null;

const screenModel = screen => ({note4: 'NOTE4', browser: '浏览器屏幕'})[screen.kind] || 'PaperS3';
/** Its own name, or the model, with a number if there are several. */
function screenName(screen) {
  const same = state.screens.filter(s => screenModel(s) === screenModel(screen)), at = same.findIndex(s => s.id === screen.id);
  return screen.name || screenModel(screen) + (at > 0 ? ` ${at + 1}` : '');
}
/** Whether no screen needs a way into this computer; a NOTE4 is called by it. */
const onlyNotes = () => state.screens.length > 0 && state.screens.every(s => s.note4);
const sendAction = action => post('/api/action', {action, screen: shownScreen});

/** The model that answers, how it runs, and whether it can be used. */
function aiSummary() {
  const c = state.config, {loaded_bytes: loaded} = state.model_memory, running = loaded != null;
  if (c.ai_provider === 'online') return [c.online_model, state.online_key_configured ? '在线服务' : '未填写密钥', state.online_key_configured];
  const memory = loaded ? ` · 占用 ${(loaded / 2 ** 30).toFixed(1)} GiB` : '';
  return [c.text_model, running ? `本机 Ollama${memory}` : '本机 Ollama 未运行', running];
}

/** A key of the remote on the page: a sign, or a sign above its name. */
const padKey = (action, sign, label, more = '') =>
  `<button data-act="press" data-action="${action}" aria-label="${label}" title="${label}" ${more}>${icon(sign)}</button>`;
const namedKey = (action, sign, label) => `<button data-act="press" data-action="${action}">${icon(sign)}${label}</button>`;
const pad = () => `<div class="dial">${padKey('up', 'ChevronUp', '上')}${padKey('left', 'ChevronLeft', '左')}
    <button data-act="press" data-action="confirm" class="ok">确认</button>
    ${padKey('right', 'ChevronRight', '右')}${padKey('down', 'ChevronDown', '下')}</div>
  <div class="keys big">${namedKey('back', 'Undo2', '返回')}${namedKey('home', 'House', '首页')}${namedKey('menu', 'Menu', '菜单')}</div>
  <div class="keys">${padKey('volume_down', 'Volume1', '减小音量')}${padKey('mute', 'VolumeX', '静音')}
    ${padKey('volume_up', 'Volume2', '增大音量')}</div>
  <div class="keys">${padKey('music_previous', 'SkipBack', '上一首')}${padKey('music_toggle', 'Play', '播放或暂停', 'id="pad-play"')}
    ${padKey('music_next', 'SkipForward', '下一首')}</div>
  <h3>快捷打开</h3>
  <div class="keys five big">${namedKey('open_assets', 'ChartNoAxesCombined', '行情')}${namedKey('open_weather', 'CloudSun', '天气')}
    ${namedKey('open_music', 'Music4', '音乐')}${namedKey('open_calendar', 'CalendarDays', '日历')}${namedKey('open_clock', 'Clock', '时钟')}</div>`;

pages.home = {
  title: '概览', subtitle: '设备状态、实时画面与快捷控制',
  draw: () => `<section class="card guide" id="guide" hidden></section>
    <div class="tiles" id="home-tiles"></div>
    <div class="layout with-pad">
      ${card('实时画面', `<div class="stage"><div class="device">
        <img id="preview" alt="屏幕当前显示的画面" draggable="false"></div></div>`, {name: 'Monitor', hint: '点击画面等同于触摸屏幕', kind: 'preview',
    side: `<div id="screen-tabs" class="tabs"></div>${small('Maximize', '全屏查看', 'full-preview')}`})}
      ${card('虚拟遥控器', pad(), {name: 'Remote', hint: '也可使用键盘方向键和回车', kind: 'pad'})}
    </div>
    ${card('对话', `<form class="line" data-submit="talk">
        <input name="text" maxlength="500" placeholder="输入问题，例如：明天上海会下雨吗" autocomplete="off">
        <button class="primary">${icon('Send')}发送</button></form><div id="talk"></div>`,
    {name: 'MessageSquareText', hint: '与语音提问的处理流程相同，回答由电脑播报'})}`,
  update() {
    // Those that show something else than the main one, or show it differently.
    const screens = state.screens.filter(s => s.main || s.show || s.note4).sort((a, b) => b.main - a.main);
    shownScreen = (screens.find(s => s.id === chosenScreen) || screens[0])?.id || '';
    $('.device').classList.toggle('note4', Boolean(this.note4()));
    const tab = s => `<button data-act="show-screen" data-id="${esc(s.id)}" aria-pressed="${s.id === shownScreen}">
      ${esc(screenName(s))}${s.main ? '（主屏）' : ''}</button>`;
    put('#screen-tabs', screens.length > 1 ? screens.map(tab).join('') : '');
    this.picture();
    put('#pad-play', icon(state.music.playing ? 'Pause' : 'Play'));
    this.talk();
    this.tiles();
    this.guide();
  },
  leave() { document.body.classList.remove('full-preview'); },
  /** The shown screen, if it is one without touch. */
  note4: () => state.screens.find(s => s.id === shownScreen && s.note4),
  picture() {
    // Only the picture of the main screen has a number. Others may change
    // without it, so look again with every message that arrives.
    const main = !shownScreen || state.screens.find(s => s.id === shownScreen).main && !this.note4();
    const frame = main ? `main-${state.frame}` : `${shownScreen}-${Date.now()}`;
    if (frame === shownFrame && $('#preview').src) return;
    shownFrame = frame;
    $('#preview').src = `/api/preview.png?screen=${encodeURIComponent(shownScreen)}&v=${encodeURIComponent(frame)}`;
  },
  talk() {
    if (state.talk) lastTalk = state.talk;
    const talk = state.talk || lastTalk;
    put('#talk', !talk ? '' : `<div class="talk">${state.talk ? `<span class="badge on">${esc(talk.title)}</span>` : ''}
      <p class="you">${esc(talk.user)}</p><p>${esc(talk.reply)}</p>${state.talk
      ? button('停止播报', 'press', 'data-action="stop_talking"')
      : button(icon('Volume2') + '重新播报', 'press', 'data-action="repeat_answer"')}</div>`);
  },
  tiles() {
    const online = state.screens.filter(s => s.online), {remotes, music: m} = state, [model, how, ready] = aiSummary();
    const connected = remotes.filter(r => r.connection === '已连接' || ['taken', 'shared'].includes(r.key_state));
    // The charge is only shown while there is one device it can belong to.
    const charge = devices => devices.length === 1 && devices[0].battery != null ? `电量 ${devices[0].battery}%` : '';
    const screens = state.waiting.length ? '有新屏幕' : !online.length ? '未连接' : charge(online) || `${online.length} 块在线`;
    const keys = !remotes.length ? '未添加' : !connected.length ? '休眠中' : charge(connected) || '已连接';
    const playing = m.playing ? '正在播放' : m.paused ? '已暂停' : '未播放';
    const tile = (page, name, tone, title, text, on) => `<button class="tile" data-act="go" data-to="${page}">
      <span class="tile-icon ${tone}">${icon(name)}</span><span><small>${esc(title)}</small><strong>${esc(text)}</strong></span>
      <span class="dot ${on ? 'on' : ''}"></span></button>`;
    put('#home-tiles',
      tile('screens', 'Tablet', '', `屏幕 · ${screens}`, online.map(screenName).join('、') || '等待屏幕连接', online.length) +
      tile('remotes', 'Bluetooth', 'blue', `遥控器 · ${keys}`,
        state.config.remotes.map(r => r.name).filter(Boolean).join('、') || '添加遥控器', connected.length) +
      tile('music', 'Music4', 'orange', `音乐 · ${playing}`, m.title || `本地 ${state.library.count} 首`, m.playing) +
      tile('ai', 'Bot', 'green', `AI 模型 · ${how}`, model, ready));
  },
  guide() {
    const el = $('#guide'), c = state.config;
    const steps = [
      ['screens', '添加屏幕', '搜索 PaperS3、NOTE4，或使用平板', state.screens.length > 0],
      ['settings', '开启局域网访问', '屏幕通过 Wi-Fi 获取画面', state.app.lan || onlyNotes()],
      ['remotes', '添加遥控器', '先在系统蓝牙中配对', c.remotes.length > 0],
      ['ai', '配置 AI 模型', '在线服务或本机 Ollama', aiSummary()[2]],
    ];
    el.hidden = state.app.guide_hidden || steps.every(s => s[3]);
    if (el.hidden) return;
    const step = ([to, title, help, done]) => `<li class="${done ? 'done' : ''}"><button data-act="go" data-to="${to}">
      <strong>${title}</strong><small>${done ? '已完成' : help}</small></button></li>`;
    put(el, `<header><span class="card-icon">${icon('ListChecks')}</span>
      <div class="grow"><h2>快速开始</h2><p>按需完成以下步骤，顺序不限</p></div>${button('不再显示', 'hide-guide')}</header>
      <ol>${steps.map(step).join('')}</ol>`);
  },
};
Object.assign(acts, {
  press: el => sendAction(el.dataset.action),
  'show-screen': el => { chosenScreen = el.dataset.id; pages.home.update(); },
  'full-preview': () => document.body.classList.toggle('full-preview'),
  'hide-guide': () => changeApp({guide_hidden: true}, '已隐藏'),
  async talk(form) {
    const field = form.elements.text, text = field.value.trim();
    if (!text) return;
    await post('/api/talk', {text});
    field.value = '';
  },
});
document.addEventListener('click', event => {
  if (event.target.id !== 'preview') return;
  if (pages.home.note4()) return toast('NOTE4 没有触摸屏，请使用虚拟遥控器操作。');
  const box = event.target.getBoundingClientRect();
  const at = (value, start, size, count) => Math.min(count - 1, Math.max(0, Math.round((value - start) * count / size)));
  const x = at(event.clientX, box.left, box.width, 960), y = at(event.clientY, box.top, box.height, 540);
  post('/api/preview/touch', {screen: shownScreen, x, y}).catch(error => toast(error.message, true));
});
const arrows = {ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'confirm', Backspace: 'back'};
document.addEventListener('keydown', event => {
  if (event.key === 'Escape') document.body.classList.remove('full-preview');
  if (current !== 'home' || !arrows[event.key] || event.target.closest('input, textarea, select, button, a, dialog')) return;
  event.preventDefault();
  sendAction(arrows[event.key]).catch(error => toast(error.message, true));
});
