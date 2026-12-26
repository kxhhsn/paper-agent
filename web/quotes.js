'use strict';
// Prices: the user's list, the services they come from, and own addresses.

let foundQuotes = [], ownQuotes = [], ownTarget = 'path';
/** Services that only need a key or a name to be filled in. */
const quoteTemplates = [
  {id: 'finnhub', name: 'Finnhub（美股实时）', url: 'https://finnhub.io/api/v1/quote?symbol=AAPL',
    header: 'X-Finnhub-Token', path: 'c', change: 'dp', unit: '美元', every: 60,
    hint: '把 AAPL 换成股票代码，密钥在 finnhub.io 免费注册获取。'},
  {id: 'twelve', name: 'Twelve Data（全球市场）', url: 'https://api.twelvedata.com/quote?symbol=AAPL',
    header: 'Authorization', path: 'close', change: 'percent_change', unit: '美元', every: 900,
    hint: '密钥填写为 apikey 加空格加密钥。免费套餐有每日次数限制，建议 15 分钟更新一次。'},
  {id: 'gecko', name: 'CoinGecko（加密货币，免密钥）',
    url: 'https://api.coingecko.com/api/v3/simple/price?ids=bitcoin&vs_currencies=cny&include_24hr_change=true',
    path: 'bitcoin.cny', change: 'bitcoin.cny_24h_change', unit: '元', every: 300,
    hint: '把 bitcoin 换成币种的英文名，点“读取数据”后重新选择价格。'},
];
const noQuote = {name: '', unit: '', url: '', header: '', path: '', change: '', every: 60};

const changeText = value => value == null ? '--' : (value > 0 ? '+' : '') + value.toFixed(2) + '%';
const isOwnQuote = id => id.startsWith('own-');

pages.quotes = {
  title: '行情', subtitle: '自选行情与数据源',
  actions: () => button(icon('Plus') + '自定义行情', 'own-quote-new'),
  draw: () => layout(
    card('自选行情', `<form class="line" data-submit="find-quote">
        <input name="q" placeholder="搜索股票、基金、指数、黄金、外汇或加密货币" maxlength="30" autocomplete="off">
        <button class="primary">${icon('Search')}搜索</button></form><div id="quote-results"></div><div id="quote-list"></div>`,
    {name: 'ChartNoAxesCombined', hint: '每 30 秒更新。首页的大卡片显示前 6 项，小卡片显示前 3 项'}),
    card('数据源', `<div id="quote-sources" class="settings"></div>
        <p class="note">以上为公开行情接口，数据可能延迟，仅供参考。需要授权或专业数据时，可通过“自定义行情”接入。</p>
        <details class="more"><summary>高级：自建行情服务</summary><div id="own-service" class="flow"></div></details>`,
    {name: 'Database', hint: '首选数据源无响应时自动切换到备用', side: sourceTest('shares rates coins')})),
  enter() { loadSources(); this.load(); if (state?.config.asset_url) $('details.more').open = true; },
  async load() {
    try { ownQuotes = (await get('/api/quotes/own')).items; drawPage(); } catch (error) { toast(error.message, true); }
  },
  update() {
    const c = state.config, known = new Map(state.quotes.map(q => [q.symbol, q]));
    const row = ({id, name}, i) => {
      const q = known.get(id), own = isOwnQuote(id) && ownQuotes.find(o => o.id === id), change = q?.change_percent;
      const about = own?.problem || [isOwnQuote(id) ? '自定义' : id, isOwnQuote(id) ? '' : q?.source, q?.updated_at].filter(Boolean).join(' · ');
      return `<span class="grow"><strong>${esc(name)}</strong><small class="${own?.problem ? 'bad' : ''}">${esc(about)}</small></span>
        <span class="price"><strong>${q?.price ?? '--'}</strong><small>${esc([q?.currency, q?.unit].filter(Boolean).join('/'))}</small></span>
        <span class="change ${change > 0 ? 'up' : change < 0 ? 'down' : ''}">${changeText(change)}</span>
        <span class="row-buttons">${own ? small('Pencil', '编辑', 'own-quote-edit', `data-id="${esc(id)}"`) : ''}
          ${small('Trash2', '移除', 'quote-remove', `data-i="${i}"`)}</span>`;
    };
    put('#quote-list', (c.quotes.length ? sortable('quote', c.quotes, row, q => q.id, 'prices') : empty('尚未添加行情，可在上方搜索后添加。')) +
      (state.quote_error ? `<p class="note bad">${esc(state.quote_error)}</p>` : ''));
    put('#quote-sources', sourceGroups ? ['shares', 'rates', 'coins'].map(kind => {
      const group = sourceGroup(kind), used = group.sources.find(s => s.id === state.config[sourceFields[kind]]);
      const others = group.sources.filter(s => s !== used).map(s => `${esc(s.name)}${s.problem === '' ? ' ✓' : ''}`);
      return `<div><div class="setting"><span class="grow"><strong>${group.name}</strong>${sourceState(used)}</span>${sourceSelect(kind)}</div>
        ${sourceStandIn(kind)}<p class="note">备用：${others.join('、')}</p></div>`;
    }).join('') : waiting);
    this.ownService();
  },
  /** A service of one's own that knows many prices. */
  ownService() {
    const {asset_url: url, asset_symbols: chosen, quotes} = state.config;
    const offered = state.quotes.filter(q => !quotes.some(p => p.id === q.symbol));
    const lost = chosen.filter(s => !offered.some(q => q.symbol === s)).map(symbol => ({symbol, name: symbol}));
    const chip = q => `<label class="chip"><input type="checkbox" data-change="own-quote" value="${esc(q.symbol)}"
      ${chosen.includes(q.symbol) ? 'checked' : ''}>${esc(q.name || q.symbol)}</label>`;
    const guide = 'https://github.com/kxhhsn/paper-agent/blob/main/docs/data-sources.md';
    put('#own-service', `<form class="line" data-submit="own-quotes">
        <input name="url" value="${esc(url)}" placeholder="http://127.0.0.1:3015" spellcheck="false" aria-label="服务地址">
        <button>${url ? '更改' : '启用'}</button>${url ? button('停用', 'own-quotes-off') : ''}</form>` + (url && offered.length
      ? `<p class="note">选择需要显示的项目，不选则全部显示。</p><div class="chips">${offered.concat(lost).map(chip).join('')}</div>`
      : `<p class="note">接入自行部署的批量行情接口，<a href="${guide}" target="_blank" rel="noopener">查看接口格式</a>。</p>`));
  },
};

