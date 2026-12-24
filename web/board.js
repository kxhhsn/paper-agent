'use strict';
// The start page of the screens, and what they show while nobody uses them.

const cardNames = {assets: ['行情', 'ChartNoAxesCombined', 'blue'], weather: ['天气', 'CloudSun', 'green'], music: ['音乐', 'Music4', 'orange']};
let startPicture = '';

pages.board = {
  title: '首页布局', subtitle: '首页卡片与待机显示',
  draw: () => layout(
    card('首页卡片', `<div class="stage"><div class="device"><img id="start-page" alt="首页预览" draggable="false"></div></div><div class="slots" id="slots"></div>`,
      {name: 'LayoutGrid', hint: '从左到右最多三张，修改后立即同步到屏幕'}),
    card('待机显示', '<div id="idle" class="settings"></div>', {name: 'Clock', hint: '无操作一段时间后自动切换的页面'}) +
    card('切换页面', `<div class="keys five big">${[['home', '首页', 'House'], ['open_assets', '行情', 'ChartNoAxesCombined'], ['open_weather', '天气', 'CloudSun'], ['open_music', '音乐', 'Music4'], ['open_clock', '时钟', 'Clock']].map(([action, label, name]) => pressKey(action, label, name)).join('')}</div>`, {name: 'Monitor', hint: '立即在屏幕上打开对应页面'}) +
    card('卡片内容', '<div id="contents" class="settings"></div>', {name: 'Layers', hint: '各卡片显示的数据在对应页面管理'})),
  update() {
    const c = state.config, missing = Object.keys(cardNames).filter(k => !c.home.some(t => t.type === k));
    // The picture follows what the cards show.
    const version = JSON.stringify([c.home, c.cities[0], state.quotes.slice(0, 4).map(q => q.price), state.weather[c.cities[0]]?.data?.updated_at, state.music.title, state.library.count, new Date().getMinutes()]);
    if (version !== startPicture || !$('#start-page').src) { startPicture = version; $('#start-page').src = '/api/preview.png?page=home&v=' + Date.now(); }
    put('#slots', c.home.map((t, i) => `<div class="slot"><div class="line"><span class="row-icon ${cardNames[t.type][2]}">${icon(cardNames[t.type][1])}</span><span class="row-buttons">
        ${small('ArrowLeft', '左移', 'card-move', `data-i="${i}" data-by="-1" data-key="card-left-${t.type}" ${i ? '' : 'disabled'}`)}${small('ArrowRight', '右移', 'card-move', `data-i="${i}" data-by="1" data-key="card-right-${t.type}" ${i < c.home.length - 1 ? '' : 'disabled'}`)}${small('X', '移除', 'card-remove', `data-i="${i}" ${c.home.length > 1 ? '' : 'disabled'}`)}</span></div>
        <label class="field"><span>显示名称</span><input value="${esc(t.name)}" maxlength="12" data-change="card-name" data-type="${t.type}"></label></div>`).join('') +
      missing.map(k => `<div class="slot free">${button(icon('Plus') + '添加' + cardNames[k][0], 'card-add', `data-type="${k}"`)}</div>`).join(''));
    put('#idle', setting('待机页面', `<select data-change="idle-page" aria-label="待机页面">${options([['', '保持当前页面'], ['clock', '时钟'], ['home', '首页'], ['weather', '天气'], ['assets', '行情']], c.idle_page)}</select>`) +
      (c.idle_page ? setting('等待时间', `<select data-change="idle-minutes" aria-label="等待时间">${options([[1, '1 分钟'], [3, '3 分钟'], [5, '5 分钟'], [10, '10 分钟'], [30, '30 分钟'], [60, '1 小时']].map(([n, t]) => [String(n), t]), String(c.idle_minutes))}</select>`) : ''));
    const content = (page, name, tone, title, text) => `<div class="setting"><span class="row-icon ${tone}">${icon(name)}</span><span class="grow"><strong>${title}</strong><small>${esc(text)}</small></span>${button('管理', 'go', `data-to="${page}"`)}</div>`;
    put('#contents', content('quotes', 'ChartNoAxesCombined', 'blue', '行情', c.quotes.length ? `${c.quotes.length} 项，首页显示前 4 项` : '尚未添加') +
      content('weather', 'CloudSun', 'green', '天气', `${c.cities.length} 个城市，首页显示${c.cities[0]}`) +
      content('music', 'Music4', 'orange', '音乐', `${c.music_sources.length} 个音源，本地 ${state.library.count} 首`));
  },
};
Object.assign(acts, {
  'card-move': el => save({home: moved(state.config.home, +el.dataset.i, +el.dataset.by)}, ''),
  'card-remove': el => save({home: without(state.config.home, +el.dataset.i)}),
  'card-add': el => save({home: [...state.config.home, {type: el.dataset.type}]}),
  'card-name': el => save({home: state.config.home.map(t => t.type === el.dataset.type ? {...t, name: el.value} : t)}),
  'idle-page': el => save({idle_page: el.value}),
  'idle-minutes': el => save({idle_minutes: +el.value}),
});
