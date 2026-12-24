'use strict';
// Overview: what is connected, what the screens show, a remote to click on,
// and a question box.

let shownScreen = '';
let shownFrame = '';
let lastTalk = null;

const screenModel = screen => screen.id.startsWith('web-') ? '浏览器屏幕' : screen.model || 'PaperS3';
/** Its own name, or the model, with a number if there are several. */
function screenName(screen) {
  const same = state.screens.filter(s => screenModel(s) === screenModel(screen)), at = same.findIndex(s => s.id === screen.id);
  return screen.name || screenModel(screen) + (at > 0 ? ` ${at + 1}` : '');
}
const sendAction = action => post('/api/action', {action, screen: shownScreen});

function aiSummary() {
  const c = state.config;
  if (c.ai_provider === 'online') return [c.online_model, state.online_key_configured ? '在线服务' : '未填写密钥', state.online_key_configured];
  const running = state.model_memory.loaded_bytes != null, loaded = state.model_memory.loaded_bytes;
  return [c.text_model, running ? `本机 Ollama${loaded ? ` · 占用 ${(loaded / 2 ** 30).toFixed(1)} GiB` : ''}` : '本机 Ollama 未运行', running];
}

const pressKey = (action, label, name = '') => `<button data-act="press" data-action="${action}" aria-label="${label}" title="${label}">${name ? icon(name) : ''}${label}</button>`;
pages.home = {
  title: '概览', subtitle: '设备状态、实时画面与快捷控制',
  draw: () => `
    <section class="card guide" id="guide" hidden></section>
    <div class="tiles" id="home-tiles"></div>
    <div class="layout with-pad">
      ${card('实时画面', '<div class="stage"><div class="device"><img id="preview" alt="屏幕当前显示的画面" draggable="false"></div></div>', {name: 'Monitor', hint: '点击画面等同于触摸屏幕', kind: 'preview',
        side: `<div id="screen-tabs" class="tabs"></div>${small('Maximize', '全屏查看', 'full-preview')}`})}
      ${card('虚拟遥控器', `<div class="dial">
          <button data-act="press" data-action="up" aria-label="上">${icon('ChevronUp')}</button>
          <button data-act="press" data-action="left" aria-label="左">${icon('ChevronLeft')}</button>
          <button data-act="press" data-action="confirm" class="ok">确认</button>
          <button data-act="press" data-action="right" aria-label="右">${icon('ChevronRight')}</button>
          <button data-act="press" data-action="down" aria-label="下">${icon('ChevronDown')}</button>
        </div>
        <div class="keys four big">${pressKey('back', '返回', 'Undo2')}${pressKey('home', '首页', 'House')}${pressKey('menu', '菜单', 'Menu')}${pressKey('music_source', '音源', 'ListMusic')}</div>
        <div class="keys">
          <button data-act="press" data-action="volume_down" aria-label="减小音量" title="减小音量">${icon('Volume1')}</button>
          <button data-act="press" data-action="mute" aria-label="静音" title="静音">${icon('VolumeX')}</button>
          <button data-act="press" data-action="volume_up" aria-label="增大音量" title="增大音量">${icon('Volume2')}</button>
        </div>
        <div class="keys">
          <button data-act="press" data-action="music_previous" aria-label="上一首" title="上一首">${icon('SkipBack')}</button>
          <button data-act="press" data-action="music_toggle" aria-label="播放或暂停" title="播放或暂停" id="pad-play">${icon('Play')}</button>
          <button data-act="press" data-action="music_next" aria-label="下一首" title="下一首">${icon('SkipForward')}</button>
        </div>
        <h3>快捷打开</h3><div class="keys four big">${pressKey('open_assets', '行情', 'ChartNoAxesCombined')}${pressKey('open_weather', '天气', 'CloudSun')}${pressKey('open_music', '音乐', 'Music4')}${pressKey('open_clock', '时钟', 'Clock')}</div>`,
        {name: 'Remote', hint: '也可使用键盘方向键和回车', kind: 'pad'})}
    </div>
    ${card('对话', `<form class="line" data-submit="talk"><input name="text" maxlength="500" placeholder="输入问题，例如：明天上海会下雨吗" autocomplete="off"><button class="primary">${icon('Send')}发送</button></form><div id="talk"></div>`,
      {name: 'MessageSquareText', hint: '与语音提问的处理流程相同，回答通过音箱播报'})}`,
  update() {
    const screens = state.screens.filter(s => s.show);
    if (!screens.some(s => s.id === shownScreen)) shownScreen = '';
    put('#screen-tabs', screens.length ? [['', '共用画面'], ...screens.map(s => [s.id, screenName(s)])].map(([id, name]) =>
      `<button data-act="show-screen" data-id="${esc(id)}" aria-pressed="${id === shownScreen}">${esc(name)}</button>`).join('') : '');
    this.picture();
    put('#pad-play', icon(state.music.playing ? 'Pause' : 'Play'));
    this.talk();
    this.tiles();
    this.guide();
  },
  leave() { document.body.classList.remove('full-preview'); },
  picture() {
    // A fixed screen changes without the shared picture; look again with
    // every message that arrives.
    const frame = shownScreen ? `${shownScreen}-${Date.now()}` : `shared-${state.frame}`;
    if (frame === shownFrame && $('#preview').src) return;
    shownFrame = frame;
    $('#preview').src = `/api/preview.png?screen=${encodeURIComponent(shownScreen)}&v=${encodeURIComponent(frame)}`;
  },
  talk() {
    if (state.talk) lastTalk = state.talk;
    const talk = state.talk || lastTalk;
    put('#talk', !talk ? '' : `<div class="talk">${state.talk ? `<span class="badge on">${esc(talk.title)}</span>` : ''}
      <p class="you">${esc(talk.user)}</p><p>${esc(talk.reply)}</p>
      ${state.talk ? button('停止播报', 'press', 'data-action="stop_talking"') : button(icon('Volume2') + '重新播报', 'press', 'data-action="repeat_answer"')}</div>`);
  },
  tiles() {
    const online = state.screens.filter(s => s.online), remotes = state.remotes, m = state.music;
    const [model, how, ready] = aiSummary();
    const battery = online.length === 1 && online[0].battery != null ? `屏幕 · 电量 ${online[0].battery}%` : online.length ? `屏幕 · ${online.length} 块在线` : '屏幕 · 未连接';
    const connected = remotes.filter(r => r.connection === '已连接' || r.key_state === 'taken' || r.key_state === 'shared');
    const charge = connected.length === 1 && connected[0].battery != null ? ` · 电量 ${connected[0].battery}%` : '';
    const tile = (page, name, tone, title, text, on) => `<button class="tile" data-act="go" data-to="${page}"><span class="tile-icon ${tone}">${icon(name)}</span>
      <span><small>${esc(title)}</small><strong>${esc(text)}</strong></span><span class="dot ${on ? 'on' : ''}"></span></button>`;
    put('#home-tiles',
      tile('screens', 'Tablet', '', battery, online.length ? online.map(s => screenName(s)).join('、') : '等待屏幕连接', online.length) +
      tile('remotes', 'Bluetooth', 'blue', `遥控器${!remotes.length ? ' · 未添加' : connected.length ? charge || ' · 已连接' : ' · 休眠中'}`, state.config.remotes.map(r => r.name).filter(Boolean).join('、') || '添加遥控器', connected.length) +
      tile('music', 'Music4', 'orange', `音乐 · ${m.playing ? '正在播放' : m.paused ? '已暂停' : '未播放'}`, m.title || `本地 ${state.library.count} 首`, m.playing) +
      tile('ai', 'Bot', 'green', `AI 模型 · ${how}`, model, ready));
  },
  guide() {
    const el = $('#guide'), c = state.config;
    const steps = [
      ['screens', '连接屏幕', 'USB 安装固件，或使用平板', state.screens.length > 0],
      ['settings', '开启局域网访问', '屏幕通过 Wi-Fi 获取画面', state.app.lan],
      ['remotes', '添加遥控器', '先在系统蓝牙中配对', c.remotes.length > 0],
      ['ai', '配置 AI 模型', '在线服务或本机 Ollama', aiSummary()[2]],
    ];
    el.hidden = state.app.guide_hidden || steps.every(s => s[3]);
    if (el.hidden) return;
    put(el, `<header><span class="card-icon">${icon('ListChecks')}</span><div class="grow"><h2>快速开始</h2><p>按需完成以下步骤，顺序不限</p></div>${button('不再显示', 'hide-guide')}</header><ol>${steps.map(([to, title, help, done]) =>
      `<li class="${done ? 'done' : ''}"><button data-act="go" data-to="${to}"><strong>${title}</strong><small>${done ? '已完成' : help}</small></button></li>`).join('')}</ol>`);
  },
};
Object.assign(acts, {
  'press': el => sendAction(el.dataset.action),
  'show-screen': el => { shownScreen = el.dataset.id; pages.home.update(); },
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
  const box = event.target.getBoundingClientRect();
  const at = (value, start, size, count) => Math.min(count - 1, Math.max(0, Math.round((value - start) * count / size)));
  post('/api/preview/touch', {screen: shownScreen, x: at(event.clientX, box.left, box.width, 960), y: at(event.clientY, box.top, box.height, 540)})
    .catch(error => toast(error.message, true));
});
const arrows = {ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'confirm', Backspace: 'back'};
document.addEventListener('keydown', event => {
  if (event.key === 'Escape') document.body.classList.remove('full-preview');
  if (current !== 'home' || !arrows[event.key] || event.target.closest('input, textarea, select, button, a, dialog')) return;
  event.preventDefault();
  sendAction(arrows[event.key]).catch(error => toast(error.message, true));
});
