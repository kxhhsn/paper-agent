'use strict';
// What the assistant can do besides talking: built-in functions by category,
// services of others (MCP), and the user's own addresses.

const abilities = {
  weather: {name: '天气', symbol: 'CloudSun', tone: 'green', page: 'weather',
    about: '实况与未来 10 天预报，例如“明天上海会下雨吗”', functions: [['weather', '天气查询']]},
  music: {name: '音乐', symbol: 'Music4', tone: 'orange', about: '点歌与播放控制', page: 'music', functions: [
    ['music_control', '点歌与播放控制', '例如“放一首晴天”“来点适合下雨天听的歌”'], ['music_status', '播放状态', '例如“现在放的是谁的歌”'],
    ['music_list', '音源内容', '例如“收藏了哪些电台”“热歌榜有什么”']]},
  memory: {name: '记忆检索', symbol: 'BrainCircuit', tone: '', page: 'memory',
    about: '按内容、读音或时间查找，例如“上周我说车停在哪里”', functions: [['memory_find', '记忆检索']]},
  quotes: {name: '行情', symbol: 'ChartNoAxesCombined', tone: 'blue', about: '股票、基金、外汇、贵金属与加密货币', page: 'quotes', functions: [
    ['quote', '最新报价', '例如“茅台股价多少”“黄金多少钱”'], ['quote_history', '近一日走势', '例如“黄金今天走势怎么样”']]},
  device: {name: '屏幕与设备', symbol: 'Tablet', tone: 'teal', about: '页面、音量与数据来源', page: 'screens', functions: [
    ['show_page', '打开页面', '例如“打开比特币行情”“屏幕锁屏”'], ['volume', '调整音量', '例如“声音小一点”“音量调到 30”'],
    ['music_place', '播放设备', '例如“换到 NOTE4 播放”'], ['data_source', '数据来源', '例如“天气换个信息源”']]},
};
/** The only function of a category, which is switched together with it. */
const onlyFunction = id => abilities[id].functions.length === 1 ? abilities[id].functions[0][0] : '';
const toolNames = {
  weather: '查询天气', quote: '查询行情', quote_history: '查询走势', memory_find: '记忆检索', music_status: '查询播放状态', music_control: '控制音乐',
  music_list: '查询音源内容', show_page: '打开页面', volume: '调整音量', music_place: '更换播放设备', data_source: '数据来源',
};
let endpoints = null, mcp = null, toolInfo = null, openService = '';
let trying = null;

