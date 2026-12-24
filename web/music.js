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
const time = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
/** The source that is shown, or `found` for what was searched for. */
let shelf = '';
/** Lists of the online sources as they were read, by source. */
const shelves = {};
let library = null, libraryWords = '', stations = null, playlists = null, progressTimer, filterTimer;

const songRow = t => `<li><button class="song ${state.music.track_id === t.id ? 'playing' : ''}" data-act="play-song" data-id="${esc(t.id)}">
  ${icon(state.music.track_id === t.id && state.music.playing ? 'AudioLines' : 'Play')}<span class="grow"><strong>${esc(t.title)}</strong><small>${esc([t.artist, t.album].filter(Boolean).join(' · ') || '未知歌手')}</small></span>
  ${shelf === 'found' ? `<span class="badge">${esc(t.source_label)}</span>` : ''}<small>${t.seconds ? time(t.seconds) : ''}</small></button></li>`;

pages.music = {
  title: '音乐', subtitle: '播放与音源',
  draw: () => `<section class="card now" id="now"></section><div class="shelves" id="shelves" role="tablist" aria-label="音源"></div>` + layout(
    card('<span id="shelf-name"></span>', `<div id="shelf-search"></div><div id="shelf-list" class="flow"></div>`, {name: 'ListMusic', hint: '<span id="shelf-hint"></span>', side: '<span class="line" id="shelf-tools"></span>'}),
    '<div id="shelf-setup"></div>' + card('点歌顺序', '<div id="sources"></div>', {name: 'SlidersHorizontal', hint: '只说歌名时，先找正在使用的音源，再按此顺序查找'})),
  enter() {
    library = null; libraryWords = '';
    if (!shelf) shelf = state?.music.source || 'local';
    this.load();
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
    const m = state.music, s = state.music_search, jumps = m.duration && !m.trial;
    put('#now', (m.title ? `<div class="cover blank">${icon('Music4')}<img src="/api/music/cover?id=${encodeURIComponent(m.track_id || '')}&v=${encodeURIComponent(m.title)}" alt=""></div>
      <div class="grow"><p class="badges"><span class="badge ${m.playing ? 'on' : ''}">${m.playing ? '正在播放' : '已暂停'}</span><span class="badge">${esc(sources[m.source]?.[0] || '')}</span>${m.trial ? '<span class="badge bad" title="完整播放需要该平台的会员">试听片段</span>' : ''}${m.count > 1 ? `<span class="badge">${m.place} / ${m.count}</span>` : ''}</p>
        <h2>${esc(m.title)}</h2><p>${esc([m.artist, m.album].filter(Boolean).join(' · ') || (m.source === 'radio' ? '网络电台' : '未知歌手'))}</p>
        <div class="progress ${jumps ? 'seek' : ''}" ${jumps ? 'data-act="music-seek" title="点击跳到这里"' : ''}><div id="played"></div></div><p class="times"><span id="elapsed"></span><span>${m.duration ? time(m.duration) : '直播'}</span></p></div>
      <div class="controls">${small('SkipBack', '上一首', 'press-music', 'data-action="music_previous"')}${jumps ? small('Rewind', '后退 10 秒', 'press-music', 'data-action="music_rewind"') : ''}<button class="primary round" data-act="press-music" data-action="music_toggle" aria-label="播放或暂停">${icon(m.playing ? 'Pause' : 'Play')}</button>${jumps ? small('FastForward', '快进 10 秒', 'press-music', 'data-action="music_forward"') : ''}${small('SkipForward', '下一首', 'press-music', 'data-action="music_next"')}${small('Square', '停止', 'press-music', 'data-action="music_stop"')}</div>`
      : `<div class="cover blank">${icon('Music4')}</div><div class="grow"><h2>未在播放</h2><p>选择下方的音源和歌曲，或随机播放。</p></div>${button(icon('Shuffle') + '随机播放', 'press-music', 'data-action="music_random"', 'primary')}`) +
      (m.error ? `<p class="note bad full">${esc(m.error)}</p>` : '') +
      (state.music_search.waiting ? `<p class="note full line"><span class="grow">登录音源后将继续播放：${esc(state.music_search.waiting)}</span>${button('取消', 'music-forget')}</p>` : ''));
    this.progress();
    const searched = s.busy || s.message || s.results.length;
    if (shelf === 'found' && !searched || shelf !== 'found' && !sources[shelf]) shelf = 'local';
    const account = {signed_in: '已登录', signed_out: '未登录', open: '登录中…'};
    const about = id => id === 'local' ? `${state.library.count} 首` : id === 'radio' ? `收藏 ${state.config.stations.length} 个` : id === 'server' ? (state.music_server_ready ? '已连接' : '未设置') : account[state.music_accounts[id]] || '热歌榜';
    const tab = (id, name, sign, tone, text) => `<button role="tab" data-act="shelf" data-id="${id}" aria-selected="${id === shelf}"><span class="row-icon ${tone}">${icon(sign)}</span><span><strong>${name}</strong><small>${m.playing && m.source === id ? '正在播放' : text}</small></span></button>`;
    put('#shelves', Object.entries(sources).map(([id, [name, sign, tone]]) => tab(id, name, sign, tone, about(id))).join(''));
    this.head(); this.setup(); this.order();
    if (library && library.known !== state.library.count && !libraryWords) this.load();
    const at = state.music_shelves[shelf]?.at;
    if (webSource(shelf) || shelf === 'server' && state.music_server_ready) this.read(shelf, at && shelves[shelf]?.at && at !== shelves[shelf].at);
    if (shelf === 'radio' && !stations) this.findStations('');
    this.list();
  },
  progress() {
    const m = state?.music, bar = $('#played');
    if (!m || !bar) return;
    const at = Math.max(0, m.playing && m.begin ? Date.now() / 1000 - m.begin : m.position || 0);
    bar.style.width = m.duration ? Math.min(100, at / m.duration * 100) + '%' : '100%';
    $('#elapsed').textContent = time(m.duration ? Math.min(at, m.duration) : at);
  },
  /** Title and search field of the list. */
  head() {
    const known = shelves[shelf], name = sources[shelf]?.[0];
    const offer = {local: '全部歌曲', radio: '收藏与热门', server: '随机歌曲'}[shelf] || '热歌榜';
    put('#shelf-name', shelf === 'found' ? '搜索结果' : `${name} · ${offer}`);
    put('#shelf-hint', shelf === 'found' ? '其他音源的内容可点上方按钮查看' : known?.at ? `更新于 ${new Date(known.at * 1000).toLocaleString('zh-CN', {month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit'})}` : sources[shelf][3]);
    const results = state.music_search.results.length;
    put('#shelf-tools', shelf === 'found' ? '' : (results ? button(`${icon('Search')}搜索结果 ${results}`, 'shelf', 'data-id="found"') : '') + (webSource(shelf) || shelf === 'server' && state.music_server_ready ? small('RefreshCw', shelf === 'server' ? '换一批' : '刷新', 'shelf-again') : '') + button('在屏幕上打开', 'shelf-show', 'title="让墨水屏的歌单切换到这个音源"'));
    const field = (hint, buttons, act = 'search-music') => `<form class="line" id="music-search" data-submit="${act}" data-input="filter-library" data-for="${shelf}"><input name="q" placeholder="${hint}" maxlength="120" autocomplete="off">${buttons}</form>`;
    const go = `<button class="primary">${icon('Search')}搜索</button>`, all = '<button name="all" value="1">全部音源</button>';
    put('#shelf-search', shelf === 'radio' ? field('搜索全球电台，例如 新闻、爵士；留空显示热门', go, 'find-stations')
      : shelf === 'local' ? field('歌名或歌手，支持拼音，边输入边筛选', '<button name="all" value="1" class="primary">' + icon('Search') + '搜索全部音源</button>')
      : shelf === 'found' ? field('歌名或歌手', '<button name="all" value="1" class="primary">' + icon('Search') + '搜索全部音源</button>') : field(`在${name}中搜索歌名或歌手`, go + all));
  },
  list() {
    const el = $('#shelf-list');
    if (!el || !state) return;
    const c = state.config, s = state.music_search;
    const songs = list => `<ul class="rows songs long">${list.map(songRow).join('')}</ul>`;
    if (shelf === 'local') {
      const problem = !state.library.folder ? '找不到音乐文件夹，请在右侧重新选择。' : '文件夹中没有音频文件。';
      return put(el, !library ? spinner : !state.library.count ? empty(problem) : (library.tracks.length ? songs(library.tracks) : empty('本地没有匹配的歌曲，可点“搜索全部音源”继续查找。')) +
        (library.tracks.length < library.total ? button(`加载更多（剩余 ${library.total - library.tracks.length} 首）`, 'more-library') : ''));
    }
    if (shelf === 'found') return put(el, (s.message ? `<p class="note">${s.busy ? spinner : ''}${esc(s.message)}</p>` : '') + (s.results.length ? songs(s.results) : ''));
    if (shelf === 'radio') {
      const saved = c.stations, has = url => saved.some(x => x.url === url), playing = url => state.music.source === 'radio' && state.music.title && url === state.music.title;
      return put(el, (saved.length ? sortable(saved, 'station', x => `<button class="song ${playing(x.name) ? 'playing' : ''}" data-act="play-station" data-name="${esc(x.name)}" data-url="${esc(x.url)}">${icon('Radio')}<span class="grow"><strong>${esc(x.name)}</strong></span></button>`, 'songs') : empty('尚未收藏电台。')) +
        `<h3>${stations?.words ? `“${esc(stations.words)}”的搜索结果` : '热门电台'}</h3>` + (!stations || stations.reading ? spinner : stations.list.length ? `<ul class="rows songs long">${stations.list.map((x, i) => `<li><button class="song ${playing(x.name) ? 'playing' : ''}" data-act="play-station" data-name="${esc(x.name)}" data-url="${esc(x.url)}">${icon('Play')}<span class="grow"><strong>${esc(x.name)}</strong><small>${esc([x.country, x.detail].filter(Boolean).join(' · '))}</small></span></button>${has(x.url) ? '<span class="badge on">已收藏</span>' : button('收藏', 'keep-station', `data-i="${i}"`)}</li>`).join('')}</ul>` : empty(stations.problem || '没有匹配的电台。')));
    }
    if (shelf === 'server' && !state.music_server_ready) return put(el, empty('尚未连接音乐服务器。') + `<p>${button('填写服务器地址', 'music-server', '', 'primary')}</p>`);
    const known = shelves[shelf];
    put(el, !known || known.reading && !known.tracks?.length ? `<p class="note">${spinner}正在读取${sources[shelf][0]}的${shelf === 'server' ? '歌曲' : '热歌榜'}，首次需要几秒…</p>` : (known.problem ? `<p class="note bad">${esc(known.problem)}</p>` : '') + (known.tracks.length ? songs(known.tracks) : ''));
  },
  /** What can be set for the chosen source. */
  setup() {
    const c = state.config, id = shelf;
    if (id === 'found') return put('#shelf-setup', '');
    const [name, sign, , about] = sources[id], signed = state.music_accounts[id];
    const body = id === 'local' ? `${state.library.folder ? '' : '<p class="note bad">找不到这个文件夹。</p>'}${setting('音乐文件夹', button('更换', 'music-folder'), esc(c.music_dir))}`
      : id === 'server' ? setting('服务器', button('设置', 'music-server'), c.music_server.url ? esc(c.music_server.url) + (state.music_server_ready ? '' : ' · 缺少密码') : '填写 NAS 或其他音乐服务器的地址') + (state.music_server_ready ? `<h3>歌单</h3><div class="chips">${(playlists || []).map(p => button(esc(p.name), 'browse', `data-list="playlist" data-id="${esc(p.id)}"`)).join('')}${playlists ? (playlists.length ? '' : '<span class="note">服务器上没有歌单。</span>') : button('读取歌单', 'load-playlists')}</div>` : '')
      : id === 'radio' ? `<form class="stack" data-submit="own-station"><label class="field"><span>电台名称</span><input name="name" maxlength="80" required></label><label class="field"><span>音频流地址</span><input name="url" placeholder="http(s)://…，支持 m3u8" required spellcheck="false"></label><button>添加到收藏</button></form><p class="note">电台目录由社区项目 Radio Browser 提供。</p>`
      : setting('账号', signed === 'signed_in' ? button('退出登录', 'music-logout', `data-id="${id}"`) : button('登录', 'music-login', `data-id="${id}" ${signed === 'open' ? 'disabled' : ''}`, 'primary'), {signed_in: '已登录', signed_out: '未登录', open: '请在打开的窗口中完成登录'}[signed] || '尚未登录')
        + '<p class="note">排行榜无需登录。播放歌曲通常需要登录，能否收听取决于账号、会员权益和所在地区。</p>';
    const auto = toggle('点歌时查找', c.music_sources.includes(id), `data-change="source" value="${id}"`, '只说歌名时也在这里查找');
    put('#shelf-setup', card(name, `<div class="flow">${body}${auto}</div>`, {name: sign, hint: about}));
  },
  order() {
    const chosen = state.config.music_sources;
    put('#sources', chosen.length ? `<ul class="rows">${chosen.map((id, i) => `<li><span class="row-icon ${sources[id][2]}">${icon(sources[id][1])}</span><span class="grow"><strong>${sources[id][0]}</strong></span>
      <span class="row-buttons">${small('ChevronUp', '上移', 'source-move', `data-i="${i}" data-by="-1" data-key="source-up-${id}" ${i ? '' : 'disabled'}`)}${small('ChevronDown', '下移', 'source-move', `data-i="${i}" data-by="1" data-key="source-down-${id}" ${i < chosen.length - 1 ? '' : 'disabled'}`)}${small('X', '不再自动查找', 'source-off', `data-i="${i}"`)}</span></li>`).join('')}</ul>` : empty('没有选择音源。请在音源设置中打开“点歌时查找”。'));
  },
  async findStations(words) {
    stations = {words, list: stations?.list || [], reading: true};
    this.list();
    try { stations = {words, list: (await get('/api/music/stations?q=' + encodeURIComponent(words))).stations}; }
    catch (error) { stations = {words, list: [], problem: error.message}; }
    this.list();
  },
};
// Many songs have no cover. Then the sign below it is seen.
document.addEventListener('error', event => { if (event.target.matches?.('.cover img')) event.target.remove(); }, true);
Object.assign(acts, {
  'press-music': el => post('/api/action', {action: el.dataset.action}),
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
  'station-move': el => save({stations: moved(state.config.stations, +el.dataset.i, +el.dataset.by)}, ''),
  'station-remove': el => save({stations: without(state.config.stations, +el.dataset.i)}),
  'find-stations': form => { document.activeElement.blur(); return busy($('button', form), () => pages.music.findStations(form.elements.q.value.trim())); },
  'keep-station': el => { const {name, url} = stations.list[+el.dataset.i]; return save({stations: [...state.config.stations, {name, url}]}, '已收藏'); },
  async 'own-station'(form) { if (await save({stations: [...state.config.stations, {name: form.elements.name.value, url: form.elements.url.value}]}, '已添加')) form.reset(); },
  'browse': el => busy(el, async () => { const {message} = await post('/api/music/browse', {list: el.dataset.list, id: el.dataset.id}); shelf = 'found'; pages.music.update(); toast(message); }),
  'load-playlists': el => busy(el, async () => { playlists = (await post('/api/music/browse', {list: 'playlists'})).playlists; }).then(() => pages.music.setup()),
  source(el) {
    const chosen = state.config.music_sources;
    return save({music_sources: el.checked ? [...chosen, el.value] : chosen.filter(s => s !== el.value)}, el.checked ? '点歌时会在这里查找' : '点歌时不再查找这里');
  },
  'source-off': el => save({music_sources: without(state.config.music_sources, +el.dataset.i)}, ''),
  'source-move': el => save({music_sources: moved(state.config.music_sources, +el.dataset.i, +el.dataset.by)}, ''),
  'music-folder': () => openDialog('音乐文件夹', `<form class="stack" data-submit="music-folder-save"><label class="field"><span>文件夹路径</span><input name="dir" value="${esc(state.config.music_dir)}" required spellcheck="false"></label>
    <p class="note">包含所有子文件夹。支持 MP3、FLAC、M4A、OGG、OPUS、WAV，同名 .lrc 文件作为歌词。NAS 文件夹需先在系统中挂载。</p><button class="primary">保存</button></form>`),
  async 'music-folder-save'(form) {
    if (!await save({music_dir: form.elements.dir.value.trim()})) return;
    closeDialog();
    // A share may be mounted later, so this is no reason to refuse it.
    setTimeout(() => { if (!state.library.folder) toast('已保存，但现在找不到这个文件夹。', true); }, 500);
  },
  'music-server'() {
    const s = state.config.music_server;
    openDialog('音乐服务器', `<form class="stack" data-submit="music-server-save"><p class="note">支持 Subsonic 接口：Navidrome、Gonic、Airsonic，以及安装插件的 Jellyfin。</p>
      <label class="field"><span>服务器地址</span><input name="url" value="${esc(s.url)}" placeholder="http://192.168.1.10:4533" required spellcheck="false"></label>
      <div class="columns"><label class="field"><span>用户名</span><input name="user" value="${esc(s.user)}" required autocomplete="off"></label>
      <label class="field"><span>密码</span><input name="password" type="password" placeholder="${state.music_server_ready ? '已保存，留空则不变' : ''}" autocomplete="new-password"></label></div>
      <button class="primary">保存并测试</button></form>`);
  },
  'music-server-save': form => busy($('button', form), async () => {
    const f = form.elements;
    const answer = await post('/api/config', {music_server: {url: f.url.value.trim(), user: f.user.value.trim(), password: f.password.value}});
    state.config = answer.config;
    toast((await post('/api/music/server')).message);
    playlists = null; delete shelves.server;
    closeDialog(); drawPage();
  }, '正在连接…'),
  async 'music-login'(el) {
    if (!isLocal) return toast('登录窗口会在运行 Paper Agent 的电脑上打开，请在那台电脑上操作。', true);
    return busy(el, () => post('/api/music/account', {provider: el.dataset.id, operation: 'login'}), '正在打开…');
  },
  'music-logout': el => { if (confirm('退出后会删除本机保存的登录信息。确定退出？')) return post('/api/music/account', {provider: el.dataset.id, operation: 'logout'}).then(() => toast('已退出登录')); },
});