function ownQuoteForm(q, template) {
  trying = {item: q, result: undefined};
  ownTarget = 'path';
  const every = [['30', '30 秒'], ['60', '1 分钟'], ['300', '5 分钟'], ['900', '15 分钟'], ['3600', '1 小时'], ['21600', '6 小时']];
  const templates = [['', '空白'], ...quoteTemplates.map(t => [t.id, t.name])];
  const field = (label, name, more) => `<label class="field"><span>${label}</span><input name="${name}" ${more}></label>`;
  openDialog(q.id ? '编辑自定义行情' : '添加自定义行情', `<form class="stack" data-submit="own-quote-save">
    ${q.id ? '' : `<label class="field"><span>模板</span>
      <select data-change="own-quote-template">${options(templates, template?.id || '')}</select></label>`}
    ${template ? `<p class="note">${template.hint}</p>` : ''}
    <div class="columns">${field('名称', 'name', `value="${esc(q.name)}" maxlength="20" required placeholder="例如：金店金价"`)}
      ${field('单位', 'unit', `value="${esc(q.unit)}" maxlength="12" placeholder="例如：元/克"`)}</div>
    ${field('接口地址（返回 JSON）', 'url', `value="${esc(q.url)}" required spellcheck="false" placeholder="https://api.example.com/price?symbol=XAU"`)}
    <div class="columns">${field('密钥请求头（可选）', 'header', `value="${esc(q.header)}" placeholder="Authorization" spellcheck="false"`)}
      ${field('密钥（可选）', 'secret', `type="password" placeholder="${q.secret_set ? '已保存，留空则不变' : ''}" autocomplete="off"`)}</div>
    <label class="field"><span>更新间隔</span><select name="every">${options(every, String(q.every || 60))}</select></label>
    <div class="line">${button(icon('Play') + '读取数据', 'own-quote-try')}<span class="note">读取后点选价格和涨跌幅所在的位置</span></div>
    <div id="own-result" class="flow"></div>
    <input type="hidden" name="path" value="${esc(q.path)}"><input type="hidden" name="change" value="${esc(q.change)}">
    <footer class="line"><span class="grow"></span><button class="primary">保存</button></footer></form>`);
  drawOwnTry();
}
function drawOwnTry() {
  const f = $('#dialog form').elements, el = $('#own-result');
  const target = (id, label) => `<button type="button" data-act="own-quote-target" data-id="${id}" aria-pressed="${ownTarget === id}">
    ${label}${f[id].value ? `：${esc(f[id].value)}` : ''}</button>`;
  el.innerHTML = `<div class="tabs">${target('path', '价格')}${target('change', '涨跌幅（可选）')}
      ${f.change.value ? button('清除涨跌幅', 'own-quote-target', 'data-id="none"') : ''}</div>
    ${trying.result === undefined ? '' : `<div class="answer">${tree(trying.result, [], f.path.value, f.change.value)}</div>`}`;
  for (const leaf of $$('.leaf', el)) leaf.dataset.act = 'own-quote-pick';
}
function readOwnQuote() {
  const f = $('#dialog form').elements, names = ['name', 'unit', 'url', 'header', 'secret', 'every', 'path', 'change'];
  return {id: trying.item.id || '', ...Object.fromEntries(names.map(n => [n, f[n].value.trim()]))};
}

