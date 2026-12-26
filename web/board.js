'use strict';
// The start page of the screens, and what they show while nobody uses them.

const cardNames = {
  assets: ['行情', 'ChartNoAxesCombined', 'blue'], weather: ['天气', 'CloudSun', 'green'],
  music: ['音乐', 'Music4', 'orange'], calendar: ['日历', 'CalendarDays', ''],
};
const MOST_CARDS = 8;
let startPicture = '', interfaces = [];
/** Name, sign and colour of a card. Those of own interfaces have the name of
 *  the interface. */
const cardOf = type => cardNames[type] || [interfaces.find(e => 'tool:' + e.id === type)?.name || '接口', 'Webhook', 'teal'];

pages.board = {
  title: '首页布局', subtitle: '首页卡片与待机显示',
  draw: () => card('首页卡片', `<div class="stage"><div class="device"><div class="arrange">
      <img id="start-page" alt="首页预览" draggable="false"><div id="places"></div></div></div></div><div id="cards"></div>`,
  {name: 'LayoutGrid', hint: '拖动卡片即可换位置，修改后立即同步到屏幕'}) +
    card('待机显示', '<div id="idle" class="settings"></div>', {name: 'Clock', hint: '无操作一段时间后自动切换的页面'}),
  enter() {
    get('/api/endpoints').then(({items}) => { interfaces = items.filter(e => e.card); if (current === 'board') drawPage(); }).catch(() => {});
  },
  update() {
    const c = state.config, home = c.home, count = home.length;
    // Beyond four, the last place leads to the others.
    const here = count > 4 ? 3 : count;
    this.picture();
    put('#places', state.places.map(([x0, y0, x1, y1], i) => {
      const at = `style="left:${x0 / 9.6}%;top:${y0 / 5.4}%;width:${(x1 - x0) / 9.6}%;height:${(y1 - y0) / 5.4}%"`;
      // What is dropped on “更多” changes places with the first card there.
      return i < here ? this.place(i, at, '') : count > 4 ? `<div class="place" data-to="3" data-more ${at}></div>` : '';
    }).join(''));
    const behind = home.slice(here).map(({type}, n) => {
      const [name, sign, tone] = cardOf(type), value = state.facts[type.slice(5)]?.value;
      return this.place(here + n, '', `<span class="row-icon ${tone}">${icon(sign)}</span>
        <span class="grow"><strong>${esc(name)}</strong>${value ? `<small>${esc(value)}</small>` : ''}</span>`);
    });
    const kinds = [...Object.keys(cardNames), ...interfaces.map(e => 'tool:' + e.id)];
    const missing = count < MOST_CARDS ? kinds.filter(type => !home.some(t => t.type === type)) : [];
    const hints = [
      count < 4 ? '左侧为大卡片，把任意一张拖到那里即可放大。' : count > 4 ? '拖到“更多”上的卡片会收进去，下方的卡片也可以拖到首页。' : '',
      count > 4 ? '' : '超过四张时，第四格变为“更多”。',
      state.screens.some(s => s.note4) ? 'NOTE4 按同样的顺序从上到下排列。' : '',
      interfaces.length ? '' : '在“工具”页添加 GET 类型的 HTTP 接口后，也可以在首页显示它的数据。',
    ];
    put('#cards', (behind.length ? `<h3>“更多”中的卡片</h3><div class="behind">${behind.join('')}</div>` : '') +
      additions(missing.map(type => [type, ...cardOf(type)]), 'card-add') + `<p class="note">${hints.join('')}</p>`);
    const pages = [['', '保持当前页面'], ['clock', '时钟'], ['home', '首页'], ['weather', '天气'], ['assets', '行情'], ['calendar', '日历']];
    const minutes = [[1, '1 分钟'], [3, '3 分钟'], [5, '5 分钟'], [10, '10 分钟'], [30, '30 分钟'], [60, '1 小时']].map(([n, t]) => [String(n), t]);
    put('#idle', setting('待机页面', `<select data-change="idle-page" aria-label="待机页面">${options(pages, c.idle_page)}</select>`) +
      (c.idle_page ? setting('等待时间', `<select data-change="idle-minutes" aria-label="等待时间">
        ${options(minutes, String(c.idle_minutes))}</select>`) : ''));
  },
  /** The picture follows what the cards show. */
  picture() {
    const {config: c, quotes, weather, music, library, facts} = state;
    const version = JSON.stringify([c.home, facts, c.cities[0], quotes.slice(0, 6).map(q => q.price), weather[c.cities[0]]?.data?.updated_at,
      music.title, music.playing, library.count, new Date().getMinutes()]);
    if (version === startPicture && $('#start-page').src) return;
    startPicture = version;
    $('#start-page').src = '/api/preview.png?page=home&v=' + Date.now();
  },
  /** A card that can be taken hold of. */
  place(i, more, body) {
    const {home} = state.config, {type} = home[i], name = esc(cardOf(type)[0]), n = `data-i="${i}"`;
    const tools = (i && home.length < 4 ? small('Maximize', '放大', 'card-large', n) : '') +
      (home.length > 1 ? small('X', '移除', 'card-remove', n) : '');
    return `<div class="place" data-carry="card" data-card="${i}" data-to="${i}" data-key="${esc(type)}" tabindex="0" role="button"
      aria-label="${name}，可拖动或用方向键移动" ${more}>${body}<span class="card-tools">${tools}</span></div>`;
  },
};