pages.tools = {
  title: '工具', subtitle: '模型可调用的功能与外部扩展',
  draw: () => `<div class="layout even" id="abilities"></div>
    <div class="layout even">
      ${card('MCP 服务', '<div id="services"></div>',
    {name: 'Plug', side: button(icon('Plus') + '添加', 'service-new'), hint: '通过 Model Context Protocol 接入第三方工具'})}
      ${card('HTTP 接口', '<div id="endpoints"></div>',
    {name: 'Webhook', side: button(icon('Plus') + '添加', 'endpoint-new'), hint: '将 REST 接口注册为工具，适用于没有 MCP 服务的设备或系统'})}
    </div>
    ${card('调用记录', '<div id="recent"></div>', {name: 'ScrollText', hint: '最近 10 次工具调用，程序重启后清空'})}`,
  enter() { endpoints = mcp = toolInfo = null; this.load(); loadSources(); },
  async load() {
    const [a, b, c] = await Promise.allSettled([get('/api/endpoints'), get('/api/mcp'), get('/api/tools')]);
    if (a.value) endpoints = a.value.items;
    if (b.value) mcp = b.value; else mcp = {services: [], problem: b.reason?.message};
    if (c.value) toolInfo = c.value;
    if (current === 'tools') drawPage();
  },
  update() {
    const block = id => this.category(id);
    // Both columns are about equally high in this order.
    put('#abilities', `<div class="stack">${block('weather')}${block('quotes')}${block('memory')}</div>
      <div class="stack">${block('music')}${block('device')}</div>` + (state.tools_refused
      ? '<p class="note bad">当前对话模型不支持工具调用。固定指令仍然有效，复杂问题建议更换支持工具调用的模型。</p>' : ''));
    if (endpoints) this.endpoints();
    this.list();
    const row = r => `<li><span class="grow">${esc(toolName(r.name))}</span><small>${r.at}</small>
      <span class="badge ${r.ok ? 'on' : 'bad'}">${r.ok ? '成功' : '失败'}</span></li>`;
    put('#recent', toolInfo?.recent.length ? `<ul class="rows">${toolInfo.recent.map(row).join('')}</ul>` : empty('暂无记录。'));
  },
  /** One category of built-in functions, and where its data comes from. */
  category(id) {
    const c = state.config, a = abilities[id], only = onlyFunction(id), on = c.tools.includes(id) && !c.tools_off.includes(only);
    const last = name => {
      const use = toolInfo?.tools.find(t => t.name === name)?.last;
      return use ? `<time title="上次调用">${use.at}${use.ok ? '' : ' 失败'}</time>` : '';
    };
    const row = ([name, title, text]) => `<li><label><input type="checkbox" data-change="function" value="${name}"
      ${c.tools_off.includes(name) ? '' : 'checked'} ${on ? '' : 'disabled'}>
      <span class="grow"><strong>${title}</strong><small>${text}</small></span>${last(name)}</label></li>`;
    const field = (label, kind) => `<label class="field"><span>${label}</span>${sourceSelect(kind)}</label>`;
    const data = {
      weather: () => field('数据源', 'weather'),
      quotes: () => field('股票与基金', 'shares') + field('外汇与贵金属', 'rates') + field('加密货币', 'coins'),
    }[id];
    return card(a.name, (only ? '' : `<ul class="functions ${on ? '' : 'disabled'}">${a.functions.map(row).join('')}</ul>`) +
      (data ? `<div class="adjust">${data()}</div>` : ''), {name: a.symbol, tone: a.tone, hint: a.about, side: `<span class="line">
        ${only ? last(only) : ''}${button('管理', 'go', `data-to="${a.page}"`, 'link')}
        <input type="checkbox" role="switch" data-change="ability" value="${id}" ${on ? 'checked' : ''} aria-label="允许模型使用${a.name}"></span>`});
  },
  endpoints() {
    const row = (e, i) => {
      const how = e.trigger ? `触发词“${esc(e.trigger.split(/[，,、;；]/)[0])}”` : '由模型判断何时调用', n = `data-i="${i}"`;
      return `<li><span class="grow"><strong>${esc(e.name)}</strong><small>${how}${lastUse(toolInfo?.endpoints[e.id])}</small></span>
        ${button('测试', 'endpoint-run', n)}${small('Pencil', '编辑', 'endpoint-edit', n)}${small('Trash2', '删除', 'endpoint-delete', n)}</li>`;
    };
    put('#endpoints', endpoints.length ? `<ul class="rows">${endpoints.map(row).join('')}</ul>`
      : empty('未添加。例如接入 Home Assistant 的传感器接口后，可直接询问室内温度。'));
  },
  /** The services of others, one of them with its tools. */
  list() {
    if (!mcp) return;
    if (mcp.problem) return put('#services', `<p class="note bad">${esc(mcp.problem)}</p>`);
    const row = s => {
      const open = openService === s.id, id = `data-id="${esc(s.id)}"`, on = s.tools.filter(t => t.on).length;
      const about = [s.place, s.tools.length ? `已启用 ${on} / ${s.tools.length} 个工具` : '', s.last].filter(Boolean).join(' · ');
      return `<li class="source"><span class="grow"><strong>${esc(s.name)}</strong>
          <small class="${s.failed ? 'bad' : ''}">${esc(s.failed ? s.status : about)}</small></span>
        <span class="source-tools">${button(open ? '收起' : '工具', 'service-open', id)}${small('RefreshCw', '重新读取工具', 'service-load', id)}
          ${s.program ? '' : small('Pencil', '编辑', 'service-edit', id)}${small('Trash2', '删除', 'service-delete', id)}</span>
        <input type="checkbox" role="switch" data-change="service-on" value="${esc(s.id)}" ${s.enabled ? 'checked' : ''}
          aria-label="启用${esc(s.name)}">
        ${open ? `<div class="tool-list">${s.tools.map(t => this.tool(s, t)).join('') || empty('该服务没有提供工具。')}</div>` : ''}</li>`;
    };
    const cut = mcp.services.filter(s => s.enabled).flatMap(s => s.tools).filter(t => t.on && !t.used).length;
    put('#services', (mcp.services.length ? `<ul class="rows">${mcp.services.map(row).join('')}</ul>`
      : empty('未添加。支持服务地址、启动命令，以及服务商提供的 JSON 配置。')) +
      (cut ? `<p class="note bad">启用的工具超出上限，有 ${cut} 个未提供给模型。请停用不需要的工具，最多 ${mcp.limit} 个。</p>` : ''));
  },
  tool(s, t) {
    const badge = t.changes ? '<span class="badge bad">会修改数据</span>' : t.read_only ? '<span class="badge">只读</span>' : '';
    return `<label><input type="checkbox" data-change="tool-on" data-id="${esc(s.id)}" value="${esc(t.name)}" ${t.on ? 'checked' : ''}>
      <span><strong>${esc(t.name)}</strong>${badge}<small>${esc(t.description)}</small></span></label>`;
  },
};
const lastUse = last => last ? ` · 上次 ${last.at}${last.ok ? '' : ' 失败'}` : '';
function toolName(name) {
  const plain = name.replace(/^paper_/, '');
  if (toolNames[plain]) return toolNames[plain];
  return name.startsWith('mcp_') ? name.slice(4).replace(/_[0-9a-f]{8}$/, '') : plain.startsWith('lookup_') ? 'HTTP 接口' : plain;
}

