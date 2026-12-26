'use strict';
// Playing, the library, and where songs come from.

const sources = {
  local: ['本地音乐', 'HardDrive', 'blue', '本机文件夹中的音频文件'],
  radio: ['网络电台', 'Radio', 'orange', '收藏的电台与热门电台'],
  server: ['音乐服务器', 'Server', 'green', 'NAS 上的 Navidrome、Jellyfin 等 Subsonic 兼容服务'],
  netease: ['网易云音乐', 'Cloud', 'red', '通过官方网页播放'],
  qq: ['QQ 音乐', 'Music2', 'teal', '通过官方网页播放'],
  kugou: ['酷狗音乐', 'Disc3', '', '通过官方网页播放'],
};
const webSource = id => ['netease', 'qq', 'kugou'].includes(id);
/** Web pages need a desktop to be shown on. */
const usable = id => sources[id] && !(onServer() && webSource(id));
const accounts = {signed_in: '已登录', signed_out: '未登录', open: '登录中…'};
const time = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
/** The source that is shown, or `found` for what was searched for. */
let shelf = '';
/** Lists of the online sources as they were read, by source. */
const shelves = {};
let library = null, libraryWords = '', stations = null, playlists = null, progressTimer, filterTimer;

function songRow(t) {
  const chosen = state.music.track_id === t.id;
  return `<li><button class="song ${chosen ? 'playing' : ''}" data-act="play-song" data-id="${esc(t.id)}">
    ${icon(chosen && state.music.playing ? 'AudioLines' : 'Play')}
    <span class="grow"><strong>${esc(t.title)}</strong><small>${esc([t.artist, t.album].filter(Boolean).join(' · ') || '未知歌手')}</small></span>
    ${t.members ? '<span class="badge" title="完整播放需要该平台的会员">会员</span>' : ''}
    ${shelf === 'found' ? `<span class="badge">${esc(t.source_label)}</span>` : ''}<small>${t.seconds ? time(t.seconds) : ''}</small></button></li>`;
}
const songList = list => `<ul class="rows songs long">${list.map(songRow).join('')}</ul>`;
/** A station as a button that plays it. */
function stationButton(x, sign, about = '') {
  const m = state.music, playing = m.source === 'radio' && m.title && m.title === x.name;
  return `<button class="song ${playing ? 'playing' : ''}" data-act="play-station" data-name="${esc(x.name)}" data-url="${esc(x.url)}">
    ${icon(sign)}<span class="grow"><strong>${esc(x.name)}</strong>${about ? `<small>${esc(about)}</small>` : ''}</span></button>`;
}