// ------------------------------------------------------------ moving cards

/** Two cards change places. */
function exchange(a, b) {
  const home = [...state.config.home];
  [home[a], home[b]] = [home[b], home[a]];
  return save({home}, '');
}
/** What a card looks like: cut out of the picture, or its entry below it. */
function likenessOf(place) {
  if (!place.closest('.arrange')) {
    const copy = place.cloneNode(true);
    for (const name of ['data-carry', 'data-card', 'data-to', 'data-key', 'tabindex']) copy.removeAttribute(name);
    return copy;
  }
  const picture = $('#start-page'), whole = picture.getBoundingClientRect(), box = place.getBoundingClientRect();
  const scale = picture.naturalWidth / whole.width, copy = document.createElement('canvas');
  const [left, top, width, height] = [box.left - whole.left, box.top - whole.top, box.width, box.height].map(n => n * scale);
  Object.assign(copy, {width, height});
  copy.getContext('2d').drawImage(picture, left, top, width, height, 0, 0, width, height);
  return copy;
}
/** Lay one element over another. */
function cover(el, other) {
  const {left, top, width, height} = other.getBoundingClientRect();
  Object.assign(el.style, {left: `${left + scrollX}px`, top: `${top + scrollY}px`, width: `${width}px`, height: `${height}px`, transform: ''});
}
/** The place at a point, or one that is very near. */
function placeAt(from, x, y) {
  const own = +from.dataset.card;
  const places = $$('[data-to]').filter(el => el !== from && !(own > 2 && 'more' in el.dataset)).map(el => {
    const b = el.getBoundingClientRect();
    return [Math.hypot(Math.max(b.left - x, 0, x - b.right), Math.max(b.top - y, 0, y - b.bottom)), el];
  });
  const [distance, el] = places.sort((a, b) => a[0] - b[0])[0] || [];
  return distance < 20 ? el : null;
}
/** Show what happens if the card is dropped here: another comes to its place. */
function aimAt(h, place) {
  if (place === h.to) return;
  h.to?.classList.remove('under');
  $('.visitor', h.from)?.remove();
  h.to = place;
  if (!place) return;
  place.classList.add('under');
  const visitor = likenessOf($(`[data-card="${place.dataset.to}"]`));
  visitor.classList.add('visitor');
  h.from.append(visitor);
}

carriers.card = {
  // With a finger as well: a card can do nothing else.
  whole: true,
  begin(h) {
    h.to = null;
    h.shown = likenessOf(h.from);
    h.shown.classList.add('carried');
    cover(h.shown, h.from);
    document.body.append(h.shown);
    h.from.classList.add('away');
  },
  over(h, x, y, event) {
    h.shown.style.transform = `translate(${x}px, ${y}px) scale(1.03)`;
    aimAt(h, placeAt(h.from, event.clientX, event.clientY));
  },
  drop(h, done) {
    const {from, to, shown} = h, there = done && to;
    aimAt(h, null);
    from.classList.remove('away');
    from.blur();
    // It stays where it was dropped until the new picture is there.
    shown.classList.add('done');
    cover(shown, there || from);
    setTimeout(() => shown.remove(), there ? 420 : 140);
    if (!there) return drawPage();
    $('#start-page').addEventListener('load', () => shown.remove(), {once: true});
    exchange(+from.dataset.card, +to.dataset.to);
  },
  step(from, [right, down]) {
    const middle = el => { const b = el.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; }, [x, y] = middle(from);
    const places = $$('[data-to]').filter(el => el !== from).map(el => {
      const [a, b] = middle(el), ahead = (a - x) * right + (b - y) * down, aside = Math.abs((a - x) * down + (b - y) * right);
      return [ahead > 8 && aside < ahead * 2 ? ahead + 2 * aside : Infinity, el];
    });
    const [distance, el] = places.sort((a, b) => a[0] - b[0])[0] || [Infinity];
    if (distance < Infinity) exchange(+from.dataset.card, +el.dataset.to);
  },
};

// The buttons of a card appear when it is touched. The same touch must not
// press the one that came up under the finger.
let pressed = null;
document.addEventListener('pointerdown', event => { pressed = event.target.closest('button'); });
const isMeant = (el, event) => el === pressed || !event.detail;

Object.assign(acts, {
  'card-remove': (el, event) => isMeant(el, event) && save({home: without(state.config.home, +el.dataset.i)}),
  'card-add'(el) {
    const {home} = state.config;
    return save({home: [...home, {type: el.dataset.type}]}, home.length > 3 ? '已添加到“更多”' : '已添加');
  },
  // The first one is large.
  'card-large': (el, event) => isMeant(el, event) && exchange(0, +el.dataset.i),
  'idle-page': el => save({idle_page: el.value}),
  'idle-minutes': el => save({idle_minutes: +el.value}),
});