// ----------------------------------------------------------- own addresses

/** The names of what is to be filled in: {{city:城市名}}. */
const places = text => [...new Set([...String(text).matchAll(/\{\{\s*([A-Za-z_]\w{0,31})\s*(?::([^{}]*))?\}\}/g)].map(m => m[1]))];
const blanksOf = text => places(text).filter(name => name !== 'query');
const tryField = name => `<label class="field"><span>测试参数 ${esc(name)}</span><input data-try="${esc(name)}"></label>`;
const triedValues = () => Object.fromEntries($$('[data-try]').map(i => [i.dataset.try, i.value]));

function endpointForm(e) {
  trying = {item: e, result: undefined};
  const field = (label, name, more, help = '', kind = '') => `<label class="field ${kind}"><span>${label}</span>
    <input name="${name}" value="${esc(e[name])}" ${more}>${help ? `<small>${help}</small>` : ''}</label>`;
  const kept = e.secret_set ? '已保存，留空则不变' : '';
  openDialog(e.id ? '编辑 HTTP 接口' : '添加 HTTP 接口', `<form class="stack" data-submit="endpoint-save" data-input="endpoint-typed">
    ${field('名称', 'name', 'maxlength="80" required placeholder="例如：客厅温度"')}
    <div class="line top-align"><label class="field"><span>方法</span>
        <select name="method">${options([['GET', 'GET'], ['POST', 'POST']], e.method || 'GET')}</select></label>
      ${field('接口地址', 'url', 'required spellcheck="false" placeholder="http://192.168.1.20:8123/api/states/sensor.t"', '', 'grow')}</div>
    <label class="field" id="body-field" ${e.method === 'POST' ? '' : 'hidden'}><span>请求体（JSON）</span>
      <textarea name="body" rows="3" spellcheck="false" placeholder='{"entity_id": "light.living_room"}'>${esc(e.body)}</textarea></label>
    <p class="note">可变参数写作 <code>{{city:城市名}}</code>，由模型根据提问填写；<code>{{query}}</code> 代表完整提问。</p>
    <details ${e.header || e.secret_set ? 'open' : ''}><summary>身份验证</summary><div class="line top-align">
      ${field('请求头', 'header', 'placeholder="Authorization" spellcheck="false"')}
      <label class="field grow"><span>密钥</span><input name="secret" type="password" placeholder="${kept}" autocomplete="off"></label></div></details>
    <div id="try-values">${blanksOf(e.url + e.body).map(tryField).join('')}</div>
    <div class="line">${button(icon('Play') + '发送请求', 'endpoint-try')}<span class="note">查看返回数据，并点选需要播报的字段</span></div>
    <div id="try-result"></div><input type="hidden" name="path" value="${esc(e.path)}">
    ${field('播报模板', 'template', 'placeholder="{name}是 {value}" maxlength="500"',
    '<code>{value}</code> 代表所选字段的值。未选择字段时，由模型概括返回内容。')}
    ${field('触发词（可选）', 'trigger', 'placeholder="屋里多少度、室温" maxlength="200"', '命中后直接查询，不经过模型。多个以顿号分隔。')}
    ${field('功能说明（可选）', 'description', 'maxlength="300" placeholder="供模型判断何时调用，例如：查询客厅温湿度"')}
    <footer class="line"><span class="grow"></span><button class="primary">保存</button></footer></form>`);
  drawTry();
}
function readForm() {
  const f = $('#dialog form').elements, item = {id: trying.item.id || '', model_enabled: true};
  const names = ['name', 'method', 'url', 'body', 'path', 'template', 'trigger', 'description', 'header', 'secret'];
  for (const name of names) item[name] = f[name].value.trim();
  return item;
}
/** The answer as a tree in which a value can be clicked. */
function tree(value, path, chosen, second = null) {
  if (value === null || typeof value !== 'object') {
    const text = String(value), id = path.join('.'), mark = id === chosen ? 'chosen' : id === second ? 'second' : '';
    return `<button type="button" class="leaf ${mark}" data-act="endpoint-pick" data-path="${esc(id)}">
      ${esc(text.length > 120 ? text.slice(0, 120) + '…' : text)}</button>`;
  }
  const entries = Object.entries(value), name = k => esc(Array.isArray(value) ? `第 ${+k + 1} 项` : k);
  const row = ([k, v]) => `<li><span class="name">${name(k)}</span> ${tree(v, [...path, k], chosen, second)}</li>`;
  return `<ul>${entries.slice(0, 60).map(row).join('')}${entries.length > 60 ? '<li>…</li>' : ''}</ul>`;
}
const spoken = sentence => `<p class="note">播报内容：<strong>${esc(sentence)}</strong></p>`;
function drawTry() {
  const el = $('#try-result');
  if (!el) return;
  const path = $('#dialog form').elements.path.value;
  if (trying.result === undefined) { el.innerHTML = path ? `<p class="note">当前字段：<code>${esc(path)}</code></p>` : ''; return; }
  el.innerHTML = `<div class="answer">${tree(trying.result, [], path)}</div>
    ${trying.sentence != null ? spoken(trying.sentence) : path ? '' : '<p class="note">未选择字段，由模型读取完整结果后回答。</p>'}
    ${path ? button('清除字段', 'endpoint-pick', 'data-path=""') : ''}`;
}
async function tryEndpoint(item, given) {
  const {result, sentence} = await post('/api/endpoints/test', {item, text: given.query || '测试', arguments: given});
  Object.assign(trying, {result, sentence});
}
/** Change the own addresses or the services of others, and draw them. */
const changeEndpoints = async change => { endpoints = (await post('/api/endpoints', change)).items; pages.tools.endpoints(); };
const changeServices = async change => { mcp = await post('/api/mcp', change); pages.tools.list(); };
const serviceOf = el => mcp.services.find(s => s.id === el.dataset.id);