pages.music = {
  title: '音乐', subtitle: '播放与音源',
  draw: () => `<section class="card now"><div id="now"></div>
      <div class="player"><div id="controls" class="controls"></div><div id="sound" class="sound"></div></div><div id="now-notes"></div></section>
    <div class="shelves" id="shelves" role="tablist" aria-label="音源"></div>` + layout(
    card('<span id="shelf-name"></span>', '<div id="shelf-search"></div><div id="shelf-list" class="flow"></div>',
      {name: 'ListMusic', hint: '<span id="shelf-hint"></span>', side: '<span class="line" id="shelf-tools"></span>'}),
    '<div id="shelf-setup"></div>' +
    card('点歌顺序', '<div id="sources"></div>', {name: 'SlidersHorizontal', hint: '只说歌名时，先找正在使用的音源，再按此顺序查找'})),
  enter() {
    library = null; libraryWords = '';
    if (!shelf) shelf = state?.music.source || 'local';
    this.load();
    // The keys of the computer change it as well.
    post('/api/music/volume').catch(() => {});
    progressTimer = setInterval(() => this.progress(), 1000);
  },
  leave() { clearInterval(progressTimer); },
  /** Read the songs of the local folder that fit what is typed. */
  async load(from = 0) {
    const words = libraryWords;
    try {
      const page = await get(`/api/music/library?q=${encodeURIComponent(words)}&from=${from}`);
      // Another letter was typed meanwhile.
      if (words !== libraryWords) return;
      library = from && library ? {...page, tracks: library.tracks.concat(page.tracks)} : page;
      library.known = state?.library.count;
      this.list();
    } catch (error) { toast(error.message, true); }
  },
  /** Read what an online source offers, which takes some seconds the first
   *  time. `changed` asks for the list again, `again` lets it be read anew. */
  async read(id, changed, again) {
    const known = shelves[id];
    if (known?.reading || known && !changed && !again) return;
    shelves[id] = {...known, reading: true};
    this.list();
    try { shelves[id] = await get(`/api/music/shelf?source=${id}${again ? '&again=1' : ''}`); }
    catch (error) { shelves[id] = {name: '', tracks: known?.tracks || [], problem: error.message}; }
    if (current === 'music') this.update();
  },
  update() {
    const m = state.music, s = state.music_search;
    this.now(m); this.controls(m); this.sound(); this.progress();
    const searched = s.busy || s.message || s.results.length;
    if (shelf === 'found' && !searched || shelf !== 'found' && !usable(shelf)) shelf = 'local';
    const about = {
      local: `${state.library.count} 首`, radio: `收藏 ${state.config.stations.length} 个`, server: state.music_server_ready ? '已连接' : '未设置',
    };
    put('#shelves', Object.entries(sources).filter(([id]) => usable(id)).map(([id, [name, sign, tone]]) => {
      const text = m.playing && m.source === id ? '正在播放' : about[id] || accounts[state.music_accounts[id]] || '热歌榜';
      return `<button role="tab" data-act="shelf" data-id="${id}" aria-selected="${id === shelf}">
        <span class="row-icon ${tone}">${icon(sign)}</span><span><strong>${name}</strong><small>${text}</small></span></button>`;
    }).join(''));
    this.head(); this.setup(); this.order();
    if (library && library.known !== state.library.count && !libraryWords) this.load();
    const at = state.music_shelves[shelf]?.at, before = shelves[shelf]?.at;
    if (webSource(shelf) || shelf === 'server' && state.music_server_ready) this.read(shelf, at && before && at !== before);
    if (shelf === 'radio' && !stations) this.findStations('');
    this.list();
  },

  // ------------------------------------------------------------- playing
  now(m) {
    const waiting = state.music_search.waiting, jumps = m.duration && !m.trial;
    const picture = `<img src="/api/music/cover?id=${encodeURIComponent(m.track_id || '')}&v=${encodeURIComponent(m.title)}" alt="">`;
    const badges = [
      `<span class="badge ${m.playing ? 'on' : ''}">${m.playing ? '正在播放' : '已暂停'}</span>`,
      `<span class="badge">${esc(sources[m.source]?.[0] || '')}</span>`,
      m.trial ? '<span class="badge bad" title="完整播放需要该平台的会员">试听片段</span>' : '',
      m.count > 1 ? `<span class="badge">${m.place} / ${m.count}</span>` : '',
    ];
    const by = [m.artist, m.album].filter(Boolean).join(' · ') || (m.source === 'radio' ? '网络电台' : '未知歌手');
    put('#now', !m.title ? `<div class="cover">${icon('Music4')}</div>
        <div class="grow"><h2>未在播放</h2><p>选择下方的音源和歌曲，或随机播放。</p></div>`
      : `<div class="cover">${icon('Music4')}${picture}</div>
        <div class="grow"><p class="badges">${badges.join('')}</p><h2>${esc(m.title)}</h2><p>${esc(by)}</p>
        <div class="progress ${jumps ? 'seek' : ''}" ${jumps ? 'data-act="music-seek" title="点击跳到这里"' : ''}><div id="played"></div></div>
        <p class="times"><span id="elapsed"></span><span>${m.duration ? time(m.duration) : '直播'}</span></p></div>`);
    put('#now-notes', (m.error ? `<p class="note bad">${esc(m.error)}</p>` : '') +
      (waiting ? `<p class="note line"><span class="grow">登录音源后将继续播放：${esc(waiting)}</span>${button('取消', 'music-forget')}</p>` : ''));
  },
  controls(m) {
    const jumps = m.duration && !m.trial;
    const key = (sign, label, action) => small(sign, label, 'press-music', `data-action="${action}"`);
    put('#controls', !m.title ? button(icon('Shuffle') + '随机播放', 'press-music', 'data-action="music_random"', 'primary')
      : key('SkipBack', '上一首', 'music_previous') + (jumps ? key('Rewind', '后退 10 秒', 'music_rewind') : '') +
        `<button class="primary round" data-act="press-music" data-action="music_toggle" aria-label="播放或暂停">
          ${icon(m.playing ? 'Pause' : 'Play')}</button>` +
        (jumps ? key('FastForward', '快进 10 秒', 'music_forward') : '') + key('SkipForward', '下一首', 'music_next') +
        key('Square', '停止', 'music_stop'));
  },
  /** How loud it is, and where. Only with a NOTE4 there is a choice. */
  sound() {
    const v = state.loudness, note = state.screens.find(s => s.note4);
    const places = note ? [['', '电脑'], [note.id, screenName(note) + (note.online ? '' : '（未连接）')]] : [];
    put('#sound', (v ? small(v.muted ? 'VolumeX' : 'Volume2', v.muted ? '取消静音' : '静音', 'press-music', 'data-action="mute"') +
        slider(Math.min(v.percent, 100), 100, 'music-volume', '音乐音量') : '') +
      (note ? `<select data-change="music-place" aria-label="播放到" title="播放到">${options(places, state.config.music_screen)}</select>` : ''));
  },
  progress() {
    const m = state?.music, bar = $('#played');
    if (!m || !bar) return;
    const at = Math.max(0, m.playing && m.begin ? Date.now() / 1000 - m.begin : m.position || 0);
    bar.style.width = m.duration ? Math.min(100, at / m.duration * 100) + '%' : '100%';
    $('#elapsed').textContent = time(m.duration ? Math.min(at, m.duration) : at);
  },

  // ---------------------------------------------------------------- lists
  /** Title and search field of the list. */
  head() {
    const known = shelves[shelf], [name, , , about] = sources[shelf] || [], found = shelf === 'found';
    const offer = {local: '全部歌曲', radio: '收藏与热门', server: '随机歌曲'}[shelf] || '热歌榜';
    const when = {month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit'};
    put('#shelf-name', found ? '搜索结果' : `${name} · ${offer}`);
    put('#shelf-hint', found ? '其他音源的内容可点上方按钮查看'
      : known?.at ? `更新于 ${new Date(known.at * 1000).toLocaleString('zh-CN', when)}` : about);
    const results = state.music_search.results.length, again = webSource(shelf) || shelf === 'server' && state.music_server_ready;
    put('#shelf-tools', found ? '' : (results ? button(`${icon('Search')}搜索结果 ${results}`, 'shelf', 'data-id="found"') : '') +
      (again ? small('RefreshCw', shelf === 'server' ? '换一批' : '刷新', 'shelf-again') : '') +
      button('在屏幕上打开', 'shelf-show', 'title="让墨水屏的歌单切换到这个音源"'));
    const field = (hint, buttons, act = 'search-music') =>
      `<form class="line" id="music-search" data-submit="${act}" data-input="filter-library" data-for="${shelf}">
        <input name="q" placeholder="${hint}" maxlength="120" autocomplete="off">${buttons}</form>`;
    const go = `<button class="primary">${icon('Search')}搜索</button>`, all = '<button name="all" value="1">全部音源</button>';
    const everywhere = `<button name="all" value="1" class="primary">${icon('Search')}搜索全部音源</button>`;
    put('#shelf-search', shelf === 'radio' ? field('搜索全球电台，例如 新闻、爵士；留空显示热门', go, 'find-stations')
      : shelf === 'local' ? field('歌名或歌手，支持拼音，边输入边筛选', everywhere)
      : found ? field('歌名或歌手', everywhere) : field(`在${name}中搜索歌名或歌手`, go + all));
  },
  list() {
    if (state) put('#shelf-list', this[{local: 'localList', radio: 'radioList', found: 'foundList'}[shelf] || 'onlineList']());
  },
  localList() {
    if (!library) return waiting;
    if (!state.library.count) return empty(state.library.folder ? '文件夹中没有音频文件。' : `${onServer() ? '尚未选择' : '找不到'}音乐文件夹，请在“本地音乐设置”中选择。`);
    const more = library.total - library.tracks.length;
    return (library.tracks.length ? songList(library.tracks) : empty('本地没有匹配的歌曲，可点“搜索全部音源”继续查找。')) +
      (more > 0 ? button(`加载更多（剩余 ${more} 首）`, 'more-library') : '');
  },
  foundList() {
    const s = state.music_search;
    return (s.message ? `<p class="note">${s.busy ? spinner : ''}${esc(s.message)}</p>` : '') + (s.results.length ? songList(s.results) : '');
  },
  radioList() {
    const saved = state.config.stations, kept = url => saved.some(x => x.url === url);
    const own = (x, i) => stationButton(x, 'Radio') + small('Trash2', '移除', 'station-remove', `data-i="${i}"`);
    const other = (x, i) => `<li>${stationButton(x, 'Play', [x.country, x.detail].filter(Boolean).join(' · '))}
      ${kept(x.url) ? '<span class="badge on">已收藏</span>' : button('收藏', 'keep-station', `data-i="${i}"`)}</li>`;
    return (saved.length ? sortable('station', saved, own, x => x.url, 'songs') : empty('尚未收藏电台。')) +
      `<h3>${stations?.words ? `“${esc(stations.words)}”的搜索结果` : '热门电台'}</h3>` +
      (!stations || stations.reading ? waiting : stations.list.length ? `<ul class="rows songs long">${stations.list.map(other).join('')}</ul>`
        : empty(stations.problem || '没有匹配的电台。'));
  },
  /** What a service offers without a search. */
  onlineList() {
    if (shelf === 'server' && !state.music_server_ready) {
      return empty('尚未连接音乐服务器。') + `<p>${button('填写服务器地址', 'music-server', '', 'primary')}</p>`;
    }
    const known = shelves[shelf], what = shelf === 'server' ? '歌曲' : '热歌榜';
    if (!known || known.reading && !known.tracks?.length) {
      return `<p class="note waiting">${spinner}正在读取${sources[shelf][0]}的${what}，首次需要几秒…</p>`;
    }
    return (known.problem ? `<p class="note bad">${esc(known.problem)}</p>` : '') + (known.tracks.length ? songList(known.tracks) : '');
  },
  async findStations(words) {
    stations = {words, list: stations?.list || [], reading: true};
    this.list();
    try { stations = {words, list: (await get('/api/music/stations?q=' + encodeURIComponent(words))).stations}; }
    catch (error) { stations = {words, list: [], problem: error.message}; }
    this.list();
  },

  // -------------------------------------------------------------- sources
  /** What can be set for the chosen source. */
  setup() {
    if (shelf === 'found') return put('#shelf-setup', '');
    const c = state.config, server = c.music_server, signed = state.music_accounts[shelf], [name, sign] = sources[shelf];
    const bodies = {
      local: () => (state.library.folder ? '' : onServer() ? '<p class="note">请选择主机上存放音乐的文件夹，或已挂载的 NAS 共享。</p>'
        : '<p class="note bad">找不到这个文件夹。</p>') +
        setting('音乐文件夹', button('更换', 'music-folder'), esc(c.music_dir)),
      radio: () => setting('自己的电台', button(icon('Plus') + '添加', 'station-new'), '填写名称和音频流地址') +
        '<p class="note">电台目录由社区项目 Radio Browser 提供。</p>',
      server: () => setting('服务器', button('设置', 'music-server'),
        server.url ? esc(server.url) + (state.music_server_ready ? '' : ' · 缺少密码') : '填写 NAS 或其他音乐服务器的地址') + this.playlists(),
      account: () => setting('账号', signed === 'signed_in' ? button('退出登录', 'music-logout', `data-id="${shelf}"`)
        : button('登录', 'music-login', `data-id="${shelf}" ${signed === 'open' ? 'disabled' : ''}`, 'primary'),
      signed === 'open' ? '请在打开的窗口中完成登录' : accounts[signed] || '尚未登录') +
        '<p class="note">排行榜无需登录。播放歌曲通常需要登录，能否收听取决于账号、会员权益和所在地区。</p>',
    };
    put('#shelf-setup', card(`${name}设置`, `<div class="flow">${(bodies[shelf] || bodies.account)()}</div>`, {name: sign}));
  },
  playlists() {
    if (!state.music_server_ready) return '';
    const list = playlists?.map(p => button(esc(p.name), 'browse', `data-list="playlist" data-id="${esc(p.id)}"`)).join('');
    return `<h3>歌单</h3><div class="chips">${!playlists ? button('读取歌单', 'load-playlists')
      : list || '<span class="note">服务器上没有歌单。</span>'}</div>`;
  },
  order() {
    const chosen = state.config.music_sources, others = Object.keys(sources).filter(id => usable(id) && !chosen.includes(id));
    const row = (id, i) => `<span class="row-icon ${sources[id][2]}">${icon(sources[id][1])}</span>
      <span class="grow"><strong>${sources[id][0]}</strong></span>${small('X', '点歌时不在这里查找', 'source-off', `data-i="${i}"`)}`;
    put('#sources', (chosen.length ? sortable('source', chosen, row, id => id) : empty('没有音源，只说歌名时无法查找。')) +
      additions(others.map(id => [id, sources[id][0], sources[id][1]]), 'source-on'));
  },
};
// Many songs have no cover. Then the sign below it is seen.
document.addEventListener('error', event => { if (event.target.matches?.('.cover img')) event.target.remove(); }, true);

/** Walk through the folders of the computer to the one with the music. */
async function chooseFolder(path) {
  let listing;
  try { listing = await get('/api/music/folders?q=' + encodeURIComponent(path)); }
  catch (error) {
    // The present one may be elsewhere or not there. Then begin at the start.
    if ($('#dialog').open) throw error;
    listing = await get('/api/music/folders');
  }
  const {folders, songs, parent} = listing;
  const entry = (sign, name, to) => `<li><button type="button" data-act="folder-open" data-path="${esc(to)}">
    ${icon(sign)}<span class="grow">${esc(name)}</span></button></li>`;
  const up = parent === null ? '' : entry('CornerLeftUp', parent ? '上一级' : '其他位置', parent);
  const about = !listing.path ? '选择一个位置开始。'
    : `${songs ? `这里有 ${songs} 首歌曲。` : '这里没有直接存放歌曲。'}${folders.length ? '子文件夹中的歌曲也会包含。' : ''}`;
  openDialog('音乐文件夹', `<form class="stack" data-submit="music-folder-save">
    <ul class="rows found folders" id="folder-list">${up}${folders.map(f => entry('Folder', f.name, f.path)).join('')}</ul>
    <p class="note">${about}</p>
    <label class="field"><span>文件夹路径</span><input name="dir" value="${esc(listing.path || path)}" required spellcheck="false"></label>
    <p class="note">支持 MP3、FLAC、M4A、OGG、OPUS、WAV，同名 .lrc 文件作为歌词。NAS 文件夹需先在系统中打开或挂载。</p>
    <footer class="line"><span class="grow"></span><button class="primary">使用这个文件夹</button></footer></form>`);
  document.activeElement.blur();
}

Object.assign(orders, {
  station: (from, to) => save({stations: moved(state.config.stations, from, to)}, ''),
  source: (from, to) => save({music_sources: moved(state.config.music_sources, from, to)}, ''),
});
Object.assign(acts, {
  'press-music': el => post('/api/action', {action: el.dataset.action}),
  'music-volume': el => post('/api/music/volume', {percent: +el.value}),
  async 'music-place'(el) {
    if (await save({music_screen: el.value}, el.value ? '音乐改由 NOTE4 播放' : '音乐改由电脑播放')) return post('/api/music/volume');
  },
  'music-forget': () => post('/api/memory', {operation: 'clear_pending'}),
  'play-song': el => busy(el, () => post('/api/music/play', {id: el.dataset.id, shelf})),
  'music-seek'(el, event) {
    const box = el.getBoundingClientRect();
    return post('/api/music/seek', {to: Math.max(0, Math.min(1, (event.clientX - box.left) / box.width)) * state.music.duration});
  },
  'play-station': el => busy(el, () => post('/api/music/station', {name: el.dataset.name, url: el.dataset.url})),
  shelf(el) {
    // Forms of the source that is left are not needed any more.
    document.activeElement?.blur();
    shelf = el.dataset.id;
    if (shelf === 'local' && libraryWords) { libraryWords = ''; pages.music.load(); }
    $('#shelf-search').drawn = null;
    pages.music.update();
  },
  'shelf-again': el => busy(el, () => pages.music.read(shelf, true, true)),
  'shelf-show': async () => toast((await post('/api/music/source', {source: shelf})).message),
  'search-music'(form, event) {
    const query = form.elements.q.value.trim();
    if (!query) return;
    const source = event.submitter?.name === 'all' || !sources[shelf] || shelf === 'local' ? 'auto' : shelf;
    shelf = 'found';
    form.elements.q.blur();
    return busy(event.submitter, () => post('/api/music/search', {query, source})).then(() => pages.music.update());
  },
  // While typing, the songs of this computer are filtered.
  'filter-library'(form, event) {
    if (shelf !== 'local' || event.target.name !== 'q') return;
    clearTimeout(filterTimer);
    filterTimer = setTimeout(() => { libraryWords = form.elements.q.value.trim(); pages.music.load(); }, 250);
  },
  'more-library': () => pages.music.load(library.tracks.length),

  'station-remove': el => save({stations: without(state.config.stations, +el.dataset.i)}),
  'find-stations'(form) {
    document.activeElement.blur();
    return busy($('button', form), () => pages.music.findStations(form.elements.q.value.trim()));
  },
  'keep-station'(el) {
    const {name, url} = stations.list[+el.dataset.i];
    return save({stations: [...state.config.stations, {name, url}]}, '已收藏');
  },
  'station-new': () => openDialog('添加电台', `<form class="stack" data-submit="station-save">
    <label class="field"><span>电台名称</span><input name="name" maxlength="80" required></label>
    <label class="field"><span>音频流地址</span><input name="url" placeholder="http(s)://…，支持 m3u8" required spellcheck="false"></label>
    <footer class="line"><span class="grow"></span><button class="primary">添加到收藏</button></footer></form>`),
  async 'station-save'(form) {
    const {name, url} = form.elements;
    if (await save({stations: [...state.config.stations, {name: name.value, url: url.value}]}, '已添加')) closeDialog();
  },
  browse: el => busy(el, async () => {
    const {message} = await post('/api/music/browse', {list: el.dataset.list, id: el.dataset.id});
    shelf = 'found'; pages.music.update(); toast(message);
  }),
  'load-playlists': el => busy(el, async () => { playlists = (await post('/api/music/browse', {list: 'playlists'})).playlists; })
    .then(() => pages.music.setup()),
  'source-on': el => save({music_sources: [...state.config.music_sources, el.dataset.type]}, '点歌时会在这里查找'),
  'source-off': el => save({music_sources: without(state.config.music_sources, +el.dataset.i)}, '点歌时不再查找这里'),

  'music-folder': el => busy(el, () => chooseFolder(state.config.music_dir)),
  'folder-open': el => busy(el, () => chooseFolder(el.dataset.path)),
  async 'music-folder-save'(form) {
    if (!await save({music_dir: form.elements.dir.value.trim()})) return;
    closeDialog();
    // A share may be mounted later, so this is no reason to refuse it.
    setTimeout(() => { if (!state.library.folder) toast('已保存，但现在找不到这个文件夹。', true); }, 500);
  },
  'music-server'() {
    const s = state.config.music_server, kept = state.music_server_ready ? '已保存，留空则不变' : '';
    openDialog('音乐服务器', `<form class="stack" data-submit="music-server-save">
      <p class="note">支持 Subsonic 接口：Navidrome、Gonic、Airsonic，以及安装插件的 Jellyfin。</p>
      <label class="field"><span>服务器地址</span>
        <input name="url" value="${esc(s.url)}" placeholder="http://192.168.1.10:4533" required spellcheck="false"></label>
      <div class="columns"><label class="field"><span>用户名</span><input name="user" value="${esc(s.user)}" required autocomplete="off"></label>
      <label class="field"><span>密码</span><input name="password" type="password" placeholder="${kept}" autocomplete="new-password"></label></div>
      <footer class="line"><span class="grow"></span><button class="primary">保存并测试</button></footer></form>`);
  },
  'music-server-save': form => busy($('.primary', form), async () => {
    const {url, user, password} = form.elements;
    const answer = await post('/api/config', {music_server: {url: url.value.trim(), user: user.value.trim(), password: password.value}});
    state.config = answer.config;
    toast((await post('/api/music/server')).message);
    playlists = null; delete shelves.server;
    closeDialog(); drawPage();
  }, '正在连接…'),
  async 'music-login'(el) {
    if (!isLocal) return toast('登录窗口会在运行 Paper Agent 的电脑上打开，请在那台电脑上操作。', true);
    return busy(el, () => post('/api/music/account', {provider: el.dataset.id, operation: 'login'}), '正在打开…');
  },
  async 'music-logout'(el) {
    if (!confirm('退出后会删除本机保存的登录信息。确定退出？')) return;
    await post('/api/music/account', {provider: el.dataset.id, operation: 'logout'});
    toast('已退出登录');
  },
});