orders.quote = (from, to) => save({quotes: moved(state.config.quotes, from, to)}, '');
Object.assign(acts, {
  async 'quote-remove'(el) {
    const q = state.config.quotes[+el.dataset.i];
    if (!isOwnQuote(q.id)) return save({quotes: without(state.config.quotes, +el.dataset.i)});
    if (!confirm(`删除自定义行情“${q.name}”？接口设置会一并删除。`)) return;
    ownQuotes = (await post('/api/quotes/own', {operation: 'delete', id: q.id})).items;
  },
  async 'find-quote'(form) {
    const q = form.elements.q.value.trim();
    if (!q) return;
    await busy($('button', form), async () => {
      foundQuotes = (await get('/api/quotes?q=' + encodeURIComponent(q))).quotes;
      const row = (s, i) => `<li><button data-act="add-quote" data-i="${i}" ${state.config.quotes.some(x => x.id === s.id) ? 'disabled' : ''}>
        ${icon('Plus')}<span class="grow"><strong>${esc(s.name)}</strong><small>${esc(s.id)}</small></span></button></li>`;
      put('#quote-results', foundQuotes.length ? `<ul class="rows found">${foundQuotes.map(row).join('')}</ul>`
        : empty('没有匹配结果，请尝试代码或简称。'));
    });
  },
  async 'add-quote'(el) {
    if (!await save({quotes: [...state.config.quotes, foundQuotes[+el.dataset.i]]}, '已添加')) return;
    $('[data-submit=find-quote]').reset();
    put('#quote-results', '');
  },
  'own-quotes': form => save({asset_url: form.elements.url.value.trim()}),
  'own-quotes-off': () => save({asset_url: '', asset_symbols: []}, '已停用'),
  'own-quote'(el) {
    const chosen = state.config.asset_symbols;
    return save({asset_symbols: el.checked ? [...chosen, el.value] : chosen.filter(s => s !== el.value)}, '');
  },

  'own-quote-new': () => ownQuoteForm(noQuote),
  'own-quote-edit': el => ownQuoteForm(ownQuotes.find(q => q.id === el.dataset.id)),
  'own-quote-template'(el) {
    const template = quoteTemplates.find(t => t.id === el.value);
    ownQuoteForm({...noQuote, ...template, id: '', name: ''}, template);
  },
  'own-quote-try': el => busy(el, async () => {
    const item = readOwnQuote();
    trying.result = (await post('/api/quotes/own', {operation: 'test', item: {...item, name: item.name || '试用'}})).result;
    drawOwnTry();
  }, '读取中…'),
  'own-quote-target'(el) {
    if (el.dataset.id === 'none') $('#dialog form').elements.change.value = ''; else ownTarget = el.dataset.id;
    drawOwnTry();
  },
  'own-quote-pick'(el) {
    $('#dialog form').elements[ownTarget].value = el.dataset.path;
    if (ownTarget === 'path') ownTarget = 'change';
    drawOwnTry();
  },
  'own-quote-save': form => busy($('.primary', form), async () => {
    if (!form.elements.path.value) throw new Error('请先读取数据，再点选价格。');
    ownQuotes = (await post('/api/quotes/own', {operation: 'save', item: readOwnQuote()})).items;
    closeDialog(); drawPage(); toast('已保存');
  }),
});