Object.assign(acts, {
  ability(el) {
    const {tools, tools_off: off} = state.config, only = onlyFunction(el.value);
    const change = {tools: el.checked ? [...new Set([...tools, el.value])] : tools.filter(t => t !== el.value)};
    if (el.checked && off.includes(only)) change.tools_off = off.filter(t => t !== only);
    return save(change, el.checked ? '已启用' : '已停用');
  },
  function(el) {
    const off = state.config.tools_off;
    return save({tools_off: el.checked ? off.filter(t => t !== el.value) : [...off, el.value]}, el.checked ? '已启用' : '已停用');
  },

  'endpoint-new': () => endpointForm({method: 'GET', body: ''}),
  'endpoint-edit': el => endpointForm(endpoints[+el.dataset.i]),
  'endpoint-typed'(form, event) {
    const f = form.elements, posts = f.method.value === 'POST';
    $('#body-field').hidden = !posts;
    if (!['url', 'body', 'method'].includes(event.target.name)) return;
    const known = triedValues();
    $('#try-values').innerHTML = blanksOf(f.url.value + (posts ? f.body.value : '')).map(tryField).join('');
    for (const i of $$('[data-try]')) i.value = known[i.dataset.try] || '';
  },
  'endpoint-try': el => busy(el, async () => { await tryEndpoint(readForm(), triedValues()); drawTry(); }, '查询中…'),
  'endpoint-pick'(el) {
    const {path, template, name} = $('#dialog form').elements;
    path.value = el.dataset.path;
    if (path.value && !template.value) template.value = '{name}是 {value}';
    let value = trying.result;
    for (const part of path.value ? path.value.split('.') : []) value = value?.[part];
    const sentence = () => (template.value || '{value}').replaceAll('{name}', name.value).replaceAll('{value}', value);
    trying.sentence = value !== null && typeof value !== 'object' ? sentence() : null;
    drawTry();
  },
  'endpoint-save': form => busy($('.primary', form), async () => {
    await changeEndpoints({operation: 'save', item: readForm()});
    closeDialog(); toast('已保存');
  }),
  'endpoint-run': el => busy(el, async () => {
    const e = endpoints[+el.dataset.i], given = {};
    for (const b of blanksOf(e.url + e.body)) { given[b] = prompt(`测试参数 ${b}：`); if (given[b] === null) return; }
    trying = {item: e};
    await tryEndpoint(e, given);
    openDialog(e.name, `<div class="answer">${tree(trying.result, [], e.path)}</div>
      ${trying.sentence != null ? spoken(trying.sentence) : '<p class="note">由模型读取结果后回答。</p>'}`);
    for (const leaf of $$('#dialog .leaf')) leaf.disabled = true;
  }, '查询中…'),
  'endpoint-delete'(el) {
    const e = endpoints[+el.dataset.i];
    if (confirm(`删除接口“${e.name}”？`)) return changeEndpoints({operation: 'delete', id: e.id});
  },

  'service-new'() {
    const examples = [['DeepWiki', 'https://mcp.deepwiki.com/mcp'], ['Microsoft Learn', 'https://learn.microsoft.com/api/mcp']];
    const hint = ['粘贴服务商提供的内容，例如：', 'https://mcp.example.com/mcp?key=…', 'npx -y @modelcontextprotocol/server-everything',
      '{&quot;mcpServers&quot;: { … }}'].join('&#10;');
    openDialog('添加 MCP 服务', `<form class="stack" data-submit="service-add">
      <label class="field"><span>服务地址、启动命令或 JSON 配置</span>
        <textarea name="text" rows="6" required spellcheck="false" placeholder="${hint}"></textarea></label>
      <div class="columns"><label class="field"><span>名称（可选）</span><input name="name" maxlength="48"></label>
        <label class="field"><span>密钥（可选）</span><input name="key" type="password" autocomplete="off"></label></div>
      <div class="chips"><span class="note">免密钥示例</span>
        ${examples.map(([name, url]) => button(name, 'service-example', `data-name="${name}" data-url="${url}"`)).join('')}</div>
      <p class="note">启动命令会在本机运行第三方程序，请仅添加可信来源。${isLocal ? '' : '从其他设备访问时只能添加服务地址。'}</p>
      <footer class="line"><span class="grow"></span><button class="primary">添加</button></footer></form>`);
  },
  'service-example': el => { const f = $('#dialog form').elements; f.text.value = el.dataset.url; f.name.value = el.dataset.name; },
  'service-add': form => busy($('.primary', form), async () => {
    const {text, name, key} = form.elements, before = new Set(mcp.services?.map(s => s.id));
    mcp = await post('/api/mcp', {operation: 'add', text: text.value, name: name.value, key: key.value});
    closeDialog();
    const added = mcp.services.filter(s => !before.has(s.id)), failed = added.find(s => s.failed);
    openService = added[0]?.id || '';
    pages.tools.list();
    toast(failed ? `已添加，但还不能用：${failed.status}` : `已添加，可以使用 ${added.reduce((n, s) => n + s.tools.length, 0)} 个工具`, !!failed);
  }, '正在连接并读取工具…'),
  'service-open': el => { openService = openService === el.dataset.id ? '' : el.dataset.id; pages.tools.list(); },
  'service-load': el => busy(el, async () => {
    await changeServices({operation: 'load', id: el.dataset.id});
    const s = serviceOf(el);
    toast(s?.status || '', s?.failed);
  }, '读取中…'),
  'service-edit'(el) {
    const s = serviceOf(el), kept = s.keys?.length ? '已保存，留空则不变' : '';
    openDialog('编辑 MCP 服务', `<form class="stack" data-submit="service-save" data-id="${esc(s.id)}">
      <label class="field"><span>名称</span><input name="name" value="${esc(s.name)}" maxlength="48" required></label>
      <label class="field"><span>服务地址</span><input name="url" placeholder="${esc(s.place)}（留空则不变）" spellcheck="false"></label>
      <label class="field"><span>密钥</span><input name="key" type="password" placeholder="${kept}" autocomplete="off"></label>
      ${kept ? '<label class="check"><input type="checkbox" name="clear">删除已保存的密钥</label>' : ''}
      <footer class="line"><span class="grow"></span><button class="primary">保存</button></footer></form>`);
  },
  'service-save': form => busy($('.primary', form), async () => {
    const {name, url, key, clear} = form.elements, {id} = form.dataset;
    await changeServices({operation: 'edit', id, name: name.value, url: url.value, key: key.value, clear_key: !!clear?.checked});
    closeDialog(); toast('已保存');
  }, '正在连接…'),
  'service-on': el => changeServices({operation: 'enable', id: el.value, on: el.checked}),
  'tool-on': el => changeServices({operation: 'allow', id: el.dataset.id, tool: el.value, on: el.checked}),
  'service-delete'(el) {
    const s = serviceOf(el);
    if (confirm(`删除服务“${s.name}”？`)) return changeServices({operation: 'delete', id: s.id});
  },
});
